//! Plugin scenario tests (`schemas/scenario.schema.json`, PLUGIN_SDK
//! section 8), run against an in-memory host.
//!
//! Each scenario gets a fresh in-memory store, seeded with its `records`,
//! then runs its steps in order and checks the expectations. Matching is by
//! subset: every key given must be present with an equal value; arrays must
//! have the same length and match element by element. In this host `decide`
//! and the other services that are not built yet answer `unavailable`, so
//! scenarios also prove the plugin's fallbacks. The `tasks` service works
//! (DECISIONS 86, 159): every member id the scenario mentions is created
//! first, as the scenario's `members` describe it (role, name, generation,
//! guardians) or else as an adult, so `assignee` and `approver` can name
//! them. The scenario's `households` are created with their members. The
//! plugin is on for every member and household, so its tasks count and can
//! be ticked. A call sees the subject's private records when the viewer is
//! the subject, a guardian of it, or an adult member of the subject
//! household, as on the server.

use std::sync::{Arc, Mutex};

use chrono::DateTime;
use fa_contract::{Schema, Version, validate};
use fa_core::{DataClass, Event, MemberId, Mode, PluginId, Role, Subject, Timestamp};
use fa_store::{MasterKey, PutOptions, RecordScope, Store, Visibility};
use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::{CallContext, CallError, LoadedPlugin, Observer, Runtime, Viewer};

/// A scenario file that could not be run at all.
#[derive(Debug, Error)]
pub enum ScenarioError {
    /// Not valid against the scenario schema, or inconsistent.
    #[error("invalid scenario: {0}")]
    Invalid(String),
    /// The in-memory host could not be set up.
    #[error("host: {0}")]
    Host(String),
}

/// What happened when a scenario ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioOutcome {
    /// The scenario's name.
    pub name: String,
    /// Every expectation that did not hold. Empty means it passed.
    pub failures: Vec<String>,
}

impl ScenarioOutcome {
    /// Whether every expectation held.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }
}

struct Recorder {
    events: Mutex<Vec<Event>>,
    tasks: fa_bus::Tasks,
}

impl Observer for Recorder {
    fn published(&self, event: &Event) {
        if let Ok(mut events) = self.events.lock() {
            events.push(event.clone());
        }
    }

    fn tasks(&self) -> Option<fa_bus::Tasks> {
        Some(self.tasks.clone())
    }
}

/// Whether `expected` is a subset of `actual` (see the module docs).
#[must_use]
pub fn subset(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => e
            .iter()
            .all(|(k, v)| a.get(k).is_some_and(|av| subset(v, av))),
        (Value::Array(e), Value::Array(a)) => {
            e.len() == a.len() && e.iter().zip(a).all(|(x, y)| subset(x, y))
        }
        (Value::Number(e), Value::Number(a)) => e.as_f64() == a.as_f64(),
        _ => expected == actual,
    }
}

/// Whether any object in the `tree` matches `fragment` by subset.
fn contains(tree: &Value, fragment: &Value) -> bool {
    if subset(fragment, tree) {
        return true;
    }
    match tree {
        Value::Object(map) => map.values().any(|v| contains(v, fragment)),
        Value::Array(items) => items.iter().any(|v| contains(v, fragment)),
        _ => false,
    }
}

fn short(v: &Value) -> String {
    let mut s = v.to_string();
    if s.len() > 300 {
        let cut = (0..=300)
            .rev()
            .find(|&i| s.is_char_boundary(i))
            .unwrap_or(0);
        s.truncate(cut);
        s.push('…');
    }
    s
}

const DEFAULT_CTX: &str = r#"{"viewer":"m_test","subject":"m_test","role":"adult","mode":"standard","now":"2027-01-01T09:00:00Z","timezone":"UTC"}"#;

fn merge(base: &mut Map<String, Value>, over: Option<&Value>) {
    if let Some(Value::Object(over)) = over {
        for (k, v) in over {
            base.insert(k.clone(), v.clone());
        }
    }
}

