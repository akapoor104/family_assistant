//! The template plugin (`plugins/_template`) builds to a component, loads,
//! and passes every scenario in its `tests/` folder.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use fa_host::scenario::run_scenario;
use fa_host::{Limits, NoObserver, Runtime};
use fa_store::{MasterKey, Store};
use serde_json::Value;

fn template_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/_template")
}

fn build_template() -> PathBuf {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fa-host-template");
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
        .arg(template_dir().join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .expect("run cargo");
    assert!(status.success(), "building the template plugin failed");
    target.join("wasm32-wasip2/release/fa_plugin_template.wasm")
}

#[tokio::test(flavor = "multi_thread")]
async fn template_passes_its_scenarios() {
    let wasm = build_template();
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        template_dir().join("manifest.toml"),
        dir.path().join("manifest.toml"),
    )
    .unwrap();
    std::fs::copy(&wasm, dir.path().join("plugin.wasm")).unwrap();

    let store = Store::open_in_memory(&MasterKey::from_bytes([7; 32]))
        .await
        .unwrap();
    let runtime = Runtime::new(store, Arc::new(NoObserver), Limits::default()).unwrap();
    let plugin = runtime.load_dir(dir.path()).await.unwrap();
    assert_eq!(plugin.manifest().id.as_str(), "template");

    let mut ran = 0;
    let mut failures = Vec::new();
    let mut files: Vec<_> = std::fs::read_dir(template_dir().join("tests"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    for file in files {
        let scenario: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let outcome = run_scenario(&runtime, &plugin, &scenario).await.unwrap();
        ran += 1;
        for f in outcome.failures {
            failures.push(format!("{}: {f}", file.display()));
        }
    }
    assert!(ran > 0, "no scenarios found");
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    // A wrong expectation is reported, not passed.
    let wrong = serde_json::json!({
        "name": "wrong on purpose",
        "steps": [
            { "call": "action", "name": "add_note", "payload": { "text": "x" },
              "expect": { "result": { "message": "Something else" }, "events": [ { "topic": "note.added" } ] } },
            { "call": "summary", "expect": { "error": "denied" } }
        ],
        "expect": { "record_count": 99, "absent_records": [ { "collection": "notes", "id": "n1" } ] }
    });
    let outcome = run_scenario(&runtime, &plugin, &wrong).await.unwrap();
    assert_eq!(outcome.failures.len(), 5, "{:#?}", outcome.failures);
    // Scenarios run against their own stores, not the runtime's.
    assert_eq!(
        runtime
            .store()
            .records()
            .count(&plugin.manifest().id)
            .await
            .unwrap(),
        0
    );
}
