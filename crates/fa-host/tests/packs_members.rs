//! `packs.get` and `members.list` through a real component: the fixture
//! reads its own data packs and the members its subject concerns.

use std::sync::Arc;

use chrono::DateTime;
use fa_core::{HouseholdId, MemberId, Mode, Role, Subject};
use fa_host::{CallContext, Limits, LoadedPlugin, NoObserver, Runtime, Viewer};
use fa_store::{Generation, MasterKey, NewMember, Store, Visibility};
use serde_json::{Value, json};

mod common;
use common::{fixture_dir, fixture_wasm};

struct Rig {
    runtime: Runtime,
    plugin: LoadedPlugin,
    store: Store,
    _dir: tempfile::TempDir,
}

fn pack(reviewed_by: Value, reviewed_on: Value) -> Value {
    json!({
        "format": "family-assistant/data-pack",
        "pack": "p",
        "applies_to": "2027",
        "source": [{ "title": "Publication", "url": "https://example.org/p" }],
        "prepared_on": "2026-12-01",
        "reviewed_by": reviewed_by,
        "reviewed_on": reviewed_on,
        "data": { "n": 1 }
    })
}

/// The fixture with `members` granted (or not) and four packs in `assets/`.
async fn rig(grant_members: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture_wasm(), dir.path().join("plugin.wasm")).unwrap();
    let mut manifest = std::fs::read_to_string(fixture_dir().join("manifest.toml")).unwrap();
    if grant_members {
        manifest = manifest.replace(
            "services       = [\"store\", \"bus\", \"tasks\", \"log\"]",
            "services       = [\"store\", \"bus\", \"tasks\", \"log\", \"members\"]",
        );
        assert!(manifest.contains("\"members\""));
    }
    std::fs::write(dir.path().join("manifest.toml"), manifest).unwrap();
    let assets = dir.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    let write = |name: &str, v: &Value| {
        std::fs::write(assets.join(format!("{name}.json")), v.to_string()).unwrap();
    };
    write("checked", &pack(json!("m_a"), json!("2026-12-05")));
    write("unchecked", &pack(Value::Null, Value::Null));
    write(
        "placeholder",
        &pack(json!("m_unreviewed"), json!("0001-01-01")),
    );
    write("half", &pack(json!("m_a"), Value::Null));
    write("table", &json!({ "nodes": [] }));

    let store = Store::open_in_memory(&MasterKey::from_bytes([6; 32]))
        .await
        .unwrap();
    let now = DateTime::parse_from_rfc3339("2027-01-02T09:30:00-08:00").unwrap();
    for (id, role) in [
        ("m_a", Role::Adult),
        ("m_b", Role::Adult),
        ("m_k", Role::Child),
        ("m_x", Role::Adult),
    ] {
        store
            .members()
            .insert(
                NewMember {
                    id: MemberId::parse(id).unwrap(),
                    name: id[2..].to_uppercase(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: (role != Role::Child).then(|| format!("{id}@example.org")),
                },
                now,
            )
            .await
            .unwrap();
    }
    let (a, b, k) = (
        MemberId::parse("m_a").unwrap(),
        MemberId::parse("m_b").unwrap(),
        MemberId::parse("m_k").unwrap(),
    );
    store
        .members()
        .set_generation(&a, Some(Generation::Parent), now)
        .await
        .unwrap();
    store.relations().link_guardian(&a, &k, now).await.unwrap();
    let h = HouseholdId::parse("h_home").unwrap();
    store.households().insert(&h, "Home", now).await.unwrap();
    for m in [&a, &k] {
        store.households().add_member(&h, m, now).await.unwrap();
    }
    // m_b is a guardian of m_k but lives elsewhere; m_x is unrelated.
    store.relations().link_guardian(&b, &k, now).await.unwrap();

    let runtime = Runtime::new(store.clone(), Arc::new(NoObserver), Limits::default()).unwrap();
    let plugin = runtime.load_dir(dir.path()).await.unwrap();
    Rig {
        runtime,
        plugin,
        store,
        _dir: dir,
    }
}

fn ctx(subject: &str) -> CallContext {
    CallContext {
        subject: Subject::parse(subject).unwrap(),
        visibility: Visibility::Owner,
        viewer: Viewer::Member {
            id: MemberId::parse("m_a").unwrap(),
            role: Role::Adult,
            mode: Mode::Standard,
        },
        now: DateTime::parse_from_rfc3339("2027-01-02T09:30:00-08:00").unwrap(),
        timezone: "UTC".to_owned(),
    }
}

impl Rig {
    async fn call(&self, subject: &str, action: &str, payload: Value) -> String {
        let out = self
            .runtime
            .action(&self.plugin, &ctx(subject), action, &payload)
            .await;
        out.unwrap()["message"].as_str().unwrap().to_owned()
    }

    async fn pack(&self, name: &str) -> String {
        self.call("m_a", "pack", json!({ "id": name })).await
    }

    async fn member_ids(&self, subject: &str) -> Vec<String> {
        let text = self.call(subject, "members", json!({})).await;
        let list: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
        list.as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn packs_are_checked_and_marked_reviewed_or_not() {
    let r = rig(false).await;
    assert_eq!(r.pack("checked").await, "reviewed");
    assert_eq!(r.pack("unchecked").await, "unreviewed");
    // Packs shipped with the old placeholder count as unreviewed too.
    assert_eq!(r.pack("placeholder").await, "unreviewed");
    // A reviewer without a date fails the schema.
    assert_eq!(r.pack("half").await, "error=invalid");
    // A decision table is not a pack; a missing name or a path is refused.
    assert_eq!(r.pack("table").await, "error=invalid");
    assert_eq!(r.pack("missing").await, "error=invalid");
    assert_eq!(r.pack("../manifest").await, "error=invalid");
}

#[tokio::test(flavor = "multi_thread")]
async fn members_needs_the_grant() {
    let r = rig(false).await;
    assert_eq!(r.call("m_a", "members", json!({})).await, "error=denied");
}

#[tokio::test(flavor = "multi_thread")]
async fn members_lists_who_the_subject_concerns_without_emails() {
    let r = rig(true).await;
    // A household: its members.
    assert_eq!(r.member_ids("h_home").await, ["m_a", "m_k"]);
    // A child: themself, both guardians, and their household.
    assert_eq!(r.member_ids("m_k").await, ["m_a", "m_b", "m_k"]);
    // An adult: themself and their household; never the unrelated m_x.
    assert_eq!(r.member_ids("m_a").await, ["m_a", "m_k"]);
    let text = r.call("m_k", "members", json!({})).await;
    let list: Value = serde_json::from_str(&text).unwrap();
    let kid = list
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "m_k")
        .unwrap();
    assert_eq!(kid["role"], "child");
    assert_eq!(kid["guardians"], json!(["m_a", "m_b"]));
    let a = list
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "m_a")
        .unwrap();
    assert_eq!(a["generation"], "parent");
    assert!(!text.contains("example.org"), "{text}");
    drop(r.store);
}
