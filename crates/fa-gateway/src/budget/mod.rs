//! The budget (ARCHITECTURE section 7, "Budget"): what hosted calls cost, how
//! much the family may spend, and the cache of identical requests.
//!
//! - Prices come from the pricing data pack ([`pricing`], rule 10). An
//!   unreviewed pack, or a model with no entry, makes every hosted step
//!   unavailable. The local model costs nothing and never comes here.
//! - Every hosted call is written to the ledger (`ai_ledger`, micro-dollars,
//!   months and days in the family's time zone).
//! - [`Budget::check`] runs before a call with a worst-case [`Estimate`] and
//!   refuses when spent + reserved + estimate would pass a cap, so a cap is
//!   never exceeded by a call that was allowed (the estimate is an upper
//!   bound, see [`Estimate::for_chat`]). The returned [`Permit`] reserves
//!   that amount until it is dropped, so calls running at the same time
//!   cannot together pass the cap. [`Budget::record`] writes the real usage.
//! - Caps: the family's monthly cap, the research sub-cap, optional
//!   per-plugin caps and the research per-plugin daily limit. The admin edits
//!   them ([`Budget::update`]); the server's settings give the defaults.
//! - One notice at 80% and one at 100% of the family cap, each at most once a
//!   month, through a [`BudgetNotices`] hook the server sets.
//! - The cache ([`CacheKey`], [`Budget::cache_get`], [`Budget::cache_put`]):
//!   identical hosted requests return the earlier answer. 24 hours for
//!   classify and generate, 7 days for research.
//!
//! [`Budget::new`] is the unlimited stub (no ledger, no cache): it is for
//! tests of other parts. The server builds a real one with
//! [`Budget::with_store`].

pub mod pricing;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock};

use chrono_tz::Tz;
use fa_core::{PluginId, Timestamp};
use fa_store::{BudgetSettings, LedgerEntry, PluginSpend, Store, StoreError, Sums};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use pricing::{ModelPrice, Pricing, PricingError, PricingInfo};

use crate::Clock;
use crate::provider::{BoxFuture, Source, Usage};

/// Default family cap, micro-dollars ($20).
pub const DEFAULT_FAMILY_CAP_MICRO: u64 = 20_000_000;
/// Default research sub-cap ($8).
pub const DEFAULT_RESEARCH_CAP_MICRO: u64 = 8_000_000;
/// Default research requests per plugin per day.
pub const DEFAULT_RESEARCH_DAILY_LIMIT: u32 = 10;
/// The largest cap an admin may set ($10,000).
pub const MAX_CAP_MICRO: u64 = 10_000_000_000;
/// The largest research daily limit.
pub const MAX_DAILY_LIMIT: u32 = 1_000;
/// Cache lifetime for classify and generate.
pub const CACHE_TTL_SHORT: chrono::Duration = chrono::Duration::hours(24);
/// Cache lifetime for research.
pub const CACHE_TTL_RESEARCH: chrono::Duration = chrono::Duration::days(7);
/// Most cached answers kept; the oldest go first.
pub const CACHE_MAX_ENTRIES: u32 = 2_000;

/// Input tokens a web search is assumed to add to the prompt in the worst
/// case (search results are fed back to the model). This is a deliberately
/// generous allowance for the pre-call estimate, not a vendor figure; the
/// ledger always records the real usage.
const SEARCH_INPUT_ALLOWANCE: u64 = 10_000;

/// A rung of the ladder that costs money.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    /// Step 3: Jev.
    Jev,
    /// Step 4: a cloud LLM.
    Cloud,
}

impl Step {
    /// The name stored in the ledger.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Jev => "jev",
            Self::Cloud => "cloud",
        }
    }
}

/// What the call is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallKind {
    /// `decide.classify`.
    Classify,
    /// `decide.generate`.
    Generate,
    /// `decide.research`.
    Research,
}

