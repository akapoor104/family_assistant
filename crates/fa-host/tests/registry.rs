//! Hot-swap: install, approve, migrate, switch and roll back real
//! components, including under concurrent calls.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::DateTime;
use fa_core::{MemberId, Mode, PluginId, Role, Subject, Timestamp};
use fa_host::{
    CallContext, InstallOutcome, Limits, NoObserver, Registry, RegistryError, Runtime, Viewer,
};
use fa_store::{MasterKey, RecordScope, Store, Visibility};
use serde_json::{Value, json};

mod common;
use common::{fixture_dir, fixture_wasm, template_dir, template_wasm, write_version};

fn t(s: &str) -> Timestamp {
    DateTime::parse_from_rfc3339(s).unwrap()
}

fn member(id: &str, now: &str) -> CallContext {
    CallContext {
        viewer: Viewer::Member {
            id: MemberId::parse(id).unwrap(),
            role: Role::Adult,
            mode: Mode::Standard,
        },
        subject: Subject::parse(id).unwrap(),
        visibility: Visibility::Owner,
        now: t(now),
        timezone: "UTC".into(),
    }
}

struct Env {
    store: Store,
    root: tempfile::TempDir,
    registry: Registry,
}

async fn env() -> Env {
    let store = Store::open_in_memory(&MasterKey::from_bytes([9; 32]))
        .await
        .unwrap();
    let runtime = Runtime::new(store.clone(), Arc::new(NoObserver), Limits::default()).unwrap();
    let root = tempfile::tempdir().unwrap();
    let registry = Registry::open(runtime, root.path(), "UTC").await.unwrap();
    Env {
        store,
        root,
        registry,
    }
}

fn admin() -> MemberId {
    MemberId::parse("m_admin").unwrap()
}

fn template_version(env: &Env, version: &str, services: Option<&str>) -> std::path::PathBuf {
    write_version(
        env.root.path(),
        &template_dir().join("manifest.toml"),
        template_wasm(),
        version,
        services,
    )
}

async fn live_version(registry: &Registry, id: &PluginId) -> Option<String> {
    registry
        .active(id)
        .await
        .map(|a| a.manifest().version.to_string())
}

