//! The `peer` service through a real component (the fa-host fixture): the
//! manifest must grant the service and list the peer; the observer (the
//! server) decides consent; a summary asked for a peer cannot ask for peers
//! itself (WP-2.3).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};

use chrono::DateTime;
use fa_core::{MemberId, Mode, Role, Subject};
use fa_host::{
    CallContext, Limits, LoadedPlugin, NoObserver, Observer, PeerError, PeerRequest, Runtime,
    Viewer,
};
use fa_store::{MasterKey, Store, Visibility};
use serde_json::{Value, json};

mod common;
use common::{fixture_dir, fixture_wasm};

fn at() -> fa_core::Timestamp {
    DateTime::parse_from_rfc3339("2027-01-02T09:30:00-08:00").unwrap()
}

fn ctx(subject: &str) -> CallContext {
    CallContext {
        viewer: Viewer::Member {
            id: MemberId::parse("m_viewer").unwrap(),
            role: Role::Adult,
            mode: Mode::Standard,
        },
        subject: Subject::parse(subject).unwrap(),
        visibility: Visibility::OthersView,
        now: at(),
        timezone: "America/Los_Angeles".into(),
    }
}

/// Answers `none` for `m_private`, otherwise runs the peer's summary.
#[derive(Default)]
struct Peers {
    host: OnceLock<(Runtime, LoadedPlugin)>,
    asked: Mutex<Vec<PeerRequest>>,
}

struct Obs(Arc<Peers>);

impl Observer for Obs {
    fn peer_summary<'a>(
        &'a self,
        request: &'a PeerRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Value>, PeerError>> + Send + 'a>> {
        Box::pin(async move {
            self.0.asked.lock().unwrap().push(request.clone());
            if request.subject.as_str() == "m_private" {
                return Ok(None);
            }
            let (runtime, plugin) = self.0.host.get().ok_or(PeerError::Unavailable)?;
            let ctx = CallContext {
                viewer: request.viewer.clone(),
                subject: request.subject.clone(),
                visibility: Visibility::OthersView,
                now: request.now,
                timezone: request.timezone.clone(),
            };
            runtime
                .peer_summary(plugin, &ctx)
                .await
                .map(Some)
                .map_err(|_| PeerError::Unavailable)
        })
    }
}

/// The fixture as `fixture`, with `peer` granted for `peers` when given.
fn folder(peers: Option<&str>) -> tempfile::TempDir {
    folder_as("fixture", peers)
}

/// The fixture's code under another id.
fn folder_as(id: &str, peers: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture_wasm(), dir.path().join("plugin.wasm")).unwrap();
    let mut manifest = std::fs::read_to_string(fixture_dir().join("manifest.toml"))
        .unwrap()
        .replace(
            "id          = \"fixture\"",
            &format!("id          = \"{id}\""),
        )
        .replace("schedule.fixture.tick", &format!("schedule.{id}.tick"));
    if let Some(list) = peers {
        manifest = manifest.replace(
            "services       = [\"store\", \"bus\", \"tasks\", \"log\"]",
            &format!("services       = [\"store\", \"bus\", \"tasks\", \"log\", \"peer\"]\npeers = [{list}]"),
        );
    }
    std::fs::write(dir.path().join("manifest.toml"), manifest).unwrap();
    dir
}

async fn store() -> Store {
    Store::open_in_memory(&MasterKey::from_bytes([8; 32]))
        .await
        .unwrap()
}

async fn ask(runtime: &Runtime, plugin: &LoadedPlugin, subject: &str, peer: &str) -> String {
    let out = runtime
        .action(plugin, &ctx(subject), "peer", &json!({ "id": peer }))
        .await
        .unwrap();
    out["message"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn peer_needs_the_service_and_the_listing() {
    let peers = Arc::new(Peers::default());
    let runtime = Runtime::new(
        store().await,
        Arc::new(Obs(peers.clone())),
        Limits::default(),
    )
    .unwrap();

    let without = folder(None);
    let plugin = runtime.load_dir(without.path()).await.unwrap();
    assert_eq!(
        ask(&runtime, &plugin, "m_a", "fixture").await,
        "error=denied"
    );

    let listed = folder(Some("\"other\""));
    let plugin = runtime.load_dir(listed.path()).await.unwrap();
    assert_eq!(
        ask(&runtime, &plugin, "m_a", "fixture").await,
        "error=denied"
    );
    // Nothing reached the server for a refused call.
    assert!(peers.asked.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_without_peers_answers_unavailable() {
    let runtime = Runtime::new(store().await, Arc::new(NoObserver), Limits::default()).unwrap();
    let dir = folder(Some("\"buddy\""));
    let plugin = runtime.load_dir(dir.path()).await.unwrap();
    assert_eq!(
        ask(&runtime, &plugin, "m_a", "buddy").await,
        "error=unavailable"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_decides_and_peer_calls_do_not_nest() {
    let peers = Arc::new(Peers::default());
    let runtime = Runtime::new(
        store().await,
        Arc::new(Obs(peers.clone())),
        Limits::default(),
    )
    .unwrap();
    let dir = folder(Some("\"buddy\""));
    let plugin = runtime.load_dir(dir.path()).await.unwrap();
    // The peer may itself read `fixture`'s summary, but not inside a peer call.
    let buddy_dir = folder_as("buddy", Some("\"fixture\""));
    let buddy = runtime.load_dir(buddy_dir.path()).await.unwrap();
    assert!(peers.host.set((runtime.clone(), buddy)).is_ok());

    // Allowed: the peer's summary card, in which the nested peer call was
    // refused as unavailable.
    let card: Value = serde_json::from_str(&ask(&runtime, &plugin, "m_a", "buddy").await).unwrap();
    assert_eq!(card["headline"], "All good");
    assert_eq!(card["metrics"][0]["value"], "unavailable");
    // Not allowed: none, as the contract says.
    assert_eq!(ask(&runtime, &plugin, "m_private", "buddy").await, "none");

    let asked = peers.asked.lock().unwrap();
    // The nested call never reached the server.
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].caller.as_str(), "fixture");
    assert_eq!(asked[0].peer.as_str(), "buddy");
    assert_eq!(asked[0].subject.as_str(), "m_a");
    assert_eq!(asked[0].now, at());
    assert!(matches!(&asked[0].viewer, Viewer::Member { id, .. } if id.as_str() == "m_viewer"));
}