impl CallKind {
    /// The name stored in the ledger and the cache.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Classify => "classify",
            Self::Generate => "generate",
            Self::Research => "research",
        }
    }

    /// How long an answer of this kind stays in the cache.
    #[must_use]
    pub fn cache_ttl(self) -> chrono::Duration {
        match self {
            Self::Research => CACHE_TTL_RESEARCH,
            _ => CACHE_TTL_SHORT,
        }
    }
}

/// Why a hosted call may not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// A short reason for logs and the System screen (never shown to plugins):
    /// `pricing_unreviewed`, `no_price`, `monthly_cap`, `research_cap`,
    /// `plugin_cap`, `research_daily_limit` or `ledger_unavailable`.
    pub reason: &'static str,
}

/// The most a call can cost, as far as is known before it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Estimate {
    /// The model the call goes to.
    pub model: String,
    /// Input tokens (an upper bound).
    pub input_tokens: u64,
    /// Output tokens (an upper bound).
    pub output_tokens: u64,
    /// Web searches (an upper bound).
    pub searches: u32,
}

impl Estimate {
    /// A text call: `input_chars` characters in (about three characters a
    /// token, rounded up), at most `max_tokens` out. A call with web search
    /// is allowed as many searches as the adapter will make, an allowance of
    /// extra input for what they bring back, and as many rounds as the
    /// adapter will continue a paused turn.
    #[must_use]
    pub fn for_chat(model: &str, input_chars: usize, max_tokens: u32, web_search: bool) -> Self {
        let chars = u64::try_from(input_chars).unwrap_or(u64::MAX);
        let mut input = chars.div_ceil(3).max(1);
        let mut output = u64::from(max_tokens);
        let mut searches = 0;
        if web_search {
            searches = crate::adapters::MAX_SEARCHES;
            input = input.saturating_add(u64::from(searches) * SEARCH_INPUT_ALLOWANCE);
            // The first call plus each continuation resends the whole turn.
            let rounds = u64::try_from(crate::adapters::MAX_CONTINUATIONS).unwrap_or(3) + 1;
            input = input.saturating_mul(rounds);
            output = output.saturating_mul(rounds);
        }
        Self {
            model: model.to_owned(),
            input_tokens: input,
            output_tokens: output,
            searches,
        }
    }
}

/// The caps in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caps {
    /// The family's monthly cap, micro-dollars.
    pub family_micro: u64,
    /// The research share of it.
    pub research_micro: u64,
    /// Research requests per plugin per day.
    pub research_daily_limit: u32,
    /// Per-plugin monthly caps.
    pub plugin_micro: Vec<(String, u64)>,
}

/// What the server's settings give when the admin has set nothing.
#[derive(Debug, Clone)]
pub struct BudgetConfig {
    /// The family's time zone: months and days roll over at its midnight.
    pub timezone: Tz,
    /// Default family cap, micro-dollars.
    pub family_cap_micro: u64,
    /// Default research sub-cap, micro-dollars.
    pub research_cap_micro: u64,
    /// Default research requests per plugin per day.
    pub research_daily_limit: u32,
    /// The prices.
    pub pricing: Pricing,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        Self {
            timezone: Tz::UTC,
            family_cap_micro: DEFAULT_FAMILY_CAP_MICRO,
            research_cap_micro: DEFAULT_RESEARCH_CAP_MICRO,
            research_daily_limit: DEFAULT_RESEARCH_DAILY_LIMIT,
            pricing: Pricing::embedded(),
        }
    }
}

/// Which notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    /// 80% of the family cap is spent.
    Warning,
    /// The cap is reached: hosted steps are off until next month.
    Stopped,
}

impl NoticeKind {
    fn name(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Stopped => "stopped",
        }
    }
}

/// A notice for the admins. It holds amounts only: no plugin, no text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetNotice {
    /// Which.
    pub kind: NoticeKind,
    /// `YYYY-MM`.
    pub month: String,
    /// Spent so far, micro-dollars.
    pub spent_micro: u64,
    /// The family cap, micro-dollars.
    pub cap_micro: u64,
}

