//! The `tasks` service through a real component (the fa-host fixture): upsert
//! is idempotent, the data class ceiling holds, assignment outside the
//! household becomes a request, and the scenario runner's task expectations
//! work (WP-2.5).

use std::sync::Arc;

use chrono::DateTime;
use fa_bus::Tasks;
use fa_core::{HouseholdId, MemberId, Mode, Role, Subject};
use fa_host::scenario::run_scenario;
use fa_host::{CallContext, Limits, Observer, Runtime, Viewer};
use fa_store::{MasterKey, NewMember, Store, Visibility};
use serde_json::{Value, json};

mod common;
use common::{fixture_dir, fixture_wasm};

struct WithTasks(Tasks);

impl Observer for WithTasks {
    fn tasks(&self) -> Option<Tasks> {
        Some(self.0.clone())
    }
}

fn at() -> fa_core::Timestamp {
    DateTime::parse_from_rfc3339("2027-01-02T09:30:00-08:00").unwrap()
}

fn ctx(viewer: &str, subject: &str) -> CallContext {
    CallContext {
        viewer: Viewer::Member {
            id: MemberId::parse(viewer).unwrap(),
            role: Role::Adult,
            mode: Mode::Standard,
        },
        subject: Subject::parse(subject).unwrap(),
        visibility: Visibility::Owner,
        now: at(),
        timezone: "America/Los_Angeles".into(),
    }
}

struct Env {
    runtime: Runtime,
    plugin: fa_host::LoadedPlugin,
    store: Store,
    _dir: tempfile::TempDir,
}

async fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture_wasm(), dir.path().join("plugin.wasm")).unwrap();
    std::fs::copy(
        fixture_dir().join("manifest.toml"),
        dir.path().join("manifest.toml"),
    )
    .unwrap();
    let store = Store::open_in_memory(&MasterKey::from_bytes([4; 32]))
        .await
        .unwrap();
    let home = HouseholdId::parse("h_home").unwrap();
    store
        .households()
        .insert(&home, "Home", at())
        .await
        .unwrap();
    for (id, in_home) in [
        ("m_parent1", true),
        ("m_parent2", true),
        ("m_outsider", false),
    ] {
        let id = MemberId::parse(id).unwrap();
        let new = NewMember {
            id: id.clone(),
            name: id.to_string(),
            role: Role::Adult,
            mode: Mode::Standard,
            birth_year: None,
            email: None,
        };
        store.members().insert(new, at()).await.unwrap();
        if in_home {
            store
                .households()
                .add_member(&home, &id, at())
                .await
                .unwrap();
        }
        // A plugin's tasks show only while it is on for their owner.
        let plugin = fa_core::PluginId::parse("fixture").unwrap();
        let en = store.enablement();
        en.make_available(&plugin, &id, at()).await.unwrap();
        en.enable(&plugin, &Subject::Member(id.clone()), &id, at())
            .await
            .unwrap();
    }
    let tasks = Tasks::new(store.clone(), chrono_tz::America::Los_Angeles);
    let runtime =
        Runtime::new(store.clone(), Arc::new(WithTasks(tasks)), Limits::default()).unwrap();
    let plugin = runtime.load_dir(dir.path()).await.unwrap();
    Env {
        runtime,
        plugin,
        store,
        _dir: dir,
    }
}

