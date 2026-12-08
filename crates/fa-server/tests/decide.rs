//! `decide.*` end to end (WP-4.1): a real plugin component calls the host,
//! the gateway answers through fake model servers on 127.0.0.1, the result
//! comes back as a `decide.result` event with its text, and the stored event
//! never holds the text.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use fa_core::{MemberId, Mode, PluginId, Role, Subject};
use fa_gateway::{CloudConfig, CloudKind, Endpoint, GatewayConfig, Secret};
use fa_host::{CallContext, Viewer};
use fa_server::plugins::Plugins;
use fa_store::{MasterKey, NewMember, RecordScope, Store, Visibility};
use serde_json::{Value, json};

const NOW: &str = "2027-01-04T05:00:00Z";

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/decide_plugin")
}

fn plugin_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fa-server-decide");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let status = Command::new(cargo)
            .args([
                "build",
                "--release",
                "--locked",
                "--target",
                "wasm32-wasip2",
            ])
            .arg("--manifest-path")
            .arg(fixture_dir().join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .status()
            .expect("run cargo");
        assert!(status.success(), "building the decide fixture failed");
        target.join("wasm32-wasip2/release/fa_server_decide_fixture.wasm")
    })
}

/// A fake model server: answers `reply(request body)` as an OpenAI-style
/// chat completion, or replays `fixed` for any request when given. Returns
/// its address and what it was sent.
async fn fake_model(
    reply: fn(&Value) -> String,
    fixed: Option<String>,
) -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let app = Router::new().fallback(move |body: Bytes| {
        let log = log.clone();
        let fixed = fixed.clone();
        async move {
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let text = match fixed {
                Some(text) => text,
                None => json!({
                    "choices": [{"message": {"role": "assistant", "content": reply(&body)}}],
                    "usage": {"prompt_tokens": 5, "completion_tokens": 3},
                })
                .to_string(),
            };
            log.lock().unwrap().push(body);
            (StatusCode::OK, [("content-type", "application/json")], text).into_response()
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

fn local_reply(body: &Value) -> String {
    let user = body["messages"][1]["content"].as_str().unwrap_or_default();
    if user.contains("Options:") {
        "Blue".into()
    } else {
        "Ideas: a framed map".into()
    }
}

struct Env {
    store: Store,
    plugins: Plugins,
    gateway: fa_gateway::Gateway,
    _data: tempfile::TempDir,
    workers: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for Env {
    fn drop(&mut self) {
        for w in &self.workers {
            w.abort();
        }
    }
}

async fn setup(config: GatewayConfig) -> Env {
    let data = tempfile::tempdir().unwrap();
    let dir = data.path().join("plugins/decider/0.1.0");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        fixture_dir().join("manifest.toml"),
        dir.join("manifest.toml"),
    )
    .unwrap();
    std::fs::copy(plugin_wasm(), dir.join("plugin.wasm")).unwrap();

    let store = Store::open_in_memory(&MasterKey::from_bytes([6; 32]))
        .await
        .unwrap();
    let now = chrono::DateTime::parse_from_rfc3339(NOW).unwrap();
    for (id, role) in [("m_admin", Role::Admin), ("m_mom", Role::Adult)] {
        store
            .members()
            .insert(
                NewMember {
                    id: MemberId::parse(id).unwrap(),
                    name: id.into(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some(format!("{id}@example.org")),
                },
                now,
            )
            .await
            .unwrap();
    }
    let clock: fa_server::Clock = Arc::new(move || now);
    let plugins = Plugins::open(store.clone(), data.path(), "America/Los_Angeles")
        .await
        .unwrap();
    plugins.scan(&clock).await;
    let pid = PluginId::parse("decider").unwrap();
    let admin = MemberId::parse("m_admin").unwrap();
    plugins
        .registry()
        .approve(&pid, "0.1.0", &admin, now)
        .await
        .unwrap();
    store
        .enablement()
        .make_available(&pid, &admin, now)
        .await
        .unwrap();
    store
        .enablement()
        .enable(&pid, &Subject::parse("m_mom").unwrap(), &admin, now)
        .await
        .unwrap();

    let gateway = fa_server::decide::build(store.clone(), &config, clock.clone()).unwrap();
    plugins.attach_gateway(gateway.clone());
    let bus = fa_server::bus::build_with_gateway(
        store.clone(),
        plugins.registry().clone(),
        chrono_tz::America::Los_Angeles,
        clock.clone(),
        Some(gateway.clone()),
    );
    plugins.attach_bus(bus.clone());
    let workers = vec![
        bus.spawn(),
        gateway.spawn_worker(fa_server::decide::BusSink::sink(bus, clock)),
    ];
    Env {
        store,
        plugins,
        gateway,
        _data: data,
        workers,
    }
}

impl Env {
    async fn act(&self, name: &str) -> String {
        let pid = PluginId::parse("decider").unwrap();
        let active = self.plugins.registry().active(&pid).await.unwrap();
        let ctx = CallContext {
            viewer: Viewer::Member {
                id: MemberId::parse("m_mom").unwrap(),
                role: Role::Adult,
                mode: Mode::Standard,
            },
            subject: Subject::parse("m_mom").unwrap(),
            visibility: Visibility::Owner,
            now: chrono::DateTime::parse_from_rfc3339(NOW).unwrap(),
            timezone: "America/Los_Angeles".into(),
        };
        let out = self
            .plugins
            .registry()
            .runtime()
            .action(&active, &ctx, name, &json!({}))
            .await
            .unwrap();
        out["message"].as_str().unwrap().to_owned()
    }

    /// What the plugin stored when `decide.result` reached it.
    async fn delivered(&self, request: &str) -> Value {
        let scope = RecordScope::owner(
            PluginId::parse("decider").unwrap(),
            Subject::parse("m_mom").unwrap(),
        );
        for _ in 0..200 {
            if let Some(r) = self
                .store
                .records()
                .get(&scope, "results", request)
                .await
                .unwrap()
            {
                return r.body;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("decide.result for {request} was never delivered");
    }

    async fn stored_event_payload(&self, request: &str) -> String {
        let (payload,): (String,) = sqlx::query_as(
            "SELECT payload FROM events WHERE topic = 'decide.result' AND payload LIKE ?",
        )
        .bind(format!("%{request}%"))
        .fetch_one(self.store.pool())
        .await
        .unwrap();
        payload
    }
}

fn local_only(url: &str) -> GatewayConfig {
    GatewayConfig {
        local: Some(Endpoint {
            url: format!("{url}/v1"),
            api_key: None,
            model: "llama3.2".into(),
        }),
        jev: None,
        cloud: None,
        ..GatewayConfig::default()
    }
}

#[tokio::test]
async fn generate_arrives_as_decide_result_with_text_and_the_stored_event_has_none() {
    let (url, seen) = fake_model(local_reply, None).await;
    let env = setup(local_only(&url)).await;

    let request = env.act("generate").await;
    assert!(request.starts_with("req_"), "{request}");
    let delivered = env.delivered(&request).await;
    let payload = &delivered["payload"];
    assert_eq!(payload["request"], request);
    assert_eq!(payload["tag"], "gifts");
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["text"], "Ideas: a framed map");
    assert_eq!(delivered["class"], "personal");

    // The model saw the prompt; the stored event did not get the text.
    assert!(
        seen.lock().unwrap()[0]["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains("Gift ideas for Sam")
    );
    let stored = env.stored_event_payload(&request).await;
    assert!(
        !stored.contains("framed map") && !stored.contains("text"),
        "{stored}"
    );
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(
        stored,
        json!({"request": request, "tag": "gifts", "ok": true})
    );

    // The System screen's view of the local model.
    let status = env.gateway.status();
    assert!(status.local.configured && status.local.last_call.unwrap().ok);
    assert!(!status.jev.configured && !status.cloud.configured);
}

#[tokio::test]
async fn classify_answers_in_the_call() {
    let (url, _) = fake_model(local_reply, None).await;
    let env = setup(local_only(&url)).await;
    // The model said "Blue"; the plugin gets its own option back.
    assert_eq!(env.act("classify").await, "blue");
    // Bad input is refused by the host before any model is asked.
    assert_eq!(env.act("classify_bad").await, "error=invalid");
    assert_eq!(env.act("generate_bad_opts").await, "error=invalid");
    assert_eq!(env.act("research_sensitive").await, "error=denied");
}

#[tokio::test]
async fn an_unconfigured_ladder_still_gives_the_plugin_a_result() {
    let env = setup(GatewayConfig {
        local: None,
        jev: None,
        cloud: None,
        ..GatewayConfig::default()
    })
    .await;
    assert_eq!(env.act("classify").await, "error=unavailable");
    let request = env.act("generate").await;
    let delivered = env.delivered(&request).await;
    assert_eq!(
        delivered["payload"],
        json!({"request": request, "tag": "gifts", "ok": false, "reason": "unavailable"})
    );
}

#[tokio::test]
async fn high_quality_goes_to_the_cloud_for_public_text_only() {
    let (local_url, local_seen) = fake_model(local_reply, None).await;
    let anthropic = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fa-gateway/tests/fixtures/anthropic_text.json"),
    )
    .unwrap();
    let (cloud_url, cloud_seen) = fake_model(local_reply, Some(anthropic)).await;
    let mut config = local_only(&local_url);
    config.cloud = Some(CloudConfig {
        kind: CloudKind::Anthropic,
        endpoint: Endpoint {
            url: cloud_url,
            api_key: Some(Secret::new("ak-test")),
            model: "claude-haiku-5-5".into(),
        },
    });
    // Hosted steps need a reviewed price list (WP-4.3).
    let pack = include_str!("../../fa-gateway/data/pricing.json")
        .replace("\"reviewer\": null", "\"reviewer\": \"Test Reviewer\"");
    config.budget.pricing = fa_gateway::Pricing::parse(&pack).unwrap();
    let env = setup(config).await;

    // Public and high quality: the cloud answers.
    let request = env.act("generate_high").await;
    let delivered = env.delivered(&request).await;
    assert_eq!(delivered["payload"]["text"], "Here is a short answer.");
    assert_eq!(delivered["class"], "public");
    assert_eq!(cloud_seen.lock().unwrap().len(), 1);

    // Personal text stays home even with a cloud configured.
    let request = env.act("generate").await;
    let delivered = env.delivered(&request).await;
    assert_eq!(delivered["payload"]["text"], "Ideas: a framed map");
    assert_eq!(cloud_seen.lock().unwrap().len(), 1);
    assert_eq!(local_seen.lock().unwrap().len(), 1);
}

/// A gateway with a cloud step of `kind` at `url` and a reviewed price list.
fn with_cloud(kind: CloudKind, url: String) -> GatewayConfig {
    let mut config = GatewayConfig {
        local: None,
        jev: None,
        cloud: Some(CloudConfig {
            kind,
            endpoint: Endpoint {
                url,
                api_key: Some(Secret::new("ak-test")),
                model: "claude-haiku-5-5".into(),
            },
        }),
        ..GatewayConfig::default()
    };
    let pack = include_str!("../../fa-gateway/data/pricing.json")
        .replace("\"reviewer\": null", "\"reviewer\": \"Test Reviewer\"");
    config.budget.pricing = fa_gateway::Pricing::parse(&pack).unwrap();
    config
}

#[tokio::test]
async fn research_arrives_as_decide_result_with_text_and_sources() {
    let search = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fa-gateway/tests/fixtures/anthropic_search.json"),
    )
    .unwrap();
    let (cloud_url, cloud_seen) = fake_model(local_reply, Some(search)).await;
    let env = setup(with_cloud(CloudKind::Anthropic, cloud_url)).await;

    let request = env.act("research").await;
    assert!(request.starts_with("req_"), "{request}");
    let delivered = env.delivered(&request).await;
    let payload = &delivered["payload"];
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["tag"], "tents");
    assert_eq!(payload["text"], "Let me search.Keep it under 40C.");
    assert_eq!(
        payload["sources"],
        json!([
            {"title": "Page A", "url": "https://example.org/a"},
            {"title": "Page B", "url": "https://example.org/b"},
            {"title": "Page C", "url": "https://example.org/c"},
        ])
    );
    assert_eq!(delivered["class"], "public");

    // The model was asked with the search tool, 5 uses at most.
    let sent = cloud_seen.lock().unwrap()[0].clone();
    assert_eq!(sent["tools"][0]["name"], "web_search");
    assert_eq!(sent["tools"][0]["max_uses"], 5);
    assert!(
        sent["system"]
            .as_str()
            .unwrap()
            .contains("at most 60 words")
    );

    // The stored event never holds the text or the sources.
    let stored: Value = serde_json::from_str(&env.stored_event_payload(&request).await).unwrap();
    assert_eq!(
        stored,
        json!({"request": request, "tag": "tents", "ok": true})
    );
}

#[tokio::test]
async fn a_personal_research_question_is_redacted_going_out_and_restored_coming_back() {
    let reply = json!({
        "id": "msg_2", "type": "message", "role": "assistant", "model": "claude-haiku-5-5",
        "content": [
            {"type": "web_search_tool_result", "tool_use_id": "s1", "content": [
                {"type": "web_search_result", "url": "https://example.org/g", "title": "Gifts for [EMAIL_1]"}
            ]},
            {"type": "text", "text": "Ask [EMAIL_1] what they like."}
        ],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 100, "output_tokens": 20, "server_tool_use": {"web_search_requests": 1}}
    })
    .to_string();
    let (cloud_url, cloud_seen) = fake_model(local_reply, Some(reply)).await;
    let env = setup(with_cloud(CloudKind::Anthropic, cloud_url)).await;

    let request = env.act("research_personal").await;
    let delivered = env.delivered(&request).await;
    let payload = &delivered["payload"];
    assert_eq!(payload["text"], "Ask alice@example.org what they like.");
    assert_eq!(
        payload["sources"][0]["title"],
        "Gifts for alice@example.org"
    );
    assert_eq!(payload["sources"][0]["url"], "https://example.org/g");
    assert_eq!(delivered["class"], "personal");

    let sent = cloud_seen.lock().unwrap()[0].to_string();
    assert!(sent.contains("[EMAIL_1]") && !sent.contains("alice@example.org"));
    let stored = env.stored_event_payload(&request).await;
    assert!(!stored.contains("alice") && !stored.contains("what they like"));
}

#[tokio::test]
async fn research_with_a_cloud_that_cannot_search_is_unavailable() {
    let (cloud_url, cloud_seen) = fake_model(local_reply, None).await;
    let env = setup(with_cloud(CloudKind::OpenAi, cloud_url)).await;
    let request = env.act("research").await;
    let delivered = env.delivered(&request).await;
    assert_eq!(
        delivered["payload"],
        json!({"request": request, "tag": "tents", "ok": false, "reason": "unavailable"})
    );
    assert!(cloud_seen.lock().unwrap().is_empty());
}