impl BudgetNotice {
    /// The notification's title.
    #[must_use]
    pub fn title(&self) -> &'static str {
        match self.kind {
            NoticeKind::Warning => "AI budget: 80% used",
            NoticeKind::Stopped => "AI budget: limit reached",
        }
    }

    /// The notification's text.
    #[must_use]
    pub fn body(&self) -> String {
        let spent = usd(self.spent_micro);
        let cap = usd(self.cap_micro);
        match self.kind {
            NoticeKind::Warning => format!(
                "The family has used about {spent} of this month's {cap} AI budget. \
                 At the limit, the online AI steps switch off until next month; the \
                 home server's own model keeps working. You can change the budget in \
                 Settings, AI budget."
            ),
            NoticeKind::Stopped => format!(
                "This month's {cap} AI budget is used up ({spent} spent). The online AI \
                 steps are off until next month; the home server's own model keeps \
                 working. You can raise the budget in Settings, AI budget."
            ),
        }
    }
}

/// Dollars and cents, rounded down: `$16.05`.
#[must_use]
pub fn usd(micro: u64) -> String {
    format!("${}.{:02}", micro / 1_000_000, (micro % 1_000_000) / 10_000)
}

/// Where the server sends notices (set once, after the notifier exists).
pub trait BudgetNotices: Send + Sync {
    /// Tells every admin.
    fn send<'a>(&'a self, notice: &'a BudgetNotice) -> BoxFuture<'a, ()>;
}

/// An admin's change to the caps. `None` leaves a value as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BudgetUpdate {
    /// Family monthly cap, micro-dollars.
    pub family_micro: Option<u64>,
    /// Research sub-cap, micro-dollars.
    pub research_micro: Option<u64>,
    /// Research requests per plugin per day.
    pub research_daily_limit: Option<u32>,
    /// All per-plugin caps (replaces the set; empty removes them).
    pub plugin_micro: Option<Vec<(String, u64)>>,
}

/// Why an update was refused.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// The change is not acceptable.
    #[error("invalid: {0}")]
    Invalid(&'static str),
    /// There is no ledger (the stub budget).
    #[error("the budget is not set up")]
    NotSetUp,
    /// The database failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// How the month stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetState {
    /// Under 80%.
    Ok,
    /// 80% or more.
    Warning,
    /// The cap is reached.
    Stopped,
}

impl BudgetState {
    /// The API name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warning => "warning",
            Self::Stopped => "stopped",
        }
    }
}

/// Everything the admin screens show.
#[derive(Debug, Clone)]
pub struct Report {
    /// `YYYY-MM` in the family's time zone.
    pub month: String,
    /// The caps in force.
    pub caps: Caps,
    /// The defaults from the server's settings.
    pub defaults: Caps,
    /// This month's totals.
    pub spent: Sums,
    /// Each plugin's month.
    pub by_plugin: Vec<PluginSpend>,
    /// Where the month stands.
    pub state: BudgetState,
    /// Whole percent of the family cap spent (capped at 100 in the state, not here).
    pub percent: u32,
    /// The pricing pack.
    pub pricing: PricingInfo,
    /// Cached answers.
    pub cache_entries: u64,
}

/// A cached answer: what the provider returned, with placeholders not yet
/// restored (the caller restores them for its own request).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cached {
    /// The text (for a classify call, the chosen option).
    pub text: String,
    /// Cited sources.
    pub sources: Vec<CachedSource>,
}

/// A cited page in the cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedSource {
    /// Page title.
    pub title: String,
    /// Page address.
    pub url: String,
}

impl Cached {
    /// A cache entry from an answer.
    #[must_use]
    pub fn new(text: &str, sources: &[Source]) -> Self {
        Self {
            text: text.to_owned(),
            sources: sources
                .iter()
                .map(|s| CachedSource {
                    title: s.title.clone(),
                    url: s.url.clone(),
                })
                .collect(),
        }
    }

