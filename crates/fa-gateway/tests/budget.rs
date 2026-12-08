//! The budget: prices, caps, never exceeding a cap, notices, month rollover
//! in the family's time zone, and the cache of identical hosted requests.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use fa_core::{DataClass, PluginId, Timestamp};
use fa_gateway::{
    BoxFuture, Budget, BudgetConfig, BudgetNotice, BudgetNotices, BudgetState, BudgetUpdate,
    CacheKey, Cached, CallKind, ChatRequest, ChatResponse, Clock, Estimate, GenerateOptions, Guard,
    Ladder, NoticeKind, Pricing, Provider, ProviderError, Providers, Refusal, Source, Step,
    UpdateError, Usage,
};
use fa_store::{MasterKey, Store};

const PACK: &str = include_str!("../data/pricing.json");

fn at(s: &str) -> Timestamp {
    chrono::DateTime::parse_from_rfc3339(s).unwrap()
}

fn reviewed() -> Pricing {
    Pricing::parse(&PACK.replace("\"reviewer\": null", "\"reviewer\": \"Test Reviewer\"")).unwrap()
}

struct Env {
    store: Store,
    now: Arc<Mutex<Timestamp>>,
    clock: Clock,
}

impl Env {
    async fn new(start: &str) -> Self {
        let store = Store::open_in_memory(&MasterKey::from_bytes([5; 32]))
            .await
            .unwrap();
        let now = Arc::new(Mutex::new(at(start)));
        let n = now.clone();
        Self {
            store,
            clock: Arc::new(move || *n.lock().unwrap()),
            now,
        }
    }

    fn set(&self, t: &str) {
        *self.now.lock().unwrap() = at(t);
    }

    fn budget(&self, config: BudgetConfig) -> Budget {
        Budget::with_store(self.store.clone(), self.clock.clone(), config)
    }
}

/// $1 a month, $0.40 of it for research, a reviewed price pack.
fn small() -> BudgetConfig {
    BudgetConfig {
        family_cap_micro: 1_000_000,
        research_cap_micro: 400_000,
        pricing: reviewed(),
        ..BudgetConfig::default()
    }
}

fn plugin(name: &str) -> PluginId {
    PluginId::parse(name).unwrap()
}

/// A tiny call to Sonnet: about $0.04 worst case (4096 output tokens at $10 per million).
fn sonnet() -> Estimate {
    Estimate::for_chat("claude-sonnet-5-5", 3, 4096, false)
}

/// Records `micro` dollars-millionths of Sonnet input, as a finished call.
async fn spend(b: &Budget, who: &str, kind: CallKind, input_tokens: u64) {
    let usage = Usage {
        input_tokens,
        ..Usage::default()
    };
    b.record(Step::Cloud, &plugin(who), kind, "claude-sonnet-5-5", &usage)
        .await;
}

async fn refused(b: &Budget, who: &str, kind: CallKind, est: &Estimate) -> Option<&'static str> {
    b.check(Step::Cloud, &plugin(who), kind, est)
        .await
        .err()
        .map(|Refusal { reason }| reason)
}

#[derive(Default)]
struct Spy(Mutex<Vec<BudgetNotice>>);

impl BudgetNotices for Spy {
    fn send<'a>(&'a self, notice: &'a BudgetNotice) -> BoxFuture<'a, ()> {
        self.0.lock().unwrap().push(notice.clone());
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test]
async fn an_unreviewed_pack_or_an_unpriced_model_makes_hosted_steps_unavailable() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let unreviewed = env.budget(BudgetConfig::default());
    assert_eq!(
        refused(&unreviewed, "gifts", CallKind::Generate, &sonnet()).await,
        Some("pricing_unreviewed")
    );
    assert_eq!(
        unreviewed.pricing_problem(["claude-sonnet-5-5"]),
        Some("pricing_unreviewed")
    );

    let b = env.budget(small());
    assert!(
        refused(&b, "gifts", CallKind::Generate, &sonnet())
            .await
            .is_none()
    );
    let unknown = Estimate::for_chat("some-new-model", 3, 100, false);
    assert_eq!(
        refused(&b, "gifts", CallKind::Generate, &unknown).await,
        Some("no_price")
    );
    assert_eq!(
        b.pricing_problem(["claude-sonnet-5-5", "some-new-model"]),
        Some("no_price")
    );
    assert_eq!(b.pricing_problem(["claude-sonnet-5-5", "jev-latest"]), None);
}

