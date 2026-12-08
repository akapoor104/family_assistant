//! Decision ladder: rules, local model, Jev, cloud LLMs, budget and privacy guard.
//!
//! Plugins never call an AI provider; the host's `decide.*` calls come here
//! (ARCHITECTURE section 7, CLAUDE.md rule 7). WP-4.1 provides:
//!
//! - [`Provider`] and four adapters ([`adapters`]): OpenAI-compatible (the
//!   local model and hosted services), Anthropic, Gemini and Jev;
//! - the [`Ladder`]: which step answers `classify` and `generate`;
//! - the job queue for `generate` and `research` ([`Gateway::enqueue`], the
//!   worker from [`Gateway::spawn_worker`], results handed to a
//!   [`ResultSink`]), persisted in `fa-store`'s `decide_jobs`;
//! - the seams later packages fill: [`privacy`] (WP-4.2), [`budget`] (WP-4.3),
//!   [`rules`] (WP-4.4) and [`research`] (WP-4.8).
//!
//! A job's text never goes into an event: it stays in `decide_jobs`, sealed
//! when personal or sensitive, and the server adds it to the `decide.result`
//! payload only when it calls the plugin (DECISIONS 81, WP-4.1 section).
//! Credentials are held here and never printed.

pub mod adapters;
pub mod budget;
mod jobs;
pub mod ladder;
mod options;
pub mod privacy;
pub mod provider;
pub mod research;
pub mod rules;

use std::sync::Arc;
use std::time::Duration;

use fa_core::{DataClass, MemberId, PluginId, RequestId, Subject, Timestamp};
use fa_store::{JobKind, Store};
use thiserror::Error;

pub use adapters::{Anthropic, Gemini, Jev, OpenAiCompatible, Secret};
pub use budget::{
    Budget, BudgetConfig, BudgetNotice, BudgetNotices, BudgetState, BudgetUpdate, CacheKey, Cached,
    CallKind, Caps, Estimate, NoticeKind, Permit, Pricing, PricingError, Refusal, Report, Step,
    UpdateError,
};
pub use jobs::{Delivery, Outcome, ResultSink};
pub use ladder::{
    GenerateOptions, Generated, Ladder, LastCall, NoAnswer, Providers, Skipped, Status, StepStatus,
};
pub use options::{DecideOptions, MAX_TAG, MAX_WORDS, Quality};
pub use privacy::{Guard, Known, KnownSource, Refused, Restore, Sensitive, StoreKnown};
pub use provider::{
    BoxFuture, ChatRequest, ChatResponse, ChoiceRequest, ChoiceResponse, Provider, ProviderError,
    Source, Usage,
};
pub use rules::RulesError;

/// The time source: the server's clock, or a fixed one in tests.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// Default address of Jev's API.
pub const JEV_URL: &str = "https://api.typesafe.ai";
/// Default Jev model.
pub const JEV_MODEL: &str = "jev-latest";
/// Default address of Anthropic's API.
pub const ANTHROPIC_URL: &str = "https://api.anthropic.com";
/// Default Anthropic model (the cheapest; DECISIONS, WP-4.1 section).
pub const ANTHROPIC_MODEL: &str = "claude-haiku-5-5";
/// Default address of OpenAI's API.
pub const OPENAI_URL: &str = "https://api.openai.com/v1";
/// Default address of Gemini's API.
pub const GEMINI_URL: &str = "https://generativelanguage.googleapis.com";

/// Longest prompt, question or state, in characters.
pub const MAX_TEXT_CHARS: usize = 20_000;
/// Most options a `classify` call takes.
pub const MAX_OPTIONS: usize = 50;
/// Longest option, in characters.
pub const MAX_OPTION_CHARS: usize = 200;

/// Where one provider is and how to sign in.
#[derive(Debug, Clone)]
pub struct Endpoint {
    /// API root (for OpenAI-compatible services including the version path,
    /// e.g. `http://localhost:11434/v1`).
    pub url: String,
    /// The key, if the service takes one.
    pub api_key: Option<Secret>,
    /// The model name.
    pub model: String,
}