async fn note(registry: &Registry, id: &PluginId, text: &str, now: &str) {
    let active = registry.active(id).await.unwrap();
    registry
        .runtime()
        .action(
            &active,
            &member("m_a", now),
            "add_note",
            &json!({ "text": text }),
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn install_approve_upgrade_and_roll_back() {
    let env = env().await;
    let reg = &env.registry;
    let id = PluginId::parse("template").unwrap();

    // First install: every permission is new, so it waits for an admin.
    template_version(&env, "0.1.0", None);
    let scanned = reg.scan(t("2027-01-01T00:00:00Z")).await;
    assert_eq!(scanned.len(), 1);
    assert_eq!(
        scanned[0].1.as_ref().unwrap(),
        &InstallOutcome::PendingApproval {
            plugin: "template".into(),
            version: "0.1.0".into(),
            new_permissions: vec![
                "data_class:personal".into(),
                "service:files".into(),
                "service:store".into(),
            ],
        }
    );
    assert!(reg.active(&id).await.is_none());
    assert!(
        reg.scan(t("2027-01-01T00:00:01Z")).await.is_empty(),
        "known folders are not rescanned"
    );
    assert_eq!(
        reg.approve(&id, "0.1.0", &admin(), t("2027-01-01T00:01:00Z"))
            .await
            .unwrap(),
        InstallOutcome::Activated {
            plugin: "template".into(),
            version: "0.1.0".into()
        }
    );
    assert_eq!(live_version(reg, &id).await.as_deref(), Some("0.1.0"));
    assert!(matches!(
        reg.approve(&id, "0.1.0", &admin(), t("2027-01-01T00:01:00Z"))
            .await,
        Err(RegistryError::Conflict(_))
    ));
    note(reg, &id, "Before the upgrade", "2027-01-01T01:00:00Z").await;

    // Same permissions: switches in without approval.
    template_version(&env, "0.2.0", None);
    let scanned = reg.scan(t("2027-01-02T00:00:00Z")).await;
    assert_eq!(
        scanned[0].1.as_ref().unwrap(),
        &InstallOutcome::Activated {
            plugin: "template".into(),
            version: "0.2.0".into()
        }
    );
    assert_eq!(live_version(reg, &id).await.as_deref(), Some("0.2.0"));
    note(reg, &id, "After the upgrade", "2027-01-02T01:00:00Z").await;

    // A new permission waits; the live version is untouched.
    template_version(&env, "0.3.0", Some(r#"["store", "log", "tasks"]"#));
    let scanned = reg.scan(t("2027-01-02T02:00:00Z")).await;
    assert!(matches!(
        scanned[0].1.as_ref().unwrap(),
        InstallOutcome::PendingApproval { new_permissions, .. } if new_permissions == &vec!["service:tasks".to_owned()]
    ));
    assert_eq!(live_version(reg, &id).await.as_deref(), Some("0.2.0"));

    // Older than live, or a folder that does not match its manifest: refused.
    template_version(&env, "0.0.9", None);
    let scanned = reg.scan(t("2027-01-02T03:00:00Z")).await;
    assert!(matches!(
        scanned[0].1.as_ref().unwrap(),
        InstallOutcome::Failed { .. }
    ));
    let wrong = env.root.path().join("template/5.0.0");
    std::fs::create_dir_all(&wrong).unwrap();
    std::fs::copy(
        template_dir().join("manifest.toml"),
        wrong.join("manifest.toml"),
    )
    .unwrap();
    std::fs::copy(template_wasm(), wrong.join("plugin.wasm")).unwrap();
    assert!(matches!(
        reg.install(&wrong, t("2027-01-02T03:00:00Z")).await,
        Err(RegistryError::Conflict(_))
    ));
    std::fs::remove_dir_all(&wrong).unwrap();

    let status = reg.status().await.unwrap();
    assert_eq!(status.len(), 1);
    assert_eq!(
        (status[0].active.as_deref(), status[0].previous.as_deref()),
        (Some("0.2.0"), Some("0.1.0"))
    );
    let states: Vec<_> = status[0]
        .versions
        .iter()
        .map(|v| (v.version.as_str(), v.state))
        .collect();
    assert_eq!(
        states,
        vec![
            ("0.1.0", "previous"),
            ("0.2.0", "active"),
            ("0.3.0", "pending"),
            ("0.0.9", "failed")
        ]
    );

    // Rollback: preview counts what is lost (the new note and the counter).
    let preview = reg.rollback_preview(&id).await.unwrap();
    assert_eq!(
        (
            preview.from.as_str(),
            preview.to.as_str(),
            preview.records_lost
        ),
        ("0.2.0", "0.1.0", 2)
    );
    reg.rollback(&id, t("2027-01-03T00:00:00Z")).await.unwrap();
    assert_eq!(live_version(reg, &id).await.as_deref(), Some("0.1.0"));
    let scope = RecordScope::owner(id.clone(), Subject::parse("m_a").unwrap());
    let records = env.store.records();
    assert!(records.get(&scope, "notes", "n1").await.unwrap().is_some());
    assert!(records.get(&scope, "notes", "n2").await.unwrap().is_none());
    assert!(matches!(
        reg.rollback(&id, t("2027-01-03T00:00:00Z")).await,
        Err(RegistryError::NotFound)
    ));
    assert!(
        reg.scan(t("2027-01-03T00:00:01Z")).await.is_empty(),
        "a rolled-back version is not reinstalled"
    );

    // A restart loads the live version from the database.
    let reopened = Registry::open(reg.runtime().clone(), env.root.path(), "UTC")
        .await
        .unwrap();
    assert_eq!(live_version(&reopened, &id).await.as_deref(), Some("0.1.0"));

    // Code changed on disk after install: not loaded on restart.
    std::fs::copy(
        fixture_wasm(),
        env.root.path().join("template/0.1.0/plugin.wasm"),
    )
    .unwrap();
    let reopened = Registry::open(reg.runtime().clone(), env.root.path(), "UTC")
        .await
        .unwrap();
    assert!(reopened.active(&id).await.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn migration_runs_and_a_failed_one_changes_nothing() {
    let env = env().await;
    let reg = &env.registry;
    let id = PluginId::parse("fixture").unwrap();
    let scope = RecordScope::owner(id.clone(), Subject::parse("m_a").unwrap());
    let records = env.store.records();
    let manifest = fixture_dir().join("manifest.toml");
    let install = |version: &'static str| {
        write_version(env.root.path(), &manifest, fixture_wasm(), version, None);
    };

    install("1.0.0");
    reg.scan(t("2027-01-01T00:00:00Z")).await;
    reg.approve(&id, "1.0.0", &admin(), t("2027-01-01T00:00:00Z"))
        .await
        .unwrap();
    let active = reg.active(&id).await.unwrap();
    reg.runtime()
        .action(
            &active,
            &member("m_a", "2027-01-01T01:00:00Z"),
            "add",
            &json!({ "text": "original" }),
        )
        .await
        .unwrap();
    drop(active);

    // 9.9.9 migrates from 1.0.0: the fixture rewrites notes/n1.
    install("9.9.9");
    let out = reg.scan(t("2027-01-02T00:00:00Z")).await;
    assert!(
        matches!(out[0].1.as_ref().unwrap(), InstallOutcome::Activated { .. }),
        "{out:?}"
    );
    let n1 = records.get(&scope, "notes", "n1").await.unwrap().unwrap();
    assert_eq!((n1.body, n1.schema), (json!({ "migrated": true }), 2));

    // 10.0.0 must migrate from 9.9.9, which the fixture refuses.
    install("10.0.0");
    let out = reg.scan(t("2027-01-03T00:00:00Z")).await;
    match out[0].1.as_ref().unwrap() {
        InstallOutcome::Failed { error, .. } => {
            assert!(error.contains("migrate failed"), "{error}")
        }
        other => panic!("expected a failure, got {other:?}"),
    }
    assert_eq!(live_version(reg, &id).await.as_deref(), Some("9.9.9"));
    assert_eq!(
        records
            .get(&scope, "notes", "n1")
            .await
            .unwrap()
            .unwrap()
            .body,
        json!({ "migrated": true })
    );

    // The rollback point from the 1.0.0 -> 9.9.9 upgrade survived.
    reg.rollback(&id, t("2027-01-04T00:00:00Z")).await.unwrap();
    assert_eq!(live_version(reg, &id).await.as_deref(), Some("1.0.0"));
    let n1 = records.get(&scope, "notes", "n1").await.unwrap().unwrap();
    assert_eq!((n1.body, n1.schema), (json!({ "text": "original" }), 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn swaps_under_concurrent_calls() {
    let env = env().await;
    let reg = env.registry.clone();
    let id = PluginId::parse("template").unwrap();
    template_version(&env, "0.1.0", None);
    reg.scan(t("2027-01-01T00:00:00Z")).await;
    reg.approve(&id, "0.1.0", &admin(), t("2027-01-01T00:00:00Z"))
        .await
        .unwrap();
    note(&reg, &id, "Shared", "2027-01-01T01:00:00Z").await;

    let stop = Arc::new(AtomicBool::new(false));
    let mut workers = Vec::new();
    for _ in 0..12 {
        let (reg, id, stop) = (reg.clone(), id.clone(), Arc::clone(&stop));
        workers.push(tokio::spawn(async move {
            let mut seen = BTreeSet::new();
            let mut calls = 0;
            while !stop.load(Ordering::Relaxed) {
                let active = reg.active(&id).await.expect("always a live version");
                let version = active.manifest().version.to_string();
                let screen: Value = reg
                    .runtime()
                    .render(
                        &active,
                        &member("m_a", "2027-01-02T00:00:00Z"),
                        "home",
                        &json!({}),
                    )
                    .await
                    .expect("every call succeeds");
                assert_eq!(screen["type"], "page");
                seen.insert(version);
                calls += 1;
            }
            (seen, calls)
        }));
    }

    tokio::time::sleep(Duration::from_millis(150)).await;
    template_version(&env, "0.2.0", None);
    let out = reg.scan(t("2027-01-02T00:00:00Z")).await;
    assert!(matches!(
        out[0].1.as_ref().unwrap(),
        InstallOutcome::Activated { .. }
    ));
    tokio::time::sleep(Duration::from_millis(150)).await;
    reg.rollback(&id, t("2027-01-02T00:01:00Z")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    stop.store(true, Ordering::Relaxed);

    let mut seen = BTreeSet::new();
    let mut calls = 0;
    for w in workers {
        let (s, c) = w.await.expect("no worker failed");
        seen.extend(s);
        calls += c;
    }
    assert_eq!(
        seen,
        BTreeSet::from(["0.1.0".to_owned(), "0.2.0".to_owned()])
    );
    assert!(calls > 50, "only {calls} calls ran");
    assert_eq!(live_version(&reg, &id).await.as_deref(), Some("0.1.0"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_watcher_picks_up_new_folders() {
    let env = env().await;
    let id = PluginId::parse("template").unwrap();
    let watcher = env.registry.watch(
        Duration::from_millis(50),
        Arc::new(|| t("2027-01-01T00:00:00Z")),
    );
    template_version(&env, "0.1.0", None);
    // The first scan compiles the component; on a busy CI runner in a debug
    // build that can take many seconds, so allow up to a minute.
    let mut pending = false;
    for _ in 0..600 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let status = env.registry.status().await.unwrap();
        if status
            .first()
            .is_some_and(|s| s.versions[0].state == "pending")
        {
            pending = true;
            break;
        }
    }
    watcher.abort();
    assert!(pending, "the watcher did not register the folder");
    assert!(env.registry.active(&id).await.is_none());
}