#[tokio::test]
async fn the_stub_allows_everything_and_caches_nothing() {
    let b = Budget::new();
    assert!(!b.is_limited());
    assert!(
        refused(&b, "gifts", CallKind::Generate, &sonnet())
            .await
            .is_none()
    );
    b.record(
        Step::Cloud,
        &plugin("gifts"),
        CallKind::Generate,
        "m",
        &Usage::default(),
    )
    .await;
    let key = CacheKey::new(Step::Cloud, "p", "m", CallKind::Generate, "x", "");
    b.cache_put(&key, CallKind::Generate, &Cached::new("a", &[]))
        .await;
    assert!(b.cache_get(&key).await.is_none());
    assert!(b.report().await.unwrap().is_none());
}

#[tokio::test]
async fn the_family_cap_is_never_exceeded() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let b = env.budget(small());
    let who = "gifts";
    // $0.95 spent: another call might cost $0.04, which still fits.
    spend(&b, who, CallKind::Generate, 475_000).await;
    assert!(
        refused(&b, who, CallKind::Generate, &sonnet())
            .await
            .is_none()
    );
    // $0.97 spent: the worst case of $0.04 would pass $1, so it is refused
    // although the cap is not yet reached.
    spend(&b, who, CallKind::Generate, 10_000).await;
    assert_eq!(
        refused(&b, who, CallKind::Generate, &sonnet()).await,
        Some("monthly_cap")
    );
    // A small call still fits: Jev's worst case here is a fraction of a cent.
    let jev = Estimate::for_chat("jev-latest", 300, 64, false);
    assert!(
        b.check(Step::Jev, &plugin(who), CallKind::Classify, &jev)
            .await
            .is_ok()
    );
    let report = b.report().await.unwrap().unwrap();
    assert_eq!(report.spent.total_micro, 970_000);
    assert_eq!(report.state, BudgetState::Warning);
    assert_eq!(report.percent, 97);
}

