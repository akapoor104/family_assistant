//! Research jobs: the guard, the sources, the cache, the budget and the
//! providers that cannot search. A scripted provider stands in for Anthropic;
//! nothing here reaches a live service.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use fa_core::{DataClass, MemberId, PluginId, Subject, Timestamp};
use fa_gateway::{
    BoxFuture, Budget, BudgetConfig, ChatRequest, ChatResponse, Clock, DecideOptions, Delivery,
    Gateway, Guard, NewRequest, Outcome, Pricing, Provider, ProviderError, Providers, Quality,
    ResultSink, Source, Tuning, Usage,
};
use fa_store::{JobKind, MasterKey, Store};

fn at(s: &str) -> Timestamp {
    chrono::DateTime::parse_from_rfc3339(s).unwrap()
}

type Script = Box<dyn Fn(&ChatRequest) -> Result<ChatResponse, ProviderError> + Send + Sync>;

/// A cloud model that answers from a script and remembers what it was asked.
struct Cloud {
    name: &'static str,
    search: bool,
    script: Script,
    calls: AtomicUsize,
    seen: Mutex<Vec<ChatRequest>>,
}

impl Cloud {
    fn new(name: &'static str, search: bool, script: Script) -> Arc<Self> {
        Arc::new(Self {
            name,
            search,
            script,
            calls: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn anthropic(script: Script) -> Arc<Self> {
        Self::new("anthropic", true, script)
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn last(&self) -> ChatRequest {
        self.seen.lock().unwrap().last().unwrap().clone()
    }
}

impl Provider for Cloud {
    fn name(&self) -> &'static str {
        self.name
    }
    fn model(&self) -> &str {
        "claude-haiku-5-5"
    }
    fn supports_web_search(&self) -> bool {
        self.search
    }
    fn chat<'a>(
        &'a self,
        r: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<ChatResponse, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen.lock().unwrap().push(r.clone());
        Box::pin(std::future::ready((self.script)(r)))
    }
}

fn source(title: &str, url: &str) -> Source {
    Source {
        title: title.into(),
        url: url.into(),
    }
}

fn answer(text: &str, sources: Vec<Source>) -> Result<ChatResponse, ProviderError> {
    Ok(ChatResponse {
        text: text.into(),
        usage: Usage {
            input_tokens: 3_000,
            output_tokens: 300,
            web_searches: 1,
        },
        sources,
    })
}

fn fixed(text: &'static str, sources: Vec<Source>) -> Script {
    Box::new(move |_| answer(text, sources.clone()))
}

#[derive(Default)]
struct Sink(Mutex<Vec<Delivery>>);

impl ResultSink for Sink {
    fn deliver<'a>(&'a self, d: &'a Delivery) -> BoxFuture<'a, Result<(), String>> {
        self.0.lock().unwrap().push(d.clone());
        Box::pin(std::future::ready(Ok(())))
    }
}

struct Env {
    store: Store,
    now: Arc<Mutex<Timestamp>>,
    clock: Clock,
}

impl Env {
    async fn new() -> Self {
        let store = Store::open_in_memory(&MasterKey::from_bytes([8; 32]))
            .await
            .unwrap();
        let now = Arc::new(Mutex::new(at("2027-01-10T12:00:00Z")));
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

    fn gateway(&self, cloud: Option<&Arc<Cloud>>, config: BudgetConfig) -> Gateway {
        Gateway::with_providers(
            self.store.clone(),
            self.clock.clone(),
            Providers {
                cloud: cloud.map(|c| Arc::clone(c) as Arc<dyn Provider>),
                ..Providers::default()
            },
            Guard::new(),
            Budget::with_store(self.store.clone(), self.clock.clone(), config),
            Tuning::default(),
        )
    }

    async fn ledger(&self) -> (i64, i64, i64) {
        sqlx::query_as(
            "SELECT COUNT(*), COALESCE(SUM(cost_micro), 0), COALESCE(SUM(searches), 0) \
             FROM ai_ledger WHERE kind = 'research'",
        )
        .fetch_one(self.store.pool())
        .await
        .unwrap()
    }
}

/// $100 a month, $50 of it for research, a reviewed price pack.
fn config() -> BudgetConfig {
    let pack = include_str!("../data/pricing.json")
        .replace("\"reviewer\": null", "\"reviewer\": \"Test Reviewer\"");
    BudgetConfig {
        family_cap_micro: 100_000_000,
        research_cap_micro: 50_000_000,
        pricing: Pricing::parse(&pack).unwrap(),
        ..BudgetConfig::default()
    }
}

fn question(class: DataClass, text: &str, max_words: Option<u32>) -> NewRequest {
    NewRequest {
        plugin: PluginId::parse("gifts").unwrap(),
        subject: Subject::parse("m_a").unwrap(),
        viewer: Some(MemberId::parse("m_a").unwrap()),
        kind: JobKind::Research,
        data_class: class,
        options: DecideOptions {
            tag: Some("trip".into()),
            quality: Quality::Standard,
            max_words,
        },
        prompt: text.into(),
    }
}

/// Runs one research job to the end and returns what the plugin would get
/// (`Ok` with text and source urls, or the reason) plus the delivery.
async fn ask(
    g: &Gateway,
    class: DataClass,
    text: &str,
    max_words: Option<u32>,
) -> (Outcome, Delivery) {
    let sink = Sink::default();
    let id = g.enqueue(question(class, text, max_words)).await.unwrap();
    for _ in 0..5 {
        if !g.pass(&sink).await {
            break;
        }
    }
    let delivery = sink.0.lock().unwrap().last().cloned().expect("delivered");
    (g.outcome(&id).await.unwrap().unwrap(), delivery)
}

fn no_answer(o: &Outcome) -> &str {
    match o {
        Outcome::NoAnswer(r) => r,
        other => panic!("expected no answer, got {other:?}"),
    }
}

fn result(o: Outcome) -> fa_store::JobResult {
    match o {
        Outcome::Answer(r) => r,
        other => panic!("expected an answer, got {other:?}"),
    }
}

#[tokio::test]
async fn a_public_question_gets_text_and_deduplicated_https_sources() {
    let env = Env::new().await;
    let cloud = Cloud::anthropic(fixed(
        "Tents under $200 are plentiful.",
        vec![
            source("Page A", "https://example.org/a"),
            source("Page A again", "https://example.org/a"),
            source("Plain http", "http://example.org/insecure"),
            source("Page B", "https://example.org/b"),
        ],
    ));
    let g = env.gateway(Some(&cloud), config());
    let (out, delivery) = ask(&g, DataClass::Public, "best family tents", Some(80)).await;
    assert!(delivery.ok);
    assert_eq!(delivery.event_class(), DataClass::Public);
    let r = result(out);
    assert_eq!(r.text, "Tents under $200 are plentiful.");
    let urls: Vec<&str> = r.sources.iter().map(|s| s.url.as_str()).collect();
    assert_eq!(urls, ["https://example.org/a", "https://example.org/b"]);
    assert_eq!(r.sources[0].title, "Page A");

    // What the cloud was asked: web search on, a cited, factual, short answer.
    let sent = cloud.last();
    assert!(sent.web_search);
    assert_eq!(sent.user, "best family tents");
    let system = sent.system.unwrap();
    assert!(system.contains("source") && system.contains("at most 80 words"));
    assert!(sent.max_tokens >= 1024);

    // Recorded as research spend, with the search billed.
    let (rows, cost, searches) = env.ledger().await;
    assert_eq!((rows, searches), (1, 1));
    assert!(cost > 0);
}

#[tokio::test]
async fn max_words_is_optional_and_sources_stop_at_fifty() {
    let env = Env::new().await;
    let many: Vec<Source> = (0..70)
        .map(|i| source(&format!("Page {i}"), &format!("https://example.org/{i}")))
        .collect();
    let cloud = Cloud::anthropic(fixed("Plenty.", many));
    let g = env.gateway(Some(&cloud), config());
    let (out, _) = ask(&g, DataClass::Public, "everything about tents", None).await;
    let r = result(out);
    assert_eq!(r.sources.len(), 50);
    assert_eq!(r.sources[0].url, "https://example.org/0");
    assert!(!cloud.last().system.unwrap().contains("words"));
}

#[tokio::test]
async fn an_answer_without_sources_is_still_an_answer() {
    let env = Env::new().await;
    let cloud = Cloud::anthropic(fixed("I found nothing to cite.", vec![]));
    let g = env.gateway(Some(&cloud), config());
    let (out, delivery) = ask(&g, DataClass::Public, "an obscure thing", None).await;
    assert!(delivery.ok);
    let r = result(out);
    assert_eq!(r.text, "I found nothing to cite.");
    assert!(r.sources.is_empty());
}

#[tokio::test]
async fn a_personal_question_goes_out_redacted_and_comes_back_restored() {
    let env = Env::new().await;
    let cloud = Cloud::anthropic(Box::new(|r| {
        assert!(
            r.user.contains("[EMAIL_1]") && !r.user.contains("alice@example.org"),
            "{}",
            r.user
        );
        answer(
            "Ask [EMAIL_1] about it.",
            vec![
                source("Gifts for [EMAIL_1]", "https://example.org/[EMAIL_1]"),
                source("Other", "https://example.org/o"),
            ],
        )
    }));
    let g = env.gateway(Some(&cloud), config());
    let (out, delivery) = ask(
        &g,
        DataClass::Personal,
        "Gift ideas for my friend alice@example.org",
        None,
    )
    .await;
    assert!(delivery.ok);
    assert_eq!(delivery.event_class(), DataClass::Personal);
    let r = result(out);
    assert_eq!(r.text, "Ask alice@example.org about it.");
    assert_eq!(r.sources[0].title, "Gifts for alice@example.org");
    // A URL is never rewritten.
    assert_eq!(r.sources[0].url, "https://example.org/[EMAIL_1]");
    assert_eq!(cloud.calls(), 1);
    // The payload the bus stores holds neither the text nor the address.
    assert!(!delivery.payload().to_string().contains("alice"));
}

#[tokio::test]
async fn a_question_the_guard_finds_sensitive_never_reaches_the_provider() {
    let env = Env::new().await;
    let cloud = Cloud::anthropic(fixed("should not happen", vec![]));
    let g = env.gateway(Some(&cloud), config());
    // Labelled public, but it holds an amount next to a finance word.
    let (out, delivery) = ask(
        &g,
        DataClass::Public,
        "Is a $1,200 salary enough to rent here?",
        None,
    )
    .await;
    assert!(!delivery.ok);
    assert_eq!(no_answer(&out), "unavailable");
    // And a health term.
    let (out, _) = ask(
        &g,
        DataClass::Personal,
        "best insulin pen for 20 mg doses",
        None,
    )
    .await;
    assert_eq!(no_answer(&out), "unavailable");
    assert_eq!(cloud.calls(), 0);
    assert_eq!(env.ledger().await.0, 0);
}

#[tokio::test]
async fn the_research_share_refuses_before_any_call() {
    let env = Env::new().await;
    let cloud = Cloud::anthropic(fixed("text", vec![]));
    // A share too small for even one research call's worst case.
    let g = env.gateway(
        Some(&cloud),
        BudgetConfig {
            research_cap_micro: 1_000,
            ..config()
        },
    );
    let (out, _) = ask(&g, DataClass::Public, "best tents", None).await;
    assert_eq!(no_answer(&out), "unavailable");
    assert_eq!(cloud.calls(), 0);
}

#[tokio::test]
async fn an_unreviewed_price_pack_keeps_research_off() {
    let env = Env::new().await;
    let cloud = Cloud::anthropic(fixed("text", vec![]));
    let g = env.gateway(Some(&cloud), BudgetConfig::default());
    let (out, _) = ask(&g, DataClass::Public, "best tents", None).await;
    assert_eq!(no_answer(&out), "unavailable");
    assert_eq!(cloud.calls(), 0);
}

#[tokio::test]
async fn a_repeated_question_is_free_for_a_week_then_asked_again() {
    let env = Env::new().await;
    let cloud = Cloud::anthropic(fixed("Cached text.", vec![source("A", "https://e.org/a")]));
    let g = env.gateway(Some(&cloud), config());
    let (_, first) = ask(&g, DataClass::Public, "best tents", None).await;
    assert!(first.ok);
    let spent = env.ledger().await;
    assert_eq!(cloud.calls(), 1);

    // Six days on: the same answer and sources, no call, nothing spent.
    env.set("2027-01-16T12:00:00Z");
    let (out, again) = ask(&g, DataClass::Public, "best tents", None).await;
    assert!(again.ok);
    let r = result(out);
    assert_eq!((r.text.as_str(), r.sources.len()), ("Cached text.", 1));
    assert_eq!(cloud.calls(), 1);
    assert_eq!(env.ledger().await, spent);

    // Seven days and a minute after the first call it is asked again.
    env.set("2027-01-17T12:01:00Z");
    ask(&g, DataClass::Public, "best tents", None).await;
    assert_eq!(cloud.calls(), 2);
    assert_eq!(env.ledger().await.0, spent.0 + 1);
}

#[tokio::test]
async fn a_cache_hit_for_a_personal_question_is_restored_for_its_own_asker() {
    let env = Env::new().await;
    let cloud = Cloud::anthropic(fixed("Write to [EMAIL_1].", vec![]));
    let g = env.gateway(Some(&cloud), config());
    let q = "Where does alice@example.org shop?";
    let (first, _) = ask(&g, DataClass::Personal, q, None).await;
    let (second, _) = ask(&g, DataClass::Personal, q, None).await;
    assert_eq!(result(first).text, "Write to alice@example.org.");
    assert_eq!(result(second).text, "Write to alice@example.org.");
    assert_eq!(cloud.calls(), 1);
    assert_eq!(env.ledger().await.0, 1);
}

#[tokio::test]
async fn a_plugin_has_a_daily_research_limit() {
    let env = Env::new().await;
    let cloud = Cloud::anthropic(fixed("text", vec![]));
    let g = env.gateway(
        Some(&cloud),
        BudgetConfig {
            research_daily_limit: 2,
            ..config()
        },
    );
    for q in ["tents one", "tents two"] {
        let (out, _) = ask(&g, DataClass::Public, q, None).await;
        assert!(matches!(out, Outcome::Answer(_)), "{q}");
    }
    let (out, _) = ask(&g, DataClass::Public, "tents three", None).await;
    assert_eq!(no_answer(&out), "unavailable");
    assert_eq!(cloud.calls(), 2);
    // A repeat of an answered question is a cache hit, so still free.
    let (out, _) = ask(&g, DataClass::Public, "tents one", None).await;
    assert!(matches!(out, Outcome::Answer(_)));
    // Tomorrow the count starts again.
    env.set("2027-01-11T12:00:00Z");
    let (out, _) = ask(&g, DataClass::Public, "tents three", None).await;
    assert!(matches!(out, Outcome::Answer(_)));
}

#[tokio::test]
async fn a_cloud_model_without_confirmed_search_answers_unavailable() {
    let env = Env::new().await;
    for name in ["openai", "gemini"] {
        let cloud = Cloud::new(name, false, fixed("text", vec![]));
        let g = env.gateway(Some(&cloud), config());
        let (out, delivery) = ask(&g, DataClass::Public, "best tents", None).await;
        assert!(!delivery.ok);
        assert_eq!(no_answer(&out), "unavailable");
        assert_eq!(cloud.calls(), 0, "{name}");
    }
    // No cloud model at all.
    let g = env.gateway(None, config());
    let (out, _) = ask(&g, DataClass::Public, "best tents", None).await;
    assert_eq!(no_answer(&out), "unavailable");
    assert_eq!(env.ledger().await.0, 0);
}

#[tokio::test]
async fn a_provider_that_breaks_is_failed_and_costs_nothing() {
    let env = Env::new().await;
    let cloud = Cloud::anthropic(Box::new(|_| Err(ProviderError::Network)));
    let g = env.gateway(Some(&cloud), config());
    let (out, _) = ask(&g, DataClass::Public, "best tents", None).await;
    assert_eq!(no_answer(&out), "failed");
    assert_eq!(env.ledger().await.0, 0);
}