fn call_context(fields: &Map<String, Value>) -> Result<CallContext, String> {
    let get = |k: &str| fields.get(k).and_then(Value::as_str).unwrap_or_default();
    let subject = Subject::parse(get("subject")).map_err(|e| format!("ctx.subject: {e}"))?;
    let now: Timestamp =
        DateTime::parse_from_rfc3339(get("now")).map_err(|e| format!("ctx.now: {e}"))?;
    let (viewer, visibility) = if get("viewer") == "system" {
        (Viewer::System, Visibility::Owner)
    } else {
        let id = MemberId::parse(get("viewer")).map_err(|e| format!("ctx.viewer: {e}"))?;
        let role = match get("role") {
            "admin" => Role::Admin,
            "adult" => Role::Adult,
            "child" => Role::Child,
            other => return Err(format!("ctx.role {other:?} needs viewer system")),
        };
        let mode: Mode =
            serde_json::from_value(json!(get("mode"))).map_err(|_| "ctx.mode".to_owned())?;
        let visibility = if id.as_str() == subject.as_str() {
            Visibility::Owner
        } else {
            Visibility::OthersView
        };
        (Viewer::Member { id, role, mode }, visibility)
    };
    Ok(CallContext {
        viewer,
        subject,
        visibility,
        now,
        timezone: get("timezone").to_owned(),
    })
}

/// Runs one scenario against `plugin`, which must have been loaded by
/// `runtime` (or a fork of it). The runtime's own store is not touched.
pub async fn run_scenario(
    runtime: &Runtime,
    plugin: &LoadedPlugin,
    scenario: &Value,
) -> Result<ScenarioOutcome, ScenarioError> {
    validate(Schema::Scenario, scenario).map_err(|e| ScenarioError::Invalid(e.to_string()))?;
    let name = scenario["name"].as_str().unwrap_or_default().to_owned();

    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| ScenarioError::Host(e.to_string()))?;
    let store = Store::open_in_memory(&MasterKey::from_bytes(key))
        .await
        .map_err(|e| ScenarioError::Host(e.to_string()))?;
    let timezone = scenario["ctx"]["timezone"]
        .as_str()
        .and_then(|z| z.parse::<chrono_tz::Tz>().ok())
        .unwrap_or(chrono_tz::UTC);
    let recorder = Arc::new(Recorder {
        events: Mutex::default(),
        tasks: fa_bus::Tasks::new(store.clone(), timezone),
    });
    let runtime = runtime.fork(store.clone(), recorder.clone());
    let plugin_id = plugin.manifest().id.clone();

    let mut base: Map<String, Value> = serde_json::from_str(DEFAULT_CTX).unwrap_or_default();
    merge(&mut base, scenario.get("ctx"));
    let default_ctx = call_context(&base).map_err(ScenarioError::Invalid)?;

    let mut ids = std::collections::BTreeSet::new();
    member_ids(scenario, &mut ids);
    family(&store, scenario, &ids, &plugin_id, default_ctx.now).await?;

    for record in scenario["records"].as_array().into_iter().flatten() {
        seed(&store, &plugin_id, &default_ctx, record).await?;
    }

    let mut failures = Vec::new();
    for (i, step) in scenario["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let call = step["call"].as_str().unwrap_or_default();
        let label = format!(
            "step {} ({call}{})",
            i + 1,
            ["view", "name"]
                .iter()
                .find_map(|k| step[*k].as_str())
                .map(|s| format!(" {s}"))
                .unwrap_or_default()
        );
        let mut fields = base.clone();
        merge(&mut fields, step.get("ctx"));
        let mut ctx =
            call_context(&fields).map_err(|e| ScenarioError::Invalid(format!("{label}: {e}")))?;
        ctx.visibility = visibility(&store, &ctx).await?;

        let result = run_step(&runtime, plugin, &ctx, step).await?;
        let published: Vec<Event> = recorder
            .events
            .lock()
            .map(|mut e| std::mem::take(&mut *e))
            .unwrap_or_default();
        let expect = &step["expect"];
        check_call(&label, expect, &result, &mut failures);
        check_events(&label, expect, &published, &mut failures);
        check_state(
            &label,
            expect,
            &store,
            &plugin_id,
            &default_ctx,
            &mut failures,
        )
        .await?;
    }
    if let Some(expect) = scenario.get("expect") {
        check_state(
            "end",
            expect,
            &store,
            &plugin_id,
            &default_ctx,
            &mut failures,
        )
        .await?;
    }
    store.close().await;
    Ok(ScenarioOutcome { name, failures })
}