#[tokio::test]
async fn calls_at_the_same_time_cannot_pass_the_cap_together() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let b = env.budget(small());
    let who = plugin("gifts");
    // Worst case of this call is about $0.41 (40960 output tokens, 1 input).
    let big = Estimate::for_chat("claude-sonnet-5-5", 3, 40_000, false);
    let first = b.check(Step::Cloud, &who, CallKind::Generate, &big).await;
    let second = b.check(Step::Cloud, &who, CallKind::Generate, &big).await;
    let third = b.check(Step::Cloud, &who, CallKind::Generate, &big).await;
    assert!(first.is_ok() && second.is_ok(), "two fit in $1");
    assert_eq!(third.unwrap_err().reason, "monthly_cap", "three do not");
    // A finished or abandoned call gives its reservation back.
    drop(first);
    assert!(
        b.check(Step::Cloud, &who, CallKind::Generate, &big)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn the_research_share_has_its_own_cap_and_a_daily_limit() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let b = env.budget(BudgetConfig {
        research_daily_limit: 2,
        ..small()
    });
    let research = Estimate::for_chat("claude-haiku-5-5", 100, 500, true);
    // Research costs more than the 4096-token Sonnet text call; make a small one.
    let ok = b
        .check(Step::Cloud, &plugin("gifts"), CallKind::Research, &research)
        .await;
    assert!(ok.is_ok());
    drop(ok);

    // $0.39 of research is spent: the share is $0.40.
    spend(&b, "gifts", CallKind::Research, 195_000).await;
    assert_eq!(
        refused(&b, "gifts", CallKind::Research, &research).await,
        Some("research_cap")
    );
    // Other kinds are not held back by the research share.
    assert!(
        refused(&b, "gifts", CallKind::Generate, &sonnet())
            .await
            .is_none()
    );

    // The daily limit counts research calls per plugin per day.
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let b = env.budget(BudgetConfig {
        research_daily_limit: 2,
        ..small()
    });
    let tiny = Estimate::for_chat("claude-haiku-5-5", 10, 10, false);
    for _ in 0..2 {
        assert!(
            refused(&b, "gifts", CallKind::Research, &tiny)
                .await
                .is_none()
        );
        b.record(
            Step::Cloud,
            &plugin("gifts"),
            CallKind::Research,
            "claude-haiku-5-5",
            &Usage {
                input_tokens: 10,
                ..Usage::default()
            },
        )
        .await;
    }
    assert_eq!(
        refused(&b, "gifts", CallKind::Research, &tiny).await,
        Some("research_daily_limit")
    );
    // Another plugin has its own count, and generate is not research.
    assert!(
        refused(&b, "trips", CallKind::Research, &tiny)
            .await
            .is_none()
    );
    assert!(
        refused(&b, "gifts", CallKind::Generate, &tiny)
            .await
            .is_none()
    );
    // Tomorrow the count starts again.
    env.set("2027-01-11T12:00:00Z");
    assert!(
        refused(&b, "gifts", CallKind::Research, &tiny)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn a_plugin_can_have_its_own_cap() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let b = env.budget(small());
    b.update(&BudgetUpdate {
        plugin_micro: Some(vec![("gifts".into(), 100_000)]),
        ..BudgetUpdate::default()
    })
    .await
    .unwrap();
    spend(&b, "gifts", CallKind::Generate, 40_000).await; // $0.08
    assert_eq!(
        refused(&b, "gifts", CallKind::Generate, &sonnet()).await,
        Some("plugin_cap")
    );
    assert!(
        refused(&b, "trips", CallKind::Generate, &sonnet())
            .await
            .is_none()
    );
    let report = b.report().await.unwrap().unwrap();
    assert_eq!(report.by_plugin.len(), 1);
    assert_eq!(report.by_plugin[0].plugin, "gifts");
    assert_eq!(report.by_plugin[0].cost_micro, 80_000);
}

#[tokio::test]
async fn the_warning_and_the_stop_are_each_sent_once_a_month() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let b = env.budget(small());
    let spy = Arc::new(Spy::default());
    b.set_notices(spy.clone());

    spend(&b, "gifts", CallKind::Generate, 300_000).await; // $0.60
    assert!(spy.0.lock().unwrap().is_empty());
    spend(&b, "gifts", CallKind::Generate, 200_000).await; // $1.00 total: 100%
    // Straight past 80% to 100%: one notice, the stop.
    spend(&b, "gifts", CallKind::Generate, 1_000).await;
    {
        let seen = spy.0.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].kind, NoticeKind::Stopped);
        assert_eq!(seen[0].month, "2027-01");
        assert_eq!(seen[0].cap_micro, 1_000_000);
        assert!(seen[0].body().contains("$1.00"));
        // The text has amounts only.
        assert!(!seen[0].body().contains("gifts"));
    }
    assert_eq!(
        refused(&b, "gifts", CallKind::Generate, &sonnet()).await,
        Some("monthly_cap")
    );
    assert_eq!(spy.0.lock().unwrap().len(), 1, "no second stop notice");

    // The month rolls over: hosted calls work again, and a new warning is due.
    env.set("2027-02-01T00:30:00Z");
    assert!(
        refused(&b, "gifts", CallKind::Generate, &sonnet())
            .await
            .is_none()
    );
    spend(&b, "gifts", CallKind::Generate, 200_000).await; // $0.40
    spend(&b, "gifts", CallKind::Generate, 200_000).await; // $0.80: 80%
    spend(&b, "gifts", CallKind::Generate, 1_000).await;
    let seen = spy.0.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].kind, NoticeKind::Warning);
    assert_eq!(seen[1].month, "2027-02");
}

#[tokio::test]
async fn the_warning_comes_at_eighty_percent() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let b = env.budget(small());
    let spy = Arc::new(Spy::default());
    b.set_notices(spy.clone());
    spend(&b, "gifts", CallKind::Generate, 399_000).await; // $0.798
    assert!(spy.0.lock().unwrap().is_empty());
    spend(&b, "gifts", CallKind::Generate, 1_000).await; // $0.80
    spend(&b, "trips", CallKind::Generate, 1_000).await;
    let seen = spy.0.lock().unwrap();
    assert_eq!(seen.len(), 1, "once, however many calls follow");
    assert_eq!(seen[0].kind, NoticeKind::Warning);
    assert!(seen[0].title().contains("80%"));
    // Without a hook nothing is marked as sent: see `a_notice_waits_for_its_hook`.
}