    /// The sources as the ladder returns them.
    #[must_use]
    pub fn sources(&self) -> Vec<Source> {
        self.sources
            .iter()
            .map(|s| Source {
                title: s.title.clone(),
                url: s.url.clone(),
            })
            .collect()
    }
}

/// The identity of a hosted request: a hash of the step, provider, model,
/// kind, the redacted prompt and the options that change the answer. Never
/// hash anything that has not been through the privacy guard's redaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheKey(String);

impl CacheKey {
    /// The key for a request. `options` is any text that makes the request
    /// differ (system prompt, token limit, web search, the choice list).
    #[must_use]
    pub fn new(
        step: Step,
        provider: &str,
        model: &str,
        kind: CallKind,
        prompt: &str,
        options: &str,
    ) -> Self {
        let mut h = Sha256::new();
        for part in [step.name(), provider, model, kind.name(), prompt, options] {
            h.update((part.len() as u64).to_be_bytes());
            h.update(part.as_bytes());
        }
        let mut out = String::with_capacity(64);
        for b in h.finalize() {
            let _ = write!(out, "{b:02x}");
        }
        Self(out)
    }

    /// The hex hash.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

struct Reservation {
    id: u64,
    plugin: String,
    kind: CallKind,
    micro: u64,
    month: String,
}

#[derive(Default)]
struct Reserved {
    next: u64,
    list: Vec<Reservation>,
}

struct Inner {
    store: Store,
    clock: Clock,
    config: BudgetConfig,
    /// Serialises checks, so two cannot reserve against the same headroom.
    gate: tokio::sync::Mutex<()>,
    reserved: Mutex<Reserved>,
    notices: OnceLock<Arc<dyn BudgetNotices>>,
}

/// A reservation of a call's worst-case cost. Hold it until the call has
/// returned and been recorded; dropping it releases the reservation.
#[must_use = "the reservation ends when the permit is dropped"]
pub struct Permit {
    slot: Option<(Arc<Inner>, u64)>,
}

impl std::fmt::Debug for Permit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Permit").finish_non_exhaustive()
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        if let Some((inner, id)) = self.slot.take() {
            let mut r = inner.reserved.lock().unwrap_or_else(|e| e.into_inner());
            r.list.retain(|x| x.id != id);
        }
    }
}

/// The ledger and the caps. Cheap to clone.
#[derive(Clone, Default)]
pub struct Budget {
    inner: Option<Arc<Inner>>,
}

impl std::fmt::Debug for Budget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Budget")
            .field("limited", &self.inner.is_some())
            .finish()
    }
}

impl Budget {
    /// The stub: allows every call, records nothing, caches nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The real budget over `store`.
    #[must_use]
    pub fn with_store(store: Store, clock: Clock, config: BudgetConfig) -> Self {
        Self {
            inner: Some(Arc::new(Inner {
                store,
                clock,
                config,
                gate: tokio::sync::Mutex::new(()),
                reserved: Mutex::new(Reserved::default()),
                notices: OnceLock::new(),
            })),
        }
    }

    /// Where the 80% and 100% notices go. Only the first call counts; with
    /// none set, no notice is sent (and none is marked as sent).
    pub fn set_notices(&self, notices: Arc<dyn BudgetNotices>) {
        if let Some(inner) = &self.inner {
            let _ = inner.notices.set(notices);
        }
    }

    /// Whether this budget has a ledger (false for the stub).
    #[must_use]
    pub fn is_limited(&self) -> bool {
        self.inner.is_some()
    }