fn host_error(e: impl std::fmt::Display) -> ScenarioError {
    ScenarioError::Host(e.to_string())
}

/// Creates the members (as `members` describes them, else adults), the
/// guardian links, the households, and turns the plugin on for every member
/// and household.
async fn family(
    store: &Store,
    scenario: &Value,
    ids: &std::collections::BTreeSet<MemberId>,
    plugin: &PluginId,
    now: Timestamp,
) -> Result<(), ScenarioError> {
    let declared: Vec<&Value> = scenario["members"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let find = |id: &MemberId| {
        declared
            .iter()
            .find(|m| m["id"].as_str() == Some(id.as_str()))
            .copied()
    };
    for id in ids {
        let m = find(id);
        let role = match m.and_then(|m| m["role"].as_str()) {
            Some("admin") => Role::Admin,
            Some("child") => Role::Child,
            _ => Role::Adult,
        };
        let new = fa_store::NewMember {
            id: id.clone(),
            name: m
                .and_then(|m| m["name"].as_str())
                .unwrap_or("Scenario member")
                .to_owned(),
            role,
            mode: if role == Role::Child {
                Mode::Kid
            } else {
                Mode::Standard
            },
            birth_year: None,
            email: None,
        };
        store.members().insert(new, now).await.map_err(host_error)?;
        if let Some(g) = m
            .and_then(|m| m["generation"].as_str())
            .and_then(fa_store::Generation::parse)
        {
            store
                .members()
                .set_generation(id, Some(g), now)
                .await
                .map_err(host_error)?;
        }
    }
    for m in &declared {
        let child = MemberId::parse(m["id"].as_str().unwrap_or_default())
            .map_err(|e| ScenarioError::Invalid(e.to_string()))?;
        for g in m["guardians"].as_array().into_iter().flatten() {
            let guardian = MemberId::parse(g.as_str().unwrap_or_default())
                .map_err(|e| ScenarioError::Invalid(e.to_string()))?;
            store
                .relations()
                .link_guardian(&guardian, &child, now)
                .await
                .map_err(|e| ScenarioError::Invalid(format!("guardian: {e}")))?;
        }
    }
    let mut subjects: Vec<Subject> = ids.iter().cloned().map(Subject::Member).collect();
    for h in scenario["households"].as_array().into_iter().flatten() {
        let id = fa_core::HouseholdId::parse(h["id"].as_str().unwrap_or_default())
            .map_err(|e| ScenarioError::Invalid(e.to_string()))?;
        store
            .households()
            .insert(&id, h["name"].as_str().unwrap_or("Scenario household"), now)
            .await
            .map_err(host_error)?;
        for m in h["members"].as_array().into_iter().flatten() {
            let member = MemberId::parse(m.as_str().unwrap_or_default())
                .map_err(|e| ScenarioError::Invalid(e.to_string()))?;
            store
                .households()
                .add_member(&id, &member, now)
                .await
                .map_err(host_error)?;
        }
        subjects.push(Subject::Household(id));
    }
    // The plugin is on for everyone in the scenario, so its tasks count
    // (a task store read needs the plugin on for the task's owner).
    let by = MemberId::parse("m_test").map_err(host_error)?;
    store
        .enablement()
        .make_available(plugin, &by, now)
        .await
        .map_err(host_error)?;
    for subject in &subjects {
        store
            .enablement()
            .enable(plugin, subject, &by, now)
            .await
            .map_err(host_error)?;
    }
    Ok(())
}

/// Whether the call sees the subject's private records: the subject itself,
/// the system, a guardian of the subject, or an adult of the subject
/// household (DECISIONS 631).
async fn visibility(store: &Store, ctx: &CallContext) -> Result<Visibility, ScenarioError> {
    if ctx.visibility == Visibility::Owner {
        return Ok(Visibility::Owner);
    }
    let Viewer::Member { id, role, .. } = &ctx.viewer else {
        return Ok(ctx.visibility);
    };
    let owner = match &ctx.subject {
        Subject::Member(m) => store
            .relations()
            .is_guardian_of(id, m)
            .await
            .map_err(host_error)?,
        Subject::Household(h) => {
            role.is_adult()
                && store
                    .households()
                    .members(h)
                    .await
                    .map_err(host_error)?
                    .contains(id)
        }
    };
    Ok(if owner {
        Visibility::Owner
    } else {
        ctx.visibility
    })
}

/// Every member id that appears as a string anywhere in the scenario, and the
/// default test member.
fn member_ids(value: &Value, out: &mut std::collections::BTreeSet<MemberId>) {
    match value {
        Value::String(s) => {
            if let Ok(id) = MemberId::parse(s.as_str()) {
                out.insert(id);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| member_ids(v, out)),
        Value::Object(map) => map.values().for_each(|v| member_ids(v, out)),
        _ => {}
    }
    if let Ok(id) = MemberId::parse("m_test") {
        out.insert(id);
    }
}

async fn seed(
    store: &Store,
    plugin: &PluginId,
    ctx: &CallContext,
    record: &Value,
) -> Result<(), ScenarioError> {
    let subject = match record["subject"].as_str() {
        Some(s) => Subject::parse(s).map_err(|e| ScenarioError::Invalid(e.to_string()))?,
        None => ctx.subject.clone(),
    };
    let data_class: DataClass = serde_json::from_value(
        record
            .get("data_class")
            .cloned()
            .unwrap_or(json!("personal")),
    )
    .map_err(|e| ScenarioError::Invalid(e.to_string()))?;
    let opts = PutOptions {
        data_class,
        private: record["private"].as_bool().unwrap_or(false),
        schema: record["schema"]
            .as_u64()
            .and_then(|s| u32::try_from(s).ok())
            .unwrap_or(1),
    };
    store
        .records()
        .put(
            &RecordScope::owner(plugin.clone(), subject),
            record["collection"].as_str().unwrap_or_default(),
            record["id"].as_str().unwrap_or_default(),
            &record["body"],
            opts,
            ctx.now,
        )
        .await
        .map(|_| ())
        .map_err(|e| ScenarioError::Invalid(format!("seed record: {e}")))
}

async fn run_step(
    runtime: &Runtime,
    plugin: &LoadedPlugin,
    ctx: &CallContext,
    step: &Value,
) -> Result<Result<Value, CallError>, ScenarioError> {
    let empty = json!({});
    let s = |k: &str| step[k].as_str().unwrap_or_default();
    Ok(match s("call") {
        "render" => {
            runtime
                .render(plugin, ctx, s("view"), step.get("params").unwrap_or(&empty))
                .await
        }
        "action" => {
            runtime
                .action(
                    plugin,
                    ctx,
                    s("name"),
                    step.get("payload").unwrap_or(&empty),
                )
                .await
        }
        "handle_event" => {
            let event = build_event(&step["event"], ctx)?;
            runtime
                .handle_event(plugin, ctx, &event)
                .await
                .map(|()| Value::Null)
        }
        "intake" => runtime.intake(plugin, ctx, s("text")).await,
        "summary" => runtime.summary(plugin, ctx).await,
        "report" => runtime.report(plugin, ctx, s("period")).await,
        "migrate" => {
            let from =
                Version::parse(s("from")).map_err(|e| ScenarioError::Invalid(e.to_string()))?;
            runtime
                .migrate(plugin, ctx, &from)
                .await
                .map(|()| Value::Null)
        }
        other => return Err(ScenarioError::Invalid(format!("unknown call {other}"))),
    })
}

fn build_event(spec: &Value, ctx: &CallContext) -> Result<Event, ScenarioError> {
    let mut e = json!({
        "id": "evt_scenario",
        "owner": ctx.subject.as_str(),
        "source": "core",
        "data_class": "personal",
        "at": ctx.now.to_rfc3339(),
        "payload": {},
    });
    if let (Some(target), Some(spec)) = (e.as_object_mut(), spec.as_object()) {
        for (k, v) in spec {
            target.insert(k.clone(), v.clone());
        }
    }
    serde_json::from_value(e).map_err(|err| ScenarioError::Invalid(format!("event: {err}")))
}

fn check_call(
    label: &str,
    expect: &Value,
    result: &Result<Value, CallError>,
    failures: &mut Vec<String>,
) {
    let wanted_error = expect["error"].as_str();
    match (result, wanted_error) {
        (Ok(_), Some(kind)) => failures.push(format!(
            "{label}: expected a {kind} error, the call succeeded"
        )),
        (Err(CallError::Plugin { kind, .. }), Some(wanted)) if kind.as_str() == wanted => {}
        (Err(e), Some(wanted)) => {
            failures.push(format!("{label}: expected a {wanted} error, got: {e}"))
        }
        (Err(e), None) => failures.push(format!("{label}: call failed: {e}")),
        (Ok(value), None) => {
            if let Some(expected) = expect.get("result")
                && !subset(expected, value)
            {
                failures.push(format!(
                    "{label}: result does not match\n  expected {}\n  got      {}",
                    short(expected),
                    short(value)
                ));
            }
            for fragment in expect["contains"].as_array().into_iter().flatten() {
                if !contains(value, fragment) {
                    failures.push(format!(
                        "{label}: result has nothing matching {}",
                        short(fragment)
                    ));
                }
            }
            for fragment in expect["not_contains"].as_array().into_iter().flatten() {
                if contains(value, fragment) {
                    failures.push(format!(
                        "{label}: result unexpectedly has {}",
                        short(fragment)
                    ));
                }
            }
        }
    }
}

fn check_events(label: &str, expect: &Value, published: &[Event], failures: &mut Vec<String>) {
    let Some(wanted) = expect.get("events").and_then(Value::as_array) else {
        return;
    };
    let actual: Vec<Value> = published
        .iter()
        .map(|e| json!({ "topic": e.topic().as_str(), "data_class": e.data_class(), "payload": e.payload() }))
        .collect();
    if !subset(&Value::Array(wanted.clone()), &Value::Array(actual.clone())) {
        failures.push(format!(
            "{label}: published events do not match\n  expected {}\n  got      {}",
            short(&Value::Array(wanted.clone())),
            short(&Value::Array(actual))
        ));
    }
}

async fn check_state(
    label: &str,
    expect: &Value,
    store: &Store,
    plugin: &PluginId,
    ctx: &CallContext,
    failures: &mut Vec<String>,
) -> Result<(), ScenarioError> {
    let records = store.records();
    let scope_for = |r: &Value| -> Result<RecordScope, ScenarioError> {
        let subject = match r["subject"].as_str() {
            Some(s) => Subject::parse(s).map_err(|e| ScenarioError::Invalid(e.to_string()))?,
            None => ctx.subject.clone(),
        };
        Ok(RecordScope::owner(plugin.clone(), subject))
    };
    let host = |e: fa_store::StoreError| ScenarioError::Host(e.to_string());
    for r in expect["records"].as_array().into_iter().flatten() {
        let (collection, id) = (
            r["collection"].as_str().unwrap_or_default(),
            r["id"].as_str().unwrap_or_default(),
        );
        match records
            .get(&scope_for(r)?, collection, id)
            .await
            .map_err(host)?
        {
            None => failures.push(format!("{label}: record {collection}/{id} is missing")),
            Some(found) => {
                let found =
                    serde_json::to_value(&found).map_err(|e| ScenarioError::Host(e.to_string()))?;
                let mut wanted = r.clone();
                if let Some(w) = wanted.as_object_mut() {
                    w.remove("subject");
                }
                if !subset(&wanted, &found) {
                    failures.push(format!(
                        "{label}: record {collection}/{id} does not match\n  expected {}\n  got      {}",
                        short(&wanted),
                        short(&found)
                    ));
                }
            }
        }
    }
    for r in expect["absent_records"].as_array().into_iter().flatten() {
        let (collection, id) = (
            r["collection"].as_str().unwrap_or_default(),
            r["id"].as_str().unwrap_or_default(),
        );
        if records
            .get(&scope_for(r)?, collection, id)
            .await
            .map_err(host)?
            .is_some()
        {
            failures.push(format!(
                "{label}: record {collection}/{id} should not exist"
            ));
        }
    }
    if let Some(n) = expect.get("record_count").and_then(Value::as_i64) {
        let count = records.count(plugin).await.map_err(host)?;
        if count != n {
            failures.push(format!("{label}: expected {n} records, found {count}"));
        }
    }
    for wanted in expect["tasks"].as_array().into_iter().flatten() {
        let source_ref = wanted["source_ref"].as_str().unwrap_or_default();
        let owner = match wanted["subject"].as_str() {
            Some(s) => Subject::parse(s).map_err(|e| ScenarioError::Invalid(e.to_string()))?,
            None => ctx.subject.clone(),
        };
        let mut wanted = wanted.clone();
        if let Some(w) = wanted.as_object_mut() {
            w.remove("subject");
        }
        let all = store
            .tasks()
            .query_source(
                plugin.as_str(),
                &owner,
                &fa_store::Filter::from_json(&json!({ "limit": 1000 })).map_err(host)?,
            )
            .await
            .map_err(host)?;
        let any_state = wanted.get("state").is_some();
        let found = all.iter().filter(|t| t.source_ref == source_ref).find(|t| {
            let open = !matches!(
                t.state,
                fa_store::TaskState::Done | fa_store::TaskState::Declined
            );
            (any_state || open) && subset(&wanted, &t.schema_json())
        });
        if found.is_none() {
            let have: Vec<Value> = all
                .iter()
                .filter(|t| t.source_ref == source_ref)
                .map(fa_store::Task::schema_json)
                .collect();
            failures.push(format!(
                "{label}: no open task {source_ref} matches {}\n  tasks with that ref: {}",
                short(&wanted),
                short(&Value::Array(have))
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subset_rules() {
        assert!(subset(&json!({ "a": 1 }), &json!({ "a": 1.0, "b": 2 })));
        assert!(!subset(&json!({ "a": 1, "c": 3 }), &json!({ "a": 1 })));
        assert!(subset(&json!([{ "a": 1 }]), &json!([{ "a": 1, "b": 2 }])));
        assert!(!subset(
            &json!([{ "a": 1 }]),
            &json!([{ "a": 1 }, { "a": 2 }])
        ));
        assert!(subset(&json!("x"), &json!("x")));
        assert!(contains(
            &json!({ "type": "page", "children": [{ "type": "card", "children": [{ "type": "stat", "value": 2 }] }] }),
            &json!({ "type": "stat", "value": 2 })
        ));
        assert!(!contains(
            &json!({ "type": "page", "children": [] }),
            &json!({ "type": "stat" })
        ));
    }
}