impl Env {
    async fn message(&self, ctx: &CallContext, action: &str, payload: Value) -> String {
        let out = self
            .runtime
            .action(&self.plugin, ctx, action, &payload)
            .await
            .unwrap();
        out["message"].as_str().unwrap().to_owned()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn upsert_is_idempotent_and_listed() {
    let e = env().await;
    let c = ctx("m_parent1", "m_parent1");
    let task = json!({ "source_ref": "v1:oil", "title": "Change oil", "data_class": "personal", "due": "2027-02-01" });
    let id = e.message(&c, "task_upsert", task.clone()).await;
    assert!(id.starts_with("tsk_"), "{id}");
    assert_eq!(e.message(&c, "task_upsert", task).await, id);
    let listed: Value = serde_json::from_str(&e.message(&c, "task_list", json!({})).await).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    fa_contract::validate(fa_contract::Schema::Task, &listed[0]).unwrap();
    assert_eq!(listed[0]["state"], "open");
    assert_eq!(listed[0]["assignee"], "m_parent1");

    // Another subject's tasks are not in this subject's list.
    let other = ctx("m_parent2", "m_parent2");
    let listed: Value =
        serde_json::from_str(&e.message(&other, "task_list", json!({})).await).unwrap();
    assert_eq!(listed, json!([]));

    assert_eq!(
        e.message(&c, "task_complete", json!({ "id": id })).await,
        "done"
    );
    let done: Value = serde_json::from_str(
        &e.message(
            &c,
            "task_list",
            json!({ "where": [{ "field": "state", "op": "eq", "value": "done" }] }),
        )
        .await,
    )
    .unwrap();
    assert_eq!(done.as_array().unwrap().len(), 1);
    assert_eq!(
        e.message(&c, "task_remove", json!({ "id": id })).await,
        "removed"
    );
    assert_eq!(
        e.message(&c, "task_remove", json!({ "id": id })).await,
        "error=denied"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn data_class_and_assignment_rules() {
    let e = env().await;
    let c = ctx("m_parent1", "m_parent1");
    // data_class_max is personal.
    let sensitive = json!({ "source_ref": "s1", "title": "Blood test", "data_class": "sensitive" });
    assert_eq!(
        e.message(&c, "task_upsert", sensitive).await,
        "error=denied"
    );
    // Bad input is invalid.
    let bad = json!({ "source_ref": "s1", "title": "x", "data_class": "personal", "recurrence": "hourly" });
    assert_eq!(e.message(&c, "task_upsert", bad).await, "error=invalid");

    // Inside the household: direct. Outside: a request.
    for (assignee, state) in [("m_parent2", "open"), ("m_outsider", "requested")] {
        let t = json!({ "source_ref": assignee, "title": "Help", "data_class": "personal", "assignee": assignee });
        e.message(&c, "task_upsert", t).await;
        let found = e
            .store
            .tasks()
            .latest("fixture", &Subject::parse("m_parent1").unwrap(), assignee)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.state.as_str(), state, "{assignee}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn scenario_expectations_see_tasks() {
    let e = env().await;
    let scenario = json!({
        "name": "tasks through the runner",
        "ctx": { "viewer": "m_parent1", "subject": "m_parent1", "now": "2027-01-04T08:15:00-08:00", "timezone": "America/Los_Angeles" },
        "steps": [
            { "call": "action", "name": "task_upsert",
              "payload": { "source_ref": "a", "title": "Rotate tires", "data_class": "personal", "due": "2027-03-03" },
              "expect": { "tasks": [ { "source_ref": "a", "title": "Rotate tires", "state": "open", "assignee": "m_parent1", "due": "2027-03-03" } ] } },
            { "call": "action", "name": "task_upsert",
              "payload": { "source_ref": "b", "title": "Ask", "data_class": "personal", "assignee": "m_other" },
              "expect": { "tasks": [ { "source_ref": "b", "state": "requested" } ] } }
        ],
        "expect": { "tasks": [ { "source_ref": "a" }, { "source_ref": "b" } ] }
    });
    let outcome = run_scenario(&e.runtime, &e.plugin, &scenario)
        .await
        .unwrap();
    assert!(outcome.passed(), "{:?}", outcome.failures);

    // A task that is not there is reported.
    let wrong = json!({
        "name": "missing task",
        "steps": [ { "call": "summary" } ],
        "expect": { "tasks": [ { "source_ref": "nope" } ] }
    });
    let outcome = run_scenario(&e.runtime, &e.plugin, &wrong).await.unwrap();
    assert_eq!(outcome.failures.len(), 1, "{:?}", outcome.failures);
}