    /// Why hosted calls to any of `models` are not possible for lack of
    /// prices: `pricing_unreviewed`, or `no_price` when a model has no entry.
    #[must_use]
    pub fn pricing_problem<'a>(
        &self,
        models: impl IntoIterator<Item = &'a str>,
    ) -> Option<&'static str> {
        let inner = self.inner.as_ref()?;
        if !inner.config.pricing.is_reviewed() {
            return Some("pricing_unreviewed");
        }
        models
            .into_iter()
            .any(|m| inner.config.pricing.model(m).is_none())
            .then_some("no_price")
    }

    /// Whether `plugin` may make a `kind` call at `step` now. On success the
    /// permit reserves the worst-case cost until it is dropped.
    pub async fn check(
        &self,
        _step: Step,
        plugin: &PluginId,
        kind: CallKind,
        estimate: &Estimate,
    ) -> Result<Permit, Refusal> {
        let Some(inner) = &self.inner else {
            return Ok(Permit { slot: None });
        };
        let refuse = |reason| Err(Refusal { reason });
        let pricing = &inner.config.pricing;
        if !pricing.is_reviewed() {
            return refuse("pricing_unreviewed");
        }
        let Some(price) = pricing.model(&estimate.model) else {
            return refuse("no_price");
        };
        if estimate.searches > 0 && price.web_search_usd_per_1000.is_none() {
            return refuse("no_price");
        }
        let cost = price.cost_micro(
            estimate.input_tokens,
            estimate.output_tokens,
            estimate.searches,
        );
        let now = (inner.clock)();
        let (month, day) = inner.month_and_day(now);

        // One check at a time. Reservations are read before the ledger: a
        // call finishing in between is then counted twice, never missed.
        let _gate = inner.gate.lock().await;
        let (res_total, res_research, res_plugin, res_research_calls) = {
            let r = inner.reserved.lock().unwrap_or_else(|e| e.into_inner());
            let mine = r.list.iter().filter(|x| x.month == month);
            let mut t = (0u64, 0u64, 0u64, 0u64);
            for x in mine {
                t.0 += x.micro;
                if x.kind == CallKind::Research {
                    t.1 += x.micro;
                    if x.plugin == plugin.as_str() {
                        t.3 += 1;
                    }
                }
                if x.plugin == plugin.as_str() {
                    t.2 += x.micro;
                }
            }
            t
        };
        let db = inner.store.ai_budget();
        let loaded = async {
            let caps = inner.caps(&db).await?;
            let sums = db.sums(&month).await?;
            let plugin_spent = db.plugin_month(&month, plugin.as_str()).await?;
            let research_today = if kind == CallKind::Research {
                db.research_calls_on(&day, plugin.as_str()).await?
            } else {
                0
            };
            Ok::<_, StoreError>((caps, sums, plugin_spent, research_today))
        }
        .await;
        let Ok((caps, sums, plugin_spent, research_today)) = loaded else {
            tracing::error!("the AI budget ledger could not be read: hosted calls are off");
            return refuse("ledger_unavailable");
        };

        if sums.total_micro + res_total + cost > caps.family_micro {
            // Only a month that is really used up (less than a cent left) is
            // announced as stopped; a refusal of one big call is not.
            if caps.family_micro.saturating_sub(sums.total_micro) < 10_000 {
                inner
                    .notify(NoticeKind::Stopped, &month, sums.total_micro, &caps)
                    .await;
            }
            return refuse("monthly_cap");
        }
        if kind == CallKind::Research {
            if research_today + res_research_calls >= u64::from(caps.research_daily_limit) {
                return refuse("research_daily_limit");
            }
            if sums.research_micro + res_research + cost > caps.research_micro {
                return refuse("research_cap");
            }
        }
        if let Some((_, cap)) = caps.plugin_micro.iter().find(|(p, _)| p == plugin.as_str()) {
            if plugin_spent + res_plugin + cost > *cap {
                return refuse("plugin_cap");
            }
        }

        let id = {
            let mut r = inner.reserved.lock().unwrap_or_else(|e| e.into_inner());
            r.next += 1;
            let id = r.next;
            r.list.push(Reservation {
                id,
                plugin: plugin.as_str().to_owned(),
                kind,
                micro: cost,
                month,
            });
            id
        };
        Ok(Permit {
            slot: Some((Arc::clone(inner), id)),
        })
    }

    /// A call at `step` to `model` returned: writes what it really used to
    /// the ledger and sends the 80% or 100% notice if this crossed it.
    pub async fn record(
        &self,
        step: Step,
        plugin: &PluginId,
        kind: CallKind,
        model: &str,
        usage: &Usage,
    ) {
        let Some(inner) = &self.inner else { return };
        let Some(price) = inner.config.pricing.model(model) else {
            // `check` refused unpriced models, so this is a pack replaced
            // while a call was out. Say so; there is nothing to charge.
            tracing::error!(?step, "a hosted call returned for a model with no price");
            return;
        };
        let cost = price.cost_micro(usage.input_tokens, usage.output_tokens, usage.web_searches);
        let now = (inner.clock)();
        let (month, day) = inner.month_and_day(now);
        let db = inner.store.ai_budget();
        let entry = LedgerEntry {
            at: now,
            month: month.clone(),
            day,
            plugin: plugin.as_str().to_owned(),
            step: step.name().to_owned(),
            kind: kind.name().to_owned(),
            provider: price.provider.clone(),
            model: model.to_owned(),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            searches: usage.web_searches,
            cost_micro: cost,
        };
        if let Err(e) = db.add(&entry).await {
            tracing::error!(error = %e, "could not write the AI ledger");
            return;
        }
        let Ok(caps) = inner.caps(&db).await else {
            return;
        };
        let Ok(sums) = db.sums(&month).await else {
            return;
        };
        let cap = caps.family_micro;
        if cap == 0 {
            return;
        }
        if sums.total_micro >= cap {
            inner
                .notify(NoticeKind::Stopped, &month, sums.total_micro, &caps)
                .await;
        } else if u128::from(sums.total_micro) * 100 >= u128::from(cap) * 80 {
            inner
                .notify(NoticeKind::Warning, &month, sums.total_micro, &caps)
                .await;
        }
    }

    /// A cached answer for an identical earlier request, if one is still
    /// fresh. Always `None` for the stub.
    pub async fn cache_get(&self, key: &CacheKey) -> Option<Cached> {
        let inner = self.inner.as_ref()?;
        let now = (inner.clock)();
        match inner.store.ai_budget().cache_get(key.as_str(), now).await {
            Ok(Some(json)) => serde_json::from_str(&json).ok(),
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(error = %e, "could not read the AI cache");
                None
            }
        }
    }

    /// Remembers an answer for [`CallKind::cache_ttl`]. Only call this with
    /// an answer to a redacted (or public) prompt, before its placeholders
    /// are restored.
    pub async fn cache_put(&self, key: &CacheKey, kind: CallKind, answer: &Cached) {
        let Some(inner) = &self.inner else { return };
        let Ok(json) = serde_json::to_string(answer) else {
            return;
        };
        let now = (inner.clock)();
        if let Err(e) = inner
            .store
            .ai_budget()
            .cache_put(
                key.as_str(),
                kind.name(),
                &json,
                now,
                now + kind.cache_ttl(),
                CACHE_MAX_ENTRIES,
            )
            .await
        {
            tracing::warn!(error = %e, "could not write the AI cache");
        }
    }

    /// The month so far, for the admin screens. `None` for the stub.
    pub async fn report(&self) -> Result<Option<Report>, StoreError> {
        let Some(inner) = &self.inner else {
            return Ok(None);
        };
        let db = inner.store.ai_budget();
        let (month, _) = inner.month_and_day((inner.clock)());
        let caps = inner.caps(&db).await?;
        let spent = db.sums(&month).await?;
        let cap = caps.family_micro;
        let percent = if cap == 0 {
            100
        } else {
            u32::try_from(u128::from(spent.total_micro) * 100 / u128::from(cap)).unwrap_or(u32::MAX)
        };
        let state = if spent.total_micro >= cap {
            BudgetState::Stopped
        } else if percent >= 80 {
            BudgetState::Warning
        } else {
            BudgetState::Ok
        };
        Ok(Some(Report {
            by_plugin: db.by_plugin(&month).await?,
            cache_entries: db.cache_len().await?,
            pricing: inner.config.pricing.info(),
            defaults: inner.defaults(),
            month,
            caps,
            spent,
            state,
            percent,
        }))
    }

    /// Applies an admin's change. The research share and every per-plugin cap
    /// must be within the family cap.
    pub async fn update(&self, change: &BudgetUpdate) -> Result<(), UpdateError> {
        let Some(inner) = &self.inner else {
            return Err(UpdateError::NotSetUp);
        };
        let db = inner.store.ai_budget();
        let current = inner.caps(&db).await?;
        let family = change.family_micro.unwrap_or(current.family_micro);
        let research = change.research_micro.unwrap_or(current.research_micro);
        let daily = change
            .research_daily_limit
            .unwrap_or(current.research_daily_limit);
        let plugins = change
            .plugin_micro
            .clone()
            .unwrap_or_else(|| current.plugin_micro.clone());
        if family > MAX_CAP_MICRO || research > MAX_CAP_MICRO {
            return Err(UpdateError::Invalid("a cap is too large"));
        }
        if research > family {
            return Err(UpdateError::Invalid(
                "the research share cannot be more than the family budget",
            ));
        }
        if daily > MAX_DAILY_LIMIT {
            return Err(UpdateError::Invalid(
                "the daily research limit is too large",
            ));
        }
        let mut seen = HashMap::new();
        for (plugin, cap) in &plugins {
            if PluginId::parse(plugin).is_err() {
                return Err(UpdateError::Invalid("a plugin id is not valid"));
            }
            if *cap > family {
                return Err(UpdateError::Invalid(
                    "a plugin's budget cannot be more than the family budget",
                ));
            }
            if seen.insert(plugin.clone(), ()).is_some() {
                return Err(UpdateError::Invalid("a plugin is listed twice"));
            }
        }
        db.set_settings(&BudgetSettings {
            family_cap_micro: Some(family),
            research_cap_micro: Some(research),
            research_daily_limit: Some(daily),
            plugin_caps: plugins,
        })
        .await?;
        Ok(())
    }
}