#[tokio::test]
async fn a_notice_waits_for_its_hook() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let b = env.budget(small());
    spend(&b, "gifts", CallKind::Generate, 450_000).await; // 90%, no hook yet
    let spy = Arc::new(Spy::default());
    b.set_notices(spy.clone());
    spend(&b, "gifts", CallKind::Generate, 1_000).await;
    assert_eq!(spy.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn months_follow_the_family_time_zone() {
    // 03:00 UTC on 1 January is still 31 December in New York.
    let env = Env::new("2027-01-01T03:00:00Z").await;
    let b = env.budget(BudgetConfig {
        timezone: chrono_tz::America::New_York,
        ..small()
    });
    spend(&b, "gifts", CallKind::Generate, 100_000).await; // $0.20
    let report = b.report().await.unwrap().unwrap();
    assert_eq!(report.month, "2026-12");
    assert_eq!(report.spent.total_micro, 200_000);
    // Five hours later it is January there too, and the count starts again.
    env.set("2027-01-01T05:30:00Z");
    let report = b.report().await.unwrap().unwrap();
    assert_eq!(report.month, "2027-01");
    assert_eq!(report.spent.total_micro, 0);
    spend(&b, "gifts", CallKind::Generate, 50_000).await;
    env.set("2027-01-01T03:00:00Z");
    assert_eq!(
        b.report().await.unwrap().unwrap().spent.total_micro,
        200_000
    );
}

#[tokio::test]
async fn caps_are_edited_by_the_admin_within_limits() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let b = env.budget(BudgetConfig {
        pricing: reviewed(),
        ..BudgetConfig::default()
    });
    let report = b.report().await.unwrap().unwrap();
    assert_eq!(report.caps.family_micro, 20_000_000);
    assert_eq!(report.caps.research_micro, 8_000_000);
    assert_eq!(report.caps.research_daily_limit, 10);

    b.update(&BudgetUpdate {
        family_micro: Some(30_000_000),
        research_micro: Some(10_000_000),
        research_daily_limit: Some(3),
        plugin_micro: Some(vec![("gifts".into(), 5_000_000)]),
    })
    .await
    .unwrap();
    let report = b.report().await.unwrap().unwrap();
    assert_eq!(report.caps.family_micro, 30_000_000);
    assert_eq!(report.caps.research_daily_limit, 3);
    assert_eq!(report.caps.plugin_micro, [("gifts".to_owned(), 5_000_000)]);
    assert_eq!(report.defaults.family_micro, 20_000_000);

    let bad = |u: BudgetUpdate| {
        let b = b.clone();
        async move { matches!(b.update(&u).await, Err(UpdateError::Invalid(_))) }
    };
    // Research share above the family budget.
    assert!(
        bad(BudgetUpdate {
            research_micro: Some(31_000_000),
            ..BudgetUpdate::default()
        })
        .await
    );
    // Lowering the family budget below the research share.
    assert!(
        bad(BudgetUpdate {
            family_micro: Some(5_000_000),
            ..BudgetUpdate::default()
        })
        .await
    );
    // A plugin cap above the family budget, a bad plugin id, a huge value.
    assert!(
        bad(BudgetUpdate {
            plugin_micro: Some(vec![("gifts".into(), 31_000_000)]),
            ..BudgetUpdate::default()
        })
        .await
    );
    assert!(
        bad(BudgetUpdate {
            plugin_micro: Some(vec![("Not A Plugin".into(), 1)]),
            ..BudgetUpdate::default()
        })
        .await
    );
    assert!(
        bad(BudgetUpdate {
            family_micro: Some(u64::MAX),
            ..BudgetUpdate::default()
        })
        .await
    );
    // Nothing changed by the refusals.
    assert_eq!(
        b.report().await.unwrap().unwrap().caps.family_micro,
        30_000_000
    );
    // Lowering below what is spent stops hosted calls at once.
    spend(&b, "gifts", CallKind::Generate, 1_000_000).await; // $2
    b.update(&BudgetUpdate {
        research_micro: Some(1_000_000),
        family_micro: Some(1_000_000),
        plugin_micro: Some(vec![]),
        ..BudgetUpdate::default()
    })
    .await
    .unwrap();
    assert_eq!(
        refused(&b, "gifts", CallKind::Generate, &sonnet()).await,
        Some("monthly_cap")
    );
    assert_eq!(
        b.report().await.unwrap().unwrap().state,
        BudgetState::Stopped
    );
}