/// Which cloud service step 4 uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudKind {
    /// Anthropic Claude (the default).
    Anthropic,
    /// An OpenAI-compatible hosted service.
    OpenAi,
    /// Google Gemini.
    Gemini,
}

/// Step 4's settings.
#[derive(Debug, Clone)]
pub struct CloudConfig {
    /// The service.
    pub kind: CloudKind,
    /// Where and how.
    pub endpoint: Endpoint,
}

/// What the server configures. A step with `None` is off.
#[derive(Debug, Clone, Default)]
pub struct GatewayConfig {
    /// Step 2.
    pub local: Option<Endpoint>,
    /// Step 3.
    pub jev: Option<Endpoint>,
    /// Step 4.
    pub cloud: Option<CloudConfig>,
    /// Caps, time zone and prices for the budget (WP-4.3).
    pub budget: BudgetConfig,
}

/// Timings.
#[derive(Debug, Clone, Copy)]
pub struct Tuning {
    /// One provider call, and one queued job.
    pub request_timeout: Duration,
    /// All of one `classify` call (a plugin call must finish in 10 s).
    pub classify_deadline: Duration,
    /// How often the worker looks for work when nothing wakes it.
    pub poll: Duration,
    /// How long a delivered job (and its text) is kept.
    pub keep_delivered: chrono::Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            request_timeout: Duration::from_secs(180),
            classify_deadline: Duration::from_secs(8),
            poll: Duration::from_secs(30),
            keep_delivered: chrono::Duration::days(7),
        }
    }
}

/// What can go wrong in the gateway's own work.
#[derive(Debug, Error)]
pub enum GatewayError {
    /// The request is not acceptable.
    #[error("invalid: {0}")]
    Invalid(&'static str),
    /// The database failed.
    #[error(transparent)]
    Store(#[from] fa_store::StoreError),
    /// An id could not be made.
    #[error("could not make an id")]
    Id,
    /// The HTTP client could not be built.
    #[error("http client: {0}")]
    Http(String),
}

/// A queued `generate` or `research` request.
#[derive(Debug, Clone)]
pub struct NewRequest {
    /// The requesting plugin.
    pub plugin: PluginId,
    /// Whose data (`ctx.subject`).
    pub subject: Subject,
    /// The signed-in member, if any.
    pub viewer: Option<MemberId>,
    /// Generate or research.
    pub kind: JobKind,
    /// The plugin's label.
    pub data_class: DataClass,
    /// Checked options.
    pub options: DecideOptions,
    /// The prompt or question.
    pub prompt: String,
}

struct Inner {
    store: Store,
    clock: Clock,
    ladder: Ladder,
    wake: tokio::sync::Notify,
    tuning: Tuning,
}

/// The decision gateway. Cheap to clone.
#[derive(Clone)]
pub struct Gateway {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gateway").finish_non_exhaustive()
    }
}

impl Gateway {
    /// Builds the adapters for the configured steps, with the privacy guard
    /// reading the family's names from the store, and the real budget over
    /// `store`.
    pub fn new(
        store: Store,
        clock: Clock,
        config: &GatewayConfig,
        tuning: Tuning,
    ) -> Result<Self, GatewayError> {
        let http = reqwest::Client::builder()
            .timeout(tuning.request_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| GatewayError::Http(e.to_string()))?;
        let local = config.local.as_ref().map(|e| -> Arc<dyn Provider> {
            Arc::new(OpenAiCompatible::new(
                http.clone(),
                "local",
                &e.url,
                e.api_key.clone(),
                &e.model,
            ))
        });
        let jev = config
            .jev
            .as_ref()
            .and_then(|e| -> Option<Arc<dyn Provider>> {
                Some(Arc::new(Jev::new(
                    http.clone(),
                    &e.url,
                    e.api_key.clone()?,
                    &e.model,
                )))
            });
        let cloud = config
            .cloud
            .as_ref()
            .and_then(|c| -> Option<Arc<dyn Provider>> {
                let e = &c.endpoint;
                Some(match c.kind {
                    CloudKind::Anthropic => Arc::new(Anthropic::new(
                        http.clone(),
                        &e.url,
                        e.api_key.clone()?,
                        &e.model,
                    )),
                    CloudKind::Gemini => Arc::new(Gemini::new(
                        http.clone(),
                        &e.url,
                        e.api_key.clone()?,
                        &e.model,
                    )),
                    CloudKind::OpenAi => Arc::new(OpenAiCompatible::new(
                        http.clone(),
                        "openai",
                        &e.url,
                        e.api_key.clone(),
                        &e.model,
                    )),
                })
            });
        let store_for_guard = store.clone();
        Ok(Self::with_providers(
            store.clone(),
            clock.clone(),
            Providers { local, jev, cloud },
            Guard::with_store(store_for_guard),
            Budget::with_store(store, clock, config.budget.clone()),
            tuning,
        ))
    }

