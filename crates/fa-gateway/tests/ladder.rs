//! The ladder: which step answers, with the strict privacy stub and the
//! allow-all budget stub in place.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use fa_core::{DataClass, PluginId};
use fa_gateway::{
    BoxFuture, Budget, ChatRequest, ChatResponse, ChoiceRequest, ChoiceResponse, Gateway,
    GenerateOptions, Guard, Ladder, NoAnswer, Provider, ProviderError, Providers, Tuning, Usage,
};

/// Answers with `reply` (or fails when `reply` is `None`) and counts calls.
struct Scripted {
    name: &'static str,
    reply: Option<String>,
    calls: AtomicUsize,
    last_user: std::sync::Mutex<String>,
}

impl Scripted {
    fn new(name: &'static str, reply: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            name,
            reply: reply.map(str::to_owned),
            calls: AtomicUsize::new(0),
            last_user: std::sync::Mutex::new(String::new()),
        })
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl Provider for Scripted {
    fn name(&self) -> &'static str {
        self.name
    }
    fn model(&self) -> &str {
        "scripted"
    }
    fn chat<'a>(
        &'a self,
        r: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<ChatResponse, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.last_user.lock().unwrap() = r.user.clone();
        let out = match &self.reply {
            Some(text) => Ok(ChatResponse {
                text: text.clone(),
                usage: Usage::default(),
                sources: vec![],
            }),
            None => Err(ProviderError::Network),
        };
        Box::pin(std::future::ready(out))
    }
    fn choose<'a>(
        &'a self,
        r: &'a ChoiceRequest,
    ) -> BoxFuture<'a, Result<ChoiceResponse, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let out = match &self.reply {
            Some(choice) => Ok(ChoiceResponse {
                choice: choice.clone(),
                usage: Usage::default(),
            }),
            None => Err(ProviderError::Network),
        };
        let _ = r;
        Box::pin(std::future::ready(out))
    }
}

fn ladder(
    local: Option<&Arc<Scripted>>,
    jev: Option<&Arc<Scripted>>,
    cloud: Option<&Arc<Scripted>>,
) -> Ladder {
    let p = |s: Option<&Arc<Scripted>>| s.map(|s| Arc::clone(s) as Arc<dyn Provider>);
    Ladder::new(
        Providers {
            local: p(local),
            jev: p(jev),
            cloud: p(cloud),
        },
        Guard::new(),
        Budget::new(),
        Arc::new(|| chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap()),
    )
}

fn plugin() -> PluginId {
    PluginId::parse("gifts").unwrap()
}

fn options() -> Vec<String> {
    vec!["urgent".into(), "later".into()]
}

const STANDARD: GenerateOptions = GenerateOptions {
    high_quality: false,
    max_words: None,
};
const HIGH: GenerateOptions = GenerateOptions {
    high_quality: true,
    max_words: Some(50),
};

#[tokio::test]
async fn nothing_configured_is_unavailable() {
    let l = ladder(None, None, None);
    let c = l
        .classify(&plugin(), "q", &options(), "{}", DataClass::Public)
        .await;
    assert_eq!(c.unwrap_err(), NoAnswer::Unavailable);
    let g = l.generate(&plugin(), "p", DataClass::Public, HIGH).await;
    assert_eq!(g.unwrap_err(), NoAnswer::Unavailable);
    let s = l.status();
    assert!(!s.local.configured && !s.jev.configured && !s.cloud.configured);
}

#[tokio::test]
async fn classify_takes_the_local_models_exact_option() {
    let local = Scripted::new("local", Some(" Later \n"));
    let jev = Scripted::new("jev", Some("urgent"));
    let l = ladder(Some(&local), Some(&jev), None);
    let got = l
        .classify(&plugin(), "q", &options(), "{}", DataClass::Public)
        .await
        .unwrap();
    assert_eq!(got, "later");
    assert_eq!(jev.calls(), 0);
    let status = l.status();
    assert!(status.local.last_call.unwrap().ok);
    assert_eq!(status.local.provider, Some("local"));
}