#[tokio::test]
async fn the_cache_has_a_lifetime_per_kind_and_is_bounded() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let b = env.budget(small());
    let sources = [Source {
        title: "Page".into(),
        url: "https://example.org/a".into(),
    }];
    let short = CacheKey::new(Step::Cloud, "anthropic", "m", CallKind::Generate, "q", "o");
    let long = CacheKey::new(Step::Cloud, "anthropic", "m", CallKind::Research, "q", "o");
    assert_ne!(short, long, "the kind is part of the key");
    assert_ne!(
        short,
        CacheKey::new(Step::Cloud, "anthropic", "m2", CallKind::Generate, "q", "o")
    );
    assert_ne!(
        short,
        CacheKey::new(Step::Cloud, "anthropic", "m", CallKind::Generate, "q", "o2")
    );
    // Fields cannot run into each other.
    assert_ne!(
        CacheKey::new(Step::Cloud, "ab", "c", CallKind::Generate, "q", "o"),
        CacheKey::new(Step::Cloud, "a", "bc", CallKind::Generate, "q", "o")
    );
    b.cache_put(&short, CallKind::Generate, &Cached::new("answer", &sources))
        .await;
    b.cache_put(
        &long,
        CallKind::Research,
        &Cached::new("findings", &sources),
    )
    .await;
    let hit = b.cache_get(&short).await.unwrap();
    assert_eq!(hit.text, "answer");
    assert_eq!(hit.sources(), sources);

    env.set("2027-01-11T11:59:00Z"); // 23 h 59 min later
    assert!(b.cache_get(&short).await.is_some());
    env.set("2027-01-11T12:01:00Z");
    assert!(b.cache_get(&short).await.is_none(), "24 hours");
    assert!(b.cache_get(&long).await.is_some(), "research keeps 7 days");
    env.set("2027-01-17T11:59:00Z");
    assert!(b.cache_get(&long).await.is_some());
    env.set("2027-01-17T12:01:00Z");
    assert!(b.cache_get(&long).await.is_none());

    // The stored value is sealed, not plain text.
    let (raw,): (Vec<u8>,) = sqlx::query_as("SELECT value FROM ai_cache LIMIT 1")
        .fetch_one(env.store.pool())
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("findings"));
}

/// A cloud model that counts its calls and charges a fixed usage.
struct Cloud {
    calls: AtomicUsize,
    last_user: Mutex<String>,
    fail: bool,
}

impl Cloud {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            last_user: Mutex::new(String::new()),
            fail: false,
        })
    }
}

impl Provider for Cloud {
    fn name(&self) -> &'static str {
        "anthropic"
    }
    fn model(&self) -> &str {
        "claude-haiku-5-5"
    }
    fn chat<'a>(
        &'a self,
        r: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<ChatResponse, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.last_user.lock().unwrap() = r.user.clone();
        let out = if self.fail {
            Err(ProviderError::Network)
        } else {
            Ok(ChatResponse {
                text: "ideas".into(),
                usage: Usage {
                    input_tokens: 1_000,
                    output_tokens: 200,
                    web_searches: 0,
                },
                sources: vec![],
            })
        };
        Box::pin(std::future::ready(out))
    }
}

fn ladder(env: &Env, cloud: &Arc<Cloud>, config: BudgetConfig) -> (Ladder, Budget) {
    let budget = env.budget(config);
    let ladder = Ladder::new(
        Providers {
            cloud: Some(cloud.clone() as Arc<dyn Provider>),
            ..Providers::default()
        },
        Guard::new(),
        budget.clone(),
        env.clock.clone(),
    );
    (ladder, budget)
}

const HIGH: GenerateOptions = GenerateOptions {
    high_quality: true,
    max_words: Some(50),
};