    /// A gateway over ready providers (tests, and the way later packages
    /// plug in their guard and budget).
    #[must_use]
    pub fn with_providers(
        store: Store,
        clock: Clock,
        providers: Providers,
        guard: Guard,
        budget: Budget,
        tuning: Tuning,
    ) -> Self {
        let ladder = Ladder::new(providers, guard, budget, clock.clone());
        Self {
            inner: Arc::new(Inner {
                store,
                clock,
                ladder,
                wake: tokio::sync::Notify::new(),
                tuning,
            }),
        }
    }

    /// The ladder.
    #[must_use]
    pub fn ladder(&self) -> &Ladder {
        &self.inner.ladder
    }

    /// The budget: ledger, caps and cache (WP-4.3).
    #[must_use]
    pub fn budget(&self) -> &Budget {
        self.inner.ladder.budget()
    }

    /// Which steps are configured and how their last calls went.
    #[must_use]
    pub fn status(&self) -> Status {
        self.inner.ladder.status()
    }

    /// `decide.classify`: one of `options`, within the classify deadline.
    pub async fn classify(
        &self,
        plugin: &PluginId,
        question: &str,
        options: &[String],
        state: &str,
        declared: DataClass,
    ) -> Result<String, NoAnswer> {
        let call = self
            .inner
            .ladder
            .classify(plugin, question, options, state, declared);
        match tokio::time::timeout(self.inner.tuning.classify_deadline, call).await {
            Ok(answer) => answer,
            Err(_) => Err(NoAnswer::Failed),
        }
    }

    /// Queues a `generate` or `research` request and wakes the worker.
    /// Returns its `req_` id.
    pub async fn enqueue(&self, request: NewRequest) -> Result<RequestId, GatewayError> {
        if request.prompt.trim().is_empty() || request.prompt.chars().count() > MAX_TEXT_CHARS {
            return Err(GatewayError::Invalid(
                "the prompt must be 1 to 20000 characters",
            ));
        }
        if request.kind == JobKind::Research && request.data_class.is_sensitive() {
            return Err(GatewayError::Invalid(
                "sensitive questions never leave the server",
            ));
        }
        let now = (self.inner.clock)();
        let id = jobs::new_request_id(now)?;
        let opts =
            serde_json::to_value(&request.options).map_err(|_| GatewayError::Invalid("options"))?;
        self.inner
            .store
            .decide_jobs()
            .insert(
                &fa_store::NewJob {
                    id: id.clone(),
                    plugin: request.plugin,
                    subject: request.subject,
                    viewer: request.viewer,
                    kind: request.kind,
                    data_class: request.data_class,
                    tag: request.options.tag.clone(),
                    opts,
                    prompt: request.prompt,
                },
                now,
            )
            .await?;
        self.inner.wake.notify_one();
        Ok(id)
    }

    /// What a request ended as, for adding to a `decide.result` payload.
    /// `None` when the job is gone (pruned, or erased with the plugin's data).
    pub async fn outcome(&self, id: &RequestId) -> Result<Option<Outcome>, GatewayError> {
        let Some(job) = self.inner.store.decide_jobs().get(id).await? else {
            return Ok(None);
        };
        Ok(Some(Outcome::of(&job)))
    }

    /// Evaluates a decision table (step 1). WP-4.4 fills it.
    pub fn rules(&self, table: &str, input: &str) -> Result<String, RulesError> {
        rules::evaluate(table, input)
    }
}