#[tokio::test]
async fn classify_goes_to_jev_for_public_text_when_the_local_answer_is_no_option() {
    let local = Scripted::new("local", Some("I think it is quite urgent"));
    let jev = Scripted::new("jev", Some("urgent"));
    let l = ladder(Some(&local), Some(&jev), None);
    let got = l
        .classify(&plugin(), "q", &options(), "{}", DataClass::Public)
        .await
        .unwrap();
    assert_eq!(got, "urgent");
    assert_eq!((local.calls(), jev.calls()), (1, 1));
    assert!(!l.status().local.last_call.unwrap().ok);
}

#[tokio::test]
async fn classify_never_sends_sensitive_text_to_jev() {
    for class in [DataClass::Sensitive] {
        // A local model that is down, and Jev ready.
        let local = Scripted::new("local", None);
        let jev = Scripted::new("jev", Some("urgent"));
        let l = ladder(Some(&local), Some(&jev), None);
        let got = l.classify(&plugin(), "q", &options(), "{}", class).await;
        assert_eq!(got.unwrap_err(), NoAnswer::Failed, "{class:?}");
        assert_eq!(jev.calls(), 0, "{class:?}");
        // Without a local model at all: unavailable, still no Jev call.
        let l = ladder(None, Some(&jev), None);
        let got = l.classify(&plugin(), "q", &options(), "{}", class).await;
        assert_eq!(got.unwrap_err(), NoAnswer::Unavailable, "{class:?}");
        assert_eq!(jev.calls(), 0, "{class:?}");
    }
}

#[tokio::test]
async fn generate_standard_uses_only_the_local_model() {
    let local = Scripted::new("local", Some("local text"));
    let cloud = Scripted::new("cloud", Some("cloud text"));
    let l = ladder(Some(&local), None, Some(&cloud));
    let got = l
        .generate(&plugin(), "p", DataClass::Public, STANDARD)
        .await
        .unwrap();
    assert_eq!(got.text, "local text");
    assert_eq!(cloud.calls(), 0);

    // Standard with no local model does not escalate to the cloud.
    let l = ladder(None, None, Some(&cloud));
    let got = l
        .generate(&plugin(), "p", DataClass::Public, STANDARD)
        .await;
    assert_eq!(got.unwrap_err(), NoAnswer::Unavailable);
    assert_eq!(cloud.calls(), 0);
}

#[tokio::test]
async fn generate_high_quality_uses_the_cloud_for_public_text_only() {
    let local = Scripted::new("local", Some("local text"));
    let cloud = Scripted::new("cloud", Some("cloud text"));
    let l = ladder(Some(&local), None, Some(&cloud));
    let got = l
        .generate(&plugin(), "p", DataClass::Public, HIGH)
        .await
        .unwrap();
    assert_eq!(got.text, "cloud text");
    assert_eq!(got.class, DataClass::Public);
    assert_eq!(local.calls(), 0);
    assert!(l.status().cloud.last_call.unwrap().ok);

    // Sensitive stays home: the local model answers.
    for class in [DataClass::Sensitive] {
        let got = l.generate(&plugin(), "p", class, HIGH).await.unwrap();
        assert_eq!(got.text, "local text", "{class:?}");
        assert_eq!(got.class, class);
    }
    assert_eq!(cloud.calls(), 1);
    // And with no local model, sensitive text has no answer at all.
    let l = ladder(None, None, Some(&cloud));
    let got = l.generate(&plugin(), "p", DataClass::Sensitive, HIGH).await;
    assert_eq!(got.unwrap_err(), NoAnswer::Unavailable);
    assert_eq!(cloud.calls(), 1);
}

#[tokio::test]
async fn a_failing_cloud_falls_back_to_the_local_model() {
    let local = Scripted::new("local", Some("local text"));
    let cloud = Scripted::new("cloud", None);
    let l = ladder(Some(&local), None, Some(&cloud));
    let got = l
        .generate(&plugin(), "p", DataClass::Public, HIGH)
        .await
        .unwrap();
    assert_eq!(got.text, "local text");
    assert_eq!(cloud.calls(), 1);
    assert!(!l.status().cloud.last_call.unwrap().ok);

    // Both down: failed, not unavailable.
    let local = Scripted::new("local", None);
    let l = ladder(Some(&local), None, Some(&cloud));
    let got = l.generate(&plugin(), "p", DataClass::Public, HIGH).await;
    assert_eq!(got.unwrap_err(), NoAnswer::Failed);
}