#[tokio::test]
async fn an_identical_hosted_request_is_answered_from_the_cache() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let cloud = Cloud::new();
    let (l, b) = ladder(&env, &cloud, small());
    let who = plugin("gifts");

    let one = l
        .generate(&who, "gift ideas for a book lover", DataClass::Public, HIGH)
        .await
        .unwrap();
    assert_eq!(one.text, "ideas");
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 1);
    // The same request again, from the same or another plugin: no call, no charge.
    let two = l
        .generate(&who, "gift ideas for a book lover", DataClass::Public, HIGH)
        .await
        .unwrap();
    assert_eq!(two.text, "ideas");
    let other = plugin("trips");
    l.generate(
        &other,
        "gift ideas for a book lover",
        DataClass::Public,
        HIGH,
    )
    .await
    .unwrap();
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 1);
    let report = b.report().await.unwrap().unwrap();
    assert_eq!(
        report.spent.total_micro, 200,
        "$0.10 per million in, $0.50 out"
    );
    assert_eq!(report.by_plugin.len(), 1);
    assert_eq!(report.cache_entries, 1);

    // A different prompt, or different limits, is a different request.
    l.generate(&who, "gift ideas for a gardener", DataClass::Public, HIGH)
        .await
        .unwrap();
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 2);
    let more = GenerateOptions {
        max_words: Some(80),
        ..HIGH
    };
    l.generate(&who, "gift ideas for a book lover", DataClass::Public, more)
        .await
        .unwrap();
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 3);

    // After 24 hours the answer is asked for again.
    env.set("2027-01-11T12:01:00Z");
    l.generate(&who, "gift ideas for a book lover", DataClass::Public, HIGH)
        .await
        .unwrap();
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn a_cached_answer_is_served_even_when_the_budget_is_spent() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let cloud = Cloud::new();
    let (l, b) = ladder(&env, &cloud, small());
    let who = plugin("gifts");
    l.generate(&who, "gift ideas", DataClass::Public, HIGH)
        .await
        .unwrap();
    spend(&b, "gifts", CallKind::Generate, 600_000).await; // over the cap
    let again = l
        .generate(&who, "gift ideas", DataClass::Public, HIGH)
        .await;
    assert_eq!(again.unwrap().text, "ideas");
    // A new question is not: the step is skipped and the plugin gets no answer.
    let fresh = l
        .generate(&who, "other ideas", DataClass::Public, HIGH)
        .await;
    assert!(fresh.is_err());
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn an_unreviewed_pack_keeps_the_cloud_step_off_and_a_failed_call_costs_nothing() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let cloud = Cloud::new();
    let (l, b) = ladder(&env, &cloud, BudgetConfig::default());
    let r = l
        .generate(&plugin("gifts"), "gift ideas", DataClass::Public, HIGH)
        .await;
    assert!(r.is_err());
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 0, "no call, no spend");
    assert_eq!(b.report().await.unwrap().unwrap().spent.total_micro, 0);

    let failing = Arc::new(Cloud {
        calls: AtomicUsize::new(0),
        last_user: Mutex::new(String::new()),
        fail: true,
    });
    let (l, b) = ladder(&env, &failing, small());
    let r = l
        .generate(&plugin("gifts"), "gift ideas", DataClass::Public, HIGH)
        .await;
    assert!(r.is_err());
    let report = b.report().await.unwrap().unwrap();
    assert_eq!(report.spent.total_micro, 0, "a failed call is not billed");
    assert_eq!(report.cache_entries, 0, "and nothing is cached");
    // The reservation was released: a later call is not held back by it.
    assert!(
        b.check(Step::Cloud, &plugin("gifts"), CallKind::Generate, &sonnet())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn research_is_cached_for_a_week_through_the_same_gate() {
    let env = Env::new("2027-01-10T12:00:00Z").await;
    let cloud = Cloud::new();
    let (l, _b) = ladder(&env, &cloud, small());
    let who = plugin("gifts");
    let req = ChatRequest {
        system: Some("Research.".into()),
        user: "best tents".into(),
        max_tokens: 500,
        web_search: false,
    };
    l.cloud_chat(&who, CallKind::Research, &req, DataClass::Public)
        .await
        .unwrap();
    env.set("2027-01-16T12:00:00Z"); // six days later
    l.cloud_chat(&who, CallKind::Research, &req, DataClass::Public)
        .await
        .unwrap();
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 1);
    env.set("2027-01-17T12:01:00Z");
    l.cloud_chat(&who, CallKind::Research, &req, DataClass::Public)
        .await
        .unwrap();
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn the_worst_case_estimate_is_an_upper_bound() {
    // Three characters a token, rounded up; output is the limit.
    let e = Estimate::for_chat("claude-haiku-5-5", 10, 100, false);
    assert_eq!((e.input_tokens, e.output_tokens, e.searches), (4, 100, 0));
    // Research: the searches the adapter allows, extra input for what they
    // bring back, and every continuation of a paused turn.
    let r = Estimate::for_chat("claude-haiku-5-5", 10, 100, true);
    assert_eq!(r.searches, 5);
    assert!(r.input_tokens >= 4 * (4 + 5 * 10_000));
    assert_eq!(r.output_tokens, 400);
    let p = reviewed();
    let price = p.model("claude-haiku-5-5").unwrap();
    assert!(
        price.cost_micro(r.input_tokens, r.output_tokens, r.searches)
            >= price.cost_micro(30_000, 100, 5)
    );
}