impl Inner {
    fn month_and_day(&self, t: Timestamp) -> (String, String) {
        let local = t.with_timezone(&self.config.timezone);
        (
            local.format("%Y-%m").to_string(),
            local.format("%Y-%m-%d").to_string(),
        )
    }

    fn defaults(&self) -> Caps {
        let c = &self.config;
        let family = c.family_cap_micro;
        Caps {
            family_micro: family,
            research_micro: c.research_cap_micro.min(family),
            research_daily_limit: c.research_daily_limit,
            plugin_micro: Vec::new(),
        }
    }

    /// The caps in force: the admin's values over the defaults. The research
    /// share is never more than the family cap.
    async fn caps(&self, db: &fa_store::AiBudget<'_>) -> Result<Caps, StoreError> {
        let s = db.settings().await?;
        let d = self.defaults();
        let family = s.family_cap_micro.unwrap_or(d.family_micro);
        Ok(Caps {
            family_micro: family,
            research_micro: s.research_cap_micro.unwrap_or(d.research_micro).min(family),
            research_daily_limit: s.research_daily_limit.unwrap_or(d.research_daily_limit),
            plugin_micro: s.plugin_caps,
        })
    }

    /// Sends a notice the first time this month, if a hook is set.
    async fn notify(&self, kind: NoticeKind, month: &str, spent: u64, caps: &Caps) {
        let Some(hook) = self.notices.get() else {
            return;
        };
        let claimed = self
            .store
            .ai_budget()
            .claim_notice(month, kind.name(), (self.clock)())
            .await;
        if !matches!(claimed, Ok(true)) {
            return;
        }
        // Passing 100% also passes 80%: the warning is then not needed.
        if kind == NoticeKind::Stopped {
            let _ = self
                .store
                .ai_budget()
                .claim_notice(month, NoticeKind::Warning.name(), (self.clock)())
                .await;
        }
        hook.send(&BudgetNotice {
            kind,
            month: month.to_owned(),
            spent_micro: spent,
            cap_micro: caps.family_micro,
        })
        .await;
    }
}
