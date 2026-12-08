//! The job queue: enqueue, run, hand over, restart pickup, pruning.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use fa_core::{DataClass, MemberId, PluginId, RequestId, Subject, Timestamp};
use fa_gateway::{
    BoxFuture, Budget, ChatRequest, ChatResponse, Clock, DecideOptions, Delivery, Gateway,
    GatewayError, Guard, NewRequest, Outcome, Provider, ProviderError, Providers, Quality,
    ResultSink, Tuning, Usage,
};
use fa_store::{JobKind, MasterKey, Store};

fn at(s: &str) -> Timestamp {
    chrono::DateTime::parse_from_rfc3339(s).unwrap()
}

struct Echo;
impl Provider for Echo {
    fn name(&self) -> &'static str {
        "local"
    }
    fn model(&self) -> &str {
        "echo"
    }
    fn chat<'a>(
        &'a self,
        r: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<ChatResponse, ProviderError>> {
        Box::pin(std::future::ready(Ok(ChatResponse {
            text: format!("local: {}", r.user),
            usage: Usage::default(),
            sources: vec![],
        })))
    }
}

struct Hang;
impl Provider for Hang {
    fn name(&self) -> &'static str {
        "local"
    }
    fn model(&self) -> &str {
        "hang"
    }
    fn chat<'a>(
        &'a self,
        _: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<ChatResponse, ProviderError>> {
        Box::pin(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Err(ProviderError::Network)
        })
    }
}

#[derive(Default)]
struct Sink {
    seen: Mutex<Vec<Delivery>>,
    fail: Mutex<bool>,
    wake: tokio::sync::Notify,
}

impl ResultSink for Sink {
    fn deliver<'a>(&'a self, d: &'a Delivery) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if *self.fail.lock().unwrap() {
                return Err("bus is down".into());
            }
            self.seen.lock().unwrap().push(d.clone());
            self.wake.notify_one();
            Ok(())
        })
    }
}

struct Env {
    store: Store,
    clock: Clock,
    now: Arc<Mutex<Timestamp>>,
}

async fn env() -> Env {
    let store = Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
        .await
        .unwrap();
    let now = Arc::new(Mutex::new(at("2027-01-01T00:00:00Z")));
    let n = now.clone();
    Env {
        store,
        clock: Arc::new(move || *n.lock().unwrap()),
        now,
    }
}

fn gateway(env: &Env, local: Option<Arc<dyn Provider>>, tuning: Tuning) -> Gateway {
    Gateway::with_providers(
        env.store.clone(),
        env.clock.clone(),
        Providers {
            local,
            ..Providers::default()
        },
        Guard::new(),
        Budget::new(),
        tuning,
    )
}

fn request(class: DataClass, kind: JobKind) -> NewRequest {
    NewRequest {
        plugin: PluginId::parse("gifts").unwrap(),
        subject: Subject::parse("m_a").unwrap(),
        viewer: Some(MemberId::parse("m_a").unwrap()),
        kind,
        data_class: class,
        options: DecideOptions {
            tag: Some("gift:b_1".into()),
            quality: Quality::Standard,
            max_words: None,
        },
        prompt: "ideas for Sam".into(),
    }
}

async fn drain(g: &Gateway, sink: &Sink) {
    for _ in 0..10 {
        if !g.pass(sink).await {
            return;
        }
    }
}

type Sealing = (
    Option<String>,
    Option<Vec<u8>>,
    Option<String>,
    Option<Vec<u8>>,
);