#[tokio::test]
async fn the_gateway_classify_has_a_deadline() {
    struct Slow;
    impl Provider for Slow {
        fn name(&self) -> &'static str {
            "local"
        }
        fn model(&self) -> &str {
            "slow"
        }
        fn chat<'a>(
            &'a self,
            _: &'a ChatRequest,
        ) -> BoxFuture<'a, Result<ChatResponse, ProviderError>> {
            Box::pin(async {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                Err(ProviderError::Network)
            })
        }
    }
    let store = fa_store::Store::open_in_memory(&fa_store::MasterKey::from_bytes([1; 32]))
        .await
        .unwrap();
    let tuning = Tuning {
        classify_deadline: std::time::Duration::from_millis(50),
        ..Tuning::default()
    };
    let gateway = Gateway::with_providers(
        store,
        Arc::new(|| chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap()),
        Providers {
            local: Some(Arc::new(Slow)),
            ..Providers::default()
        },
        Guard::new(),
        Budget::new(),
        tuning,
    );
    let got = gateway
        .classify(&plugin(), "q", &options(), "{}", DataClass::Public)
        .await;
    assert_eq!(got.unwrap_err(), NoAnswer::Failed);
}

fn ladder_knowing(
    local: Option<&Arc<Scripted>>,
    jev: Option<&Arc<Scripted>>,
    cloud: Option<&Arc<Scripted>>,
) -> Ladder {
    let mut known = fa_gateway::Known::new();
    known.add_member("Anna Lee", None);
    let p = |s: Option<&Arc<Scripted>>| s.map(|s| Arc::clone(s) as Arc<dyn Provider>);
    Ladder::new(
        Providers {
            local: p(local),
            jev: p(jev),
            cloud: p(cloud),
        },
        Guard::with_known(known),
        Budget::new(),
        Arc::new(|| chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap()),
    )
}

#[tokio::test]
async fn personal_text_goes_to_the_cloud_redacted_and_comes_back_restored() {
    let cloud = Scripted::new("cloud", Some("A card for [PERSON_1] and [PERSON_2]."));
    let l = ladder_knowing(None, None, Some(&cloud));
    // Labelled public, but it names a member: the guard raises it to personal.
    let got = l
        .generate(
            &plugin(),
            "Write a card for Anna Lee",
            DataClass::Public,
            HIGH,
        )
        .await
        .unwrap();
    assert_eq!(
        *cloud.last_user.lock().unwrap(),
        "Write a card for [PERSON_1]"
    );
    assert_eq!(got.text, "A card for Anna Lee and [PERSON_2].");
    assert_eq!(got.class, DataClass::Personal);
}

#[tokio::test]
async fn text_the_guard_finds_sensitive_stays_home_whatever_the_label() {
    let local = Scripted::new("local", Some("local text"));
    let cloud = Scripted::new("cloud", Some("cloud text"));
    let jev = Scripted::new("jev", Some("urgent"));
    let l = ladder_knowing(Some(&local), Some(&jev), Some(&cloud));
    let got = l
        .generate(&plugin(), "Anna has diabetes", DataClass::Public, HIGH)
        .await
        .unwrap();
    assert_eq!(got.text, "local text");
    assert_eq!(got.class, DataClass::Sensitive);
    let down = Scripted::new("down", None);
    let l = ladder_knowing(Some(&down), Some(&jev), Some(&cloud));
    let got = l
        .classify(
            &plugin(),
            "Does Anna have diabetes?",
            &options(),
            "{}",
            DataClass::Public,
        )
        .await;
    assert_eq!(got.unwrap_err(), NoAnswer::Failed);
    assert_eq!((cloud.calls(), jev.calls()), (0, 0));
}

#[tokio::test]
async fn classify_options_naming_a_member_never_go_to_jev() {
    let jev = Scripted::new("jev", Some("urgent"));
    let l = ladder_knowing(None, Some(&jev), None);
    let names = vec!["Anna Lee".to_owned(), "someone else".to_owned()];
    let got = l
        .classify(&plugin(), "Who is it for?", &names, "{}", DataClass::Public)
        .await;
    assert_eq!(got.unwrap_err(), NoAnswer::Unavailable);
    assert_eq!(jev.calls(), 0);

    // Options that name nobody still go out.
    let got = l
        .classify(&plugin(), "q", &options(), "{}", DataClass::Public)
        .await
        .unwrap();
    assert_eq!(got, "urgent");
    assert_eq!(jev.calls(), 1);
}
