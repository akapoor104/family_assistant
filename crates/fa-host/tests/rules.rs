//! `decide.rules` through a real component: the fixture plugin calls it with
//! decision tables from its version folder's `assets/`.

use std::sync::Arc;

use chrono::DateTime;
use fa_core::{MemberId, Mode, Role, Subject};
use fa_host::{CallContext, Limits, LoadedPlugin, NoObserver, Runtime, Viewer};
use fa_store::{MasterKey, Store, Visibility};
use serde_json::{Value, json};

mod common;
use common::{fixture_dir, fixture_wasm, template_dir};

struct Rig {
    runtime: Runtime,
    plugin: LoadedPlugin,
    dir: tempfile::TempDir,
}

/// The fixture with `decide = ["rules"]` granted (or not), the template's
/// table and a collect table in `assets/`.
async fn rig(grant: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture_wasm(), dir.path().join("plugin.wasm")).unwrap();
    let mut manifest = std::fs::read_to_string(fixture_dir().join("manifest.toml")).unwrap();
    if grant {
        manifest = manifest.replace(
            "services       = [\"store\", \"bus\", \"tasks\", \"log\"]",
            "services       = [\"store\", \"bus\", \"tasks\", \"log\", \"decide\"]\ndecide         = [\"rules\"]",
        );
        assert!(manifest.contains("decide"));
    }
    std::fs::write(dir.path().join("manifest.toml"), manifest).unwrap();
    let assets = dir.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    std::fs::copy(
        template_dir().join("assets/summary-status.json"),
        assets.join("summary-status.json"),
    )
    .unwrap();
    std::fs::write(
        assets.join("tiers.json"),
        json!({ "nodes": [
            { "id": "i", "type": "inputNode" },
            { "id": "t", "type": "decisionTableNode", "content": {
                "hitPolicy": "collect",
                "inputs": [{ "id": "n", "field": "n" }],
                "outputs": [{ "id": "l", "field": "label" }],
                "rules": [
                    { "n": "[1..10]", "l": "\"low\"" },
                    { "n": "> 5", "l": "\"high\"" } ] } },
            { "id": "o", "type": "outputNode" } ] })
        .to_string(),
    )
    .unwrap();
    let store = Store::open_in_memory(&MasterKey::from_bytes([5; 32]))
        .await
        .unwrap();
    let runtime = Runtime::new(store, Arc::new(NoObserver), Limits::default()).unwrap();
    let plugin = runtime.load_dir(dir.path()).await.unwrap();
    Rig {
        runtime,
        plugin,
        dir,
    }
}

fn ctx() -> CallContext {
    CallContext {
        subject: Subject::parse("m_parent1").unwrap(),
        visibility: Visibility::Owner,
        viewer: Viewer::Member {
            id: MemberId::parse("m_parent1").unwrap(),
            role: Role::Adult,
            mode: Mode::Standard,
        },
        now: DateTime::parse_from_rfc3339("2027-01-02T09:30:00-08:00").unwrap(),
        timezone: "UTC".to_owned(),
    }
}

impl Rig {
    /// The fixture's answer: the table's JSON, or `error=<kind>`.
    async fn rules(&self, table: &str, input: &str) -> String {
        let payload: Value = serde_json::from_str(input).unwrap_or(Value::Null);
        let out = self
            .runtime
            .action(&self.plugin, &ctx(), &format!("rules:{table}"), &payload)
            .await;
        out.unwrap()["message"].as_str().unwrap().to_owned()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_templates_table_works_end_to_end() {
    let r = rig(true).await;
    for (open, status) in [
        (0, "ok"),
        (1, "attention"),
        (20, "attention"),
        (21, "urgent"),
    ] {
        let out = r
            .rules("summary-status", &json!({ "open": open }).to_string())
            .await;
        assert_eq!(
            serde_json::from_str::<Value>(&out).unwrap(),
            json!({ "status": status }),
            "open={open}"
        );
    }
    let out = r.rules("tiers", r#"{"n":7}"#).await;
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap(),
        json!([{ "label": "low" }, { "label": "high" }])
    );
    let out = r.rules("tiers", r#"{"n":0}"#).await;
    assert_eq!(out, "[]");
}

#[tokio::test(flavor = "multi_thread")]
async fn needs_the_grant() {
    let r = rig(false).await;
    assert_eq!(r.rules("summary-status", "{}").await, "error=denied");
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_names_and_missing_tables_are_invalid() {
    let r = rig(true).await;
    // A file outside assets/ that a path name would reach.
    std::fs::write(r.dir.path().join("secret.json"), "{}").unwrap();
    for name in [
        "../secret",
        "a/b",
        "Summary-status",
        "",
        "nope",
        "summary-status.json",
    ] {
        assert_eq!(r.rules(name, "{}").await, "error=invalid", "{name:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_and_oversized_input_is_invalid() {
    let r = rig(true).await;
    // The fixture sends the payload as it is; a non-JSON payload cannot be
    // built with `action`, so check the oversized and the odd shapes here.
    let big = json!({ "open": 1, "pad": "x".repeat(70 * 1024) }).to_string();
    assert_eq!(r.rules("summary-status", &big).await, "error=invalid");
    // Another shape still evaluates (a missing field is null).
    assert_eq!(
        r.rules("summary-status", r#"{"other":1}"#).await,
        r#"{"status":"attention"}"#
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_table_is_invalid() {
    let r = rig(true).await;
    std::fs::write(r.dir.path().join("assets/broken.json"), "{").unwrap();
    std::fs::write(
        r.dir.path().join("assets/calc.json"),
        json!({ "nodes": [{ "id": "f", "type": "functionNode" }] }).to_string(),
    )
    .unwrap();
    assert_eq!(r.rules("broken", "{}").await, "error=invalid");
    assert_eq!(r.rules("calc", "{}").await, "error=invalid");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_table_is_compiled_once_per_loaded_version() {
    let r = rig(true).await;
    let first = r.rules("summary-status", r#"{"open":0}"#).await;
    // The file is gone, the loaded version still answers: it was cached.
    std::fs::remove_file(r.dir.path().join("assets/summary-status.json")).unwrap();
    assert_eq!(r.rules("summary-status", r#"{"open":0}"#).await, first);
    // A table never read before is missing.
    assert_eq!(r.rules("gone", "{}").await, "error=invalid");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn links_out_of_assets_are_refused() {
    let r = rig(true).await;
    let outside = tempfile::tempdir().unwrap();
    let table = std::fs::read(r.dir.path().join("assets/summary-status.json")).unwrap();
    std::fs::write(outside.path().join("t.json"), table).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("t.json"),
        r.dir.path().join("assets/leak.json"),
    )
    .unwrap();
    assert_eq!(r.rules("leak", r#"{"open":0}"#).await, "error=invalid");
}