async fn raw(env: &Env, id: &RequestId) -> Sealing {
    sqlx::query_as(
        "SELECT prompt, prompt_sealed, result, result_sealed FROM decide_jobs WHERE id = ?",
    )
    .bind(id.as_str())
    .fetch_one(env.store.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_generate_job_runs_and_is_handed_over_without_text() {
    let env = env().await;
    let g = gateway(&env, Some(Arc::new(Echo)), Tuning::default());
    let sink = Sink::default();
    let id = g
        .enqueue(request(DataClass::Personal, JobKind::Generate))
        .await
        .unwrap();
    assert!(id.as_str().starts_with("req_"));
    assert_eq!(g.outcome(&id).await.unwrap(), Some(Outcome::Pending));

    drain(&g, &sink).await;
    let seen = sink.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    let d = &seen[0];
    assert_eq!(d.request, id);
    assert!(d.ok);
    assert_eq!(d.event_class(), DataClass::Personal);
    assert_eq!(
        d.event_id(),
        format!("evt_{}", id.as_str().trim_start_matches("req_"))
    );
    let payload = d.payload();
    assert_eq!(payload["request"], id.as_str());
    assert_eq!(payload["tag"], "gift:b_1");
    assert_eq!(payload["ok"], true);
    // The payload never holds the text.
    assert!(payload.get("text").is_none() && payload.get("sources").is_none());
    assert!(!payload.to_string().contains("Sam"));

    // The gateway holds it, sealed because the job is personal.
    match g.outcome(&id).await.unwrap().unwrap() {
        Outcome::Answer(r) => assert_eq!(r.text, "local: ideas for Sam"),
        other => panic!("{other:?}"),
    }
    let (prompt, prompt_sealed, result, result_sealed) = raw(&env, &id).await;
    assert!(prompt.is_none() && prompt_sealed.is_some());
    assert!(result.is_none() && result_sealed.is_some());
}

#[tokio::test]
async fn a_public_job_is_stored_plain_and_event_class_is_public() {
    let env = env().await;
    let g = gateway(&env, Some(Arc::new(Echo)), Tuning::default());
    let sink = Sink::default();
    let id = g
        .enqueue(request(DataClass::Public, JobKind::Generate))
        .await
        .unwrap();
    drain(&g, &sink).await;
    assert_eq!(
        sink.seen.lock().unwrap()[0].event_class(),
        DataClass::Public
    );
    let (prompt, _, result, result_sealed) = raw(&env, &id).await;
    assert_eq!(prompt.as_deref(), Some("ideas for Sam"));
    assert!(result.is_some() && result_sealed.is_none());
}

#[tokio::test]
async fn a_sensitive_job_event_is_personal_and_sealed() {
    let env = env().await;
    let g = gateway(&env, Some(Arc::new(Echo)), Tuning::default());
    let sink = Sink::default();
    let id = g
        .enqueue(request(DataClass::Sensitive, JobKind::Generate))
        .await
        .unwrap();
    drain(&g, &sink).await;
    assert_eq!(
        sink.seen.lock().unwrap()[0].event_class(),
        DataClass::Personal
    );
    assert!(raw(&env, &id).await.3.is_some());
}

#[tokio::test]
async fn an_unconfigured_ladder_completes_with_unavailable() {
    let env = env().await;
    let g = gateway(&env, None, Tuning::default());
    let sink = Sink::default();
    let id = g
        .enqueue(request(DataClass::Personal, JobKind::Generate))
        .await
        .unwrap();
    drain(&g, &sink).await;
    let d = sink.seen.lock().unwrap()[0].clone();
    assert!(!d.ok);
    assert_eq!(d.reason.as_deref(), Some("unavailable"));
    assert_eq!(d.payload()["reason"], "unavailable");
    assert_eq!(
        g.outcome(&id).await.unwrap(),
        Some(Outcome::NoAnswer("unavailable".into()))
    );
}

#[tokio::test]
async fn research_without_a_search_capable_cloud_is_unavailable_and_sensitive_is_refused() {
    let env = env().await;
    let g = gateway(&env, Some(Arc::new(Echo)), Tuning::default());
    let sink = Sink::default();
    g.enqueue(request(DataClass::Public, JobKind::Research))
        .await
        .unwrap();
    drain(&g, &sink).await;
    assert_eq!(
        sink.seen.lock().unwrap()[0].reason.as_deref(),
        Some("unavailable")
    );
    let refused = g
        .enqueue(request(DataClass::Sensitive, JobKind::Research))
        .await;
    assert!(matches!(refused, Err(GatewayError::Invalid(_))));
    let mut empty = request(DataClass::Public, JobKind::Generate);
    empty.prompt = "  ".into();
    assert!(matches!(
        g.enqueue(empty).await,
        Err(GatewayError::Invalid(_))
    ));
}

#[tokio::test]
async fn a_queued_job_survives_a_restart() {
    let env = env().await;
    let before = gateway(&env, Some(Arc::new(Echo)), Tuning::default());
    let id = before
        .enqueue(request(DataClass::Personal, JobKind::Generate))
        .await
        .unwrap();
    // The server stops with the job still queued, and one marked running.
    env.store
        .decide_jobs()
        .mark_running(&id, (env.clock)())
        .await
        .unwrap();
    drop(before);

    let after = gateway(&env, Some(Arc::new(Echo)), Tuning::default());
    let sink = Sink::default();
    drain(&after, &sink).await;
    assert_eq!(sink.seen.lock().unwrap().len(), 1);
    assert!(matches!(
        after.outcome(&id).await.unwrap(),
        Some(Outcome::Answer(_))
    ));
}

#[tokio::test]
async fn a_finished_job_is_handed_over_again_until_the_sink_takes_it() {
    let env = env().await;
    let g = gateway(&env, Some(Arc::new(Echo)), Tuning::default());
    let sink = Sink::default();
    *sink.fail.lock().unwrap() = true;
    g.enqueue(request(DataClass::Personal, JobKind::Generate))
        .await
        .unwrap();
    drain(&g, &sink).await;
    assert!(sink.seen.lock().unwrap().is_empty());
    assert_eq!(
        env.store.decide_jobs().undelivered(10).await.unwrap().len(),
        1
    );

    // A new process, the bus is back.
    *sink.fail.lock().unwrap() = false;
    let after = gateway(&env, Some(Arc::new(Echo)), Tuning::default());
    drain(&after, &sink).await;
    let seen = sink.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].ok);
    assert!(
        env.store
            .decide_jobs()
            .undelivered(10)
            .await
            .unwrap()
            .is_empty()
    );
    // Not handed over a third time.
    drain(&after, &sink).await;
    assert_eq!(sink.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_slow_model_times_out_as_failed() {
    let env = env().await;
    let tuning = Tuning {
        request_timeout: Duration::from_millis(50),
        ..Tuning::default()
    };
    let g = gateway(&env, Some(Arc::new(Hang)), tuning);
    let sink = Sink::default();
    g.enqueue(request(DataClass::Personal, JobKind::Generate))
        .await
        .unwrap();
    drain(&g, &sink).await;
    assert_eq!(
        sink.seen.lock().unwrap()[0].reason.as_deref(),
        Some("failed")
    );
}

#[tokio::test]
async fn delivered_jobs_are_pruned_after_the_keep_time() {
    let env = env().await;
    let g = gateway(&env, Some(Arc::new(Echo)), Tuning::default());
    let sink = Sink::default();
    let id = g
        .enqueue(request(DataClass::Personal, JobKind::Generate))
        .await
        .unwrap();
    drain(&g, &sink).await;
    *env.now.lock().unwrap() = at("2027-01-05T00:00:00Z");
    g.pass(&sink).await;
    assert!(g.outcome(&id).await.unwrap().is_some());
    *env.now.lock().unwrap() = at("2027-01-09T00:00:00Z");
    g.pass(&sink).await;
    assert_eq!(g.outcome(&id).await.unwrap(), None);
}

#[tokio::test]
async fn the_worker_wakes_on_enqueue() {
    let env = env().await;
    let g = gateway(&env, Some(Arc::new(Echo)), Tuning::default());
    let sink = Arc::new(Sink::default());
    let worker = g.spawn_worker(sink.clone());
    g.enqueue(request(DataClass::Personal, JobKind::Generate))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), sink.wake.notified())
        .await
        .expect("delivered without waiting for the poll");
    assert_eq!(sink.seen.lock().unwrap().len(), 1);
    worker.abort();
}
