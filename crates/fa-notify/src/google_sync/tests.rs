//! Google sync scenarios against a fake Google API (a trait-level fake for
//! the sync logic, a local HTTP fake for the REST client). Never the live API.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration};
use chrono_tz::Tz;
use fa_core::{DataClass, MemberId, Mode, PluginId, Role, Subject, TaskId, Timestamp};
use fa_google::AccessError;
use fa_store::{GoogleScope, GrantStatus, MasterKey, NewMember, Store, Task, TaskState};

use super::*;
use crate::{Clock, Config, Notifier};

const REAL_TITLE: &str = "Statin refill: Dr Okafor, 40mg";
const APP: &str = "https://family.example.org";

fn at(s: &str) -> Timestamp {
    DateTime::parse_from_rfc3339(s).unwrap()
}

/// What the fake Google holds, and every request it saw (as text).
#[derive(Default)]
struct FakeState {
    events: BTreeMap<String, CalendarEvent>,
    items: BTreeMap<String, TaskItem>,
    /// Every call, as `verb id? json`, to search for leaked text.
    log: Vec<String>,
    /// Errors to answer with, one per call, oldest first.
    errors: Vec<ApiError>,
    next_id: u32,
    calls: u32,
}

#[derive(Clone, Default)]
struct FakeApi(Arc<Mutex<FakeState>>);

impl FakeApi {
    fn state(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.0.lock().unwrap()
    }

    fn take_error(s: &mut FakeState) -> Result<(), ApiError> {
        s.calls += 1;
        if s.errors.is_empty() {
            Ok(())
        } else {
            Err(s.errors.remove(0))
        }
    }
}

impl GoogleApi for FakeApi {
    fn upsert_event<'a>(
        &'a self,
        _token: &'a str,
        id: Option<&'a str>,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<String, ApiError>> {
        Box::pin(async move {
            let mut s = self.state();
            s.log.push(format!("event {id:?} {}", event_json(event)));
            Self::take_error(&mut s)?;
            let id = match id {
                Some(id) if s.events.contains_key(id) => id.to_owned(),
                Some(_) => return Err(ApiError::NotFound),
                None => {
                    s.next_id += 1;
                    format!("ev{}", s.next_id)
                }
            };
            s.events.insert(id.clone(), event.clone());
            Ok(id)
        })
    }

    fn delete_event<'a>(
        &'a self,
        _token: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            let mut s = self.state();
            s.log.push(format!("delete event {id}"));
            Self::take_error(&mut s)?;
            s.events.remove(id).map(|_| ()).ok_or(ApiError::NotFound)
        })
    }

    fn upsert_task<'a>(
        &'a self,
        _token: &'a str,
        id: Option<&'a str>,
        item: &'a TaskItem,
    ) -> BoxFuture<'a, Result<String, ApiError>> {
        Box::pin(async move {
            let mut s = self.state();
            s.log.push(format!("task {id:?} {}", task_json(item)));
            Self::take_error(&mut s)?;
            let id = match id {
                Some(id) if s.items.contains_key(id) => id.to_owned(),
                Some(_) => return Err(ApiError::NotFound),
                None => {
                    s.next_id += 1;
                    format!("gt{}", s.next_id)
                }
            };
            s.items.insert(id.clone(), item.clone());
            Ok(id)
        })
    }

    fn delete_task<'a>(
        &'a self,
        _token: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            let mut s = self.state();
            s.log.push(format!("delete task {id}"));
            Self::take_error(&mut s)?;
            s.items.remove(id).map(|_| ()).ok_or(ApiError::NotFound)
        })
    }
}

/// Tokens that work, or behave as if Google revoked the grant.
struct FakeTokens {
    store: Store,
    revoked: Mutex<bool>,
    forgotten: Mutex<u32>,
}

impl TokenSource for FakeTokens {
    fn access_token<'a>(
        &'a self,
        member: &'a MemberId,
        _scope: GoogleScope,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<String, AccessError>> {
        Box::pin(async move {
            if *self.revoked.lock().unwrap() {
                self.store.google().mark_broken(member, now).await?;
                return Err(AccessError::Revoked);
            }
            Ok("access-token".into())
        })
    }

    fn forget(&self, _member: &MemberId) {
        *self.forgotten.lock().unwrap() += 1;
    }

    fn disconnect<'a>(
        &'a self,
        member: &'a MemberId,
        scopes: &'a BTreeSet<GoogleScope>,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<(), AccessError>> {
        Box::pin(async move {
            self.store
                .google()
                .remove_scopes(member, scopes, now)
                .await?;
            Ok(())
        })
    }
}

struct World {
    store: Store,
    notifier: Notifier,
    sync: GoogleSync,
    api: FakeApi,
    tokens: Arc<FakeTokens>,
    clock: Arc<Mutex<Timestamp>>,
    member: MemberId,
    other: MemberId,
    next: u32,
}

fn member_row(id: &MemberId, name: &str) -> NewMember {
    NewMember {
        id: id.clone(),
        name: name.into(),
        role: Role::Adult,
        mode: Mode::Standard,
        birth_year: None,
        email: Some(format!("{name}@example.org").to_lowercase()),
    }
}

async fn world(scopes: &[GoogleScope]) -> World {
    let store = Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
        .await
        .unwrap();
    let now = at("2026-12-07T12:00:00Z");
    let member = MemberId::parse("m_parent1").unwrap();
    let other = MemberId::parse("m_parent2").unwrap();
    for (id, name) in [(&member, "Parent"), (&other, "Other")] {
        store
            .members()
            .insert(member_row(id, name), now)
            .await
            .unwrap();
    }
    let clock = Arc::new(Mutex::new(now));
    let c = Arc::clone(&clock);
    let clock_fn: Clock = Arc::new(move || *c.lock().unwrap());
    let notifier = Notifier::new(store.clone(), Config::new(Tz::UTC, APP), clock_fn.clone());
    let api = FakeApi::default();
    let tokens = Arc::new(FakeTokens {
        store: store.clone(),
        revoked: Mutex::new(false),
        forgotten: Mutex::new(0),
    });
    let sync = GoogleSync::new(
        store.clone(),
        notifier.clone(),
        tokens.clone(),
        Arc::new(api.clone()),
        SyncConfig::new(Tz::America__New_York, APP),
        clock_fn,
    );
    store
        .google()
        .connect(&member, &scopes.iter().copied().collect(), Some("rt"), now)
        .await
        .unwrap();
    World {
        store,
        notifier,
        sync,
        api,
        tokens,
        clock,
        member,
        other,
        next: 0,
    }
}

impl World {
    fn advance(&self, d: Duration) {
        *self.clock.lock().unwrap() += d;
    }

    fn task(&mut self, assignee: &MemberId, title: &str, class: DataClass, due: &str) -> Task {
        self.next += 1;
        let now = at("2026-12-07T12:00:00Z");
        Task {
            id: TaskId::parse(format!("tsk_t{}", self.next)).unwrap(),
            owner: Subject::from(assignee.clone()),
            source: "core".into(),
            source_ref: format!("ref{}", self.next),
            occurrence: 1,
            assignee: assignee.clone(),
            requester: None,
            approver: None,
            title: title.into(),
            public_title: None,
            data_class: class,
            severity: "info".into(),
            due: Some(due.into()),
            anchor_due: Some(due.into()),
            recurrence: None,
            link: None,
            state: TaskState::Open,
            external_calendar_id: None,
            reminded_at: None,
            completed_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    async fn add(&mut self, title: &str, class: DataClass, due: &str) -> Task {
        let t = self.task(&self.member.clone(), title, class, due);
        self.store.tasks().insert(&t).await.unwrap();
        t
    }

    async fn pass(&self) -> PassOutcome {
        self.sync.sync_member(&self.member).await.unwrap()
    }

    fn calls(&self) -> u32 {
        self.api.state().calls
    }

    fn log(&self) -> String {
        self.api.state().log.join("\n")
    }
}

#[tokio::test]
async fn create_update_complete_and_delete_are_mirrored_incrementally() {
    let mut w = world(&[GoogleScope::Calendar, GoogleScope::Tasks]).await;
    let mut t = w.add("Buy milk", DataClass::Personal, "2026-12-10").await;

    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 2 });
    {
        let s = w.api.state();
        let ev = s.events.values().next().unwrap();
        assert_eq!(ev.summary, "Buy milk");
        assert_eq!(
            ev.start,
            EventTime::Date(NaiveDate::from_ymd_opt(2026, 12, 10).unwrap())
        );
        assert_eq!(
            ev.end,
            EventTime::Date(NaiveDate::from_ymd_opt(2026, 12, 11).unwrap())
        );
        assert!(ev.description.ends_with("/tasks"), "{}", ev.description);
        let item = s.items.values().next().unwrap();
        assert_eq!(item.title, "Buy milk");
        assert!(!item.completed);
    }
    // Incremental: nothing changed, nothing sent.
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 0 });
    assert_eq!(w.calls(), 2);

    // A change is an update to the same Google item, not a new one.
    t.title = "Buy oat milk".into();
    t.due = Some("2026-12-10T17:30:00-05:00".into());
    t.updated_at = at("2026-12-07T13:00:00Z");
    assert!(w.store.tasks().save(&t, TaskState::Open).await.unwrap());
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 2 });
    {
        let s = w.api.state();
        assert_eq!(s.events.len(), 1);
        assert_eq!(s.items.len(), 1);
        let ev = s.events.values().next().unwrap();
        assert_eq!(ev.summary, "Buy oat milk");
        match (&ev.start, &ev.end) {
            (EventTime::At(a), EventTime::At(b)) => assert_eq!(*b - *a, Duration::minutes(30)),
            other => panic!("{other:?}"),
        }
        // Google Tasks keeps only a date: the family's (New York) date.
        assert_eq!(
            s.items.values().next().unwrap().due,
            NaiveDate::from_ymd_opt(2026, 12, 10).unwrap()
        );
    }

    // Done: the event goes, the Google Tasks item is ticked.
    t.state = TaskState::Done;
    t.completed_at = Some(at("2026-12-08T09:00:00Z"));
    assert!(w.store.tasks().save(&t, TaskState::Open).await.unwrap());
    w.advance(Duration::hours(21));
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 2 });
    {
        let s = w.api.state();
        assert!(s.events.is_empty());
        assert!(s.items.values().next().unwrap().completed);
    }

    // Deleted in the app: gone from Google Tasks as well.
    assert!(w.store.tasks().delete_series(&t.id).await.unwrap());
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 1 });
    assert!(w.api.state().items.is_empty());
    assert!(
        w.store
            .google()
            .items(&w.member, GoogleScope::Tasks)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn only_the_chosen_services_and_the_members_own_tasks_are_synced() {
    let mut w = world(&[GoogleScope::Calendar]).await;
    w.add("Mine", DataClass::Personal, "2026-12-10").await;
    let other = w.other.clone();
    let theirs = w.task(&other, "Theirs", DataClass::Personal, "2026-12-10");
    w.store.tasks().insert(&theirs).await.unwrap();
    let mut no_due = w.task(
        &w.member.clone(),
        "Someday",
        DataClass::Personal,
        "2026-12-10",
    );
    no_due.due = None;
    w.store.tasks().insert(&no_due).await.unwrap();

    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 1 });
    let s = w.api.state();
    assert_eq!(s.events.len(), 1);
    assert!(s.items.is_empty(), "Tasks was not turned on");
    assert_eq!(s.events.values().next().unwrap().summary, "Mine");
}

#[tokio::test]
async fn a_sensitive_task_goes_out_only_under_its_outward_title() {
    let mut w = world(&[GoogleScope::Calendar, GoogleScope::Tasks]).await;
    let secret = w.add(REAL_TITLE, DataClass::Sensitive, "2026-12-10").await;
    let mut vouched = w.task(
        &w.member.clone(),
        "Mortgage 4812.33",
        DataClass::Sensitive,
        "2026-12-11",
    );
    vouched.public_title = Some("Pay a bill".into());
    w.store.tasks().insert(&vouched).await.unwrap();

    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 4 });
    let log = w.log();
    for leak in ["Statin", "Okafor", "40mg", "Mortgage", "4812", REAL_TITLE] {
        assert!(!log.contains(leak), "{leak} reached Google:\n{log}");
    }
    {
        let s = w.api.state();
        let titles: BTreeSet<_> = s.events.values().map(|e| e.summary.as_str()).collect();
        assert_eq!(titles, BTreeSet::from(["Private reminder", "Pay a bill"]));
        for e in s.events.values() {
            assert!(
                e.description.starts_with(outbound::GENERIC_BODY),
                "{}",
                e.description
            );
        }
        let titles: BTreeSet<_> = s.items.values().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, BTreeSet::from(["Private reminder", "Pay a bill"]));
    }

    // Renaming the real title changes nothing outside: no request at all.
    let mut renamed = secret.clone();
    renamed.title = "Different secret".into();
    renamed.updated_at = at("2026-12-07T13:00:00Z");
    assert!(
        w.store
            .tasks()
            .save(&renamed, TaskState::Open)
            .await
            .unwrap()
    );
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 0 });
    assert!(!w.log().contains("Different"));
}

#[tokio::test]
async fn tasks_of_a_disabled_plugin_are_removed_and_not_synced() {
    let mut w = world(&[GoogleScope::Calendar]).await;
    let plugin = PluginId::parse("home-maintenance").unwrap();
    let subject = Subject::from(w.member.clone());
    w.store
        .enablement()
        .make_available(&plugin, &w.member, at("2026-12-07T12:00:00Z"))
        .await
        .unwrap();
    let mut t = w.task(
        &w.member.clone(),
        "Service boiler",
        DataClass::Personal,
        "2026-12-12",
    );
    t.source = plugin.as_str().into();
    w.store.tasks().insert(&t).await.unwrap();

    // Off: nothing is read or sent (rule 8).
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 0 });
    assert!(w.api.state().events.is_empty());

    w.store
        .enablement()
        .enable(&plugin, &subject, &w.member, at("2026-12-07T12:00:00Z"))
        .await
        .unwrap();
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 1 });
    assert_eq!(w.api.state().events.len(), 1);

    // Turned off again: the event is removed from the calendar.
    w.store
        .enablement()
        .disable(&plugin, &subject)
        .await
        .unwrap();
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 1 });
    assert!(w.api.state().events.is_empty());
}

#[tokio::test]
async fn a_revoked_grant_is_marked_broken_and_the_member_told_without_content() {
    let mut w = world(&[GoogleScope::Calendar]).await;
    w.add(REAL_TITLE, DataClass::Sensitive, "2026-12-10").await;
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 1 });

    *w.tokens.revoked.lock().unwrap() = true;
    w.add("Buy milk", DataClass::Personal, "2026-12-11").await;
    assert_eq!(w.pass().await, PassOutcome::Broken);
    assert_eq!(
        w.store
            .google()
            .get(&w.member)
            .await
            .unwrap()
            .unwrap()
            .status,
        GrantStatus::Broken
    );
    let inbox = w.notifier.list(&w.member, false, None, 30).await.unwrap();
    assert_eq!(inbox.items.len(), 1);
    let note = &inbox.items[0];
    let text = format!("{} {}", note.title, note.body);
    assert!(text.contains("Settings"));
    for leak in ["Statin", "Okafor", "milk", REAL_TITLE] {
        assert!(!text.contains(leak), "{text}");
    }

    // Told once; no more requests until the member connects again.
    let calls = w.calls();
    assert_eq!(w.pass().await, PassOutcome::Broken);
    assert_eq!(w.calls(), calls);
    assert_eq!(
        w.notifier
            .list(&w.member, false, None, 30)
            .await
            .unwrap()
            .items
            .len(),
        1
    );

    // Connecting again heals it, and the missing task is mirrored.
    *w.tokens.revoked.lock().unwrap() = false;
    let reconnect_at = *w.clock.lock().unwrap();
    w.store
        .google()
        .connect(
            &w.member,
            &BTreeSet::from([GoogleScope::Calendar]),
            Some("rt2"),
            reconnect_at,
        )
        .await
        .unwrap();
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 1 });
    assert_eq!(w.api.state().events.len(), 2);
}

#[tokio::test]
async fn google_answering_401_twice_breaks_the_grant() {
    let mut w = world(&[GoogleScope::Calendar]).await;
    w.add("Buy milk", DataClass::Personal, "2026-12-10").await;
    // One 401 is retried with a fresh token.
    w.api.state().errors = vec![ApiError::Auth];
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 1 });
    assert_eq!(*w.tokens.forgotten.lock().unwrap(), 1);

    w.add("More milk", DataClass::Personal, "2026-12-10").await;
    w.api.state().errors = vec![ApiError::Auth, ApiError::Auth];
    assert_eq!(w.pass().await, PassOutcome::Broken);
    assert_eq!(
        w.store
            .google()
            .get(&w.member)
            .await
            .unwrap()
            .unwrap()
            .status,
        GrantStatus::Broken
    );
}

#[tokio::test]
async fn failures_back_off_and_then_recover() {
    let mut w = world(&[GoogleScope::Calendar]).await;
    w.add("Buy milk", DataClass::Personal, "2026-12-10").await;

    w.api.state().errors = vec![ApiError::Transient("status 503".into())];
    assert_eq!(w.pass().await, PassOutcome::Retrying);
    let state = w.store.google().sync_state(&w.member).await.unwrap();
    assert_eq!(state.failures, 1);
    assert_eq!(
        state.next_attempt_at,
        Some(*w.clock.lock().unwrap() + Duration::seconds(60))
    );
    assert_eq!(
        w.store
            .google()
            .get(&w.member)
            .await
            .unwrap()
            .unwrap()
            .status,
        GrantStatus::Ok
    );

    // Inside the window nothing is sent.
    let calls = w.calls();
    w.advance(Duration::seconds(30));
    assert_eq!(w.pass().await, PassOutcome::Waiting);
    assert_eq!(w.calls(), calls);

    // Fails again: the delay doubles.
    w.advance(Duration::seconds(31));
    w.api.state().errors = vec![ApiError::Transient("status 503".into())];
    assert_eq!(w.pass().await, PassOutcome::Retrying);
    let state = w.store.google().sync_state(&w.member).await.unwrap();
    assert_eq!(state.failures, 2);
    assert_eq!(
        state.next_attempt_at,
        Some(*w.clock.lock().unwrap() + Duration::seconds(120))
    );

    w.advance(Duration::seconds(121));
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 1 });
    let state = w.store.google().sync_state(&w.member).await.unwrap();
    assert_eq!((state.failures, state.next_attempt_at), (0, None));
    assert!(state.last_synced_at.is_some());
    assert_eq!(w.api.state().events.len(), 1);
}

#[test]
fn backoff_is_capped() {
    let c = SyncConfig::new(Tz::UTC, APP);
    assert_eq!(c.backoff(1), Duration::seconds(60));
    assert_eq!(c.backoff(3), Duration::seconds(240));
    assert_eq!(c.backoff(30), Duration::seconds(3600));
}

#[tokio::test]
async fn a_rejected_item_does_not_block_the_others() {
    let mut w = world(&[GoogleScope::Calendar]).await;
    w.add("Aaa", DataClass::Personal, "2026-12-10").await;
    w.add("Bbb", DataClass::Personal, "2026-12-11").await;
    w.api.state().errors = vec![ApiError::Rejected(400)];
    assert_eq!(w.pass().await, PassOutcome::Retrying);
    assert_eq!(w.api.state().events.len(), 1, "the other one went through");
    w.advance(Duration::seconds(61));
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 1 });
    assert_eq!(w.api.state().events.len(), 2);
}

#[tokio::test]
async fn an_event_deleted_by_hand_in_google_is_made_again() {
    let mut w = world(&[GoogleScope::Calendar]).await;
    let mut t = w.add("Buy milk", DataClass::Personal, "2026-12-10").await;
    w.pass().await;
    w.api.state().events.clear();
    t.title = "Buy milk and eggs".into();
    t.updated_at = at("2026-12-07T13:00:00Z");
    w.store.tasks().save(&t, TaskState::Open).await.unwrap();
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 2 });
    assert_eq!(w.api.state().events.len(), 1);
}

#[tokio::test]
async fn disconnect_removes_what_was_mirrored_and_the_grant() {
    let mut w = world(&[GoogleScope::Calendar, GoogleScope::Tasks]).await;
    w.add("Buy milk", DataClass::Personal, "2026-12-10").await;
    w.pass().await;

    let clean = w
        .sync
        .disconnect(&w.member, &BTreeSet::from([GoogleScope::Calendar]))
        .await
        .unwrap();
    assert!(clean);
    {
        let s = w.api.state();
        assert!(s.events.is_empty());
        assert_eq!(s.items.len(), 1, "Tasks stays on");
    }
    // Still connected for Tasks, so passes go on and do not touch Calendar.
    assert_eq!(w.pass().await, PassOutcome::Synced { calls: 0 });

    // Google cannot be reached: the member still gets disconnected.
    w.api.state().errors = vec![ApiError::Transient("down".into())];
    let clean = w
        .sync
        .disconnect(&w.member, &BTreeSet::from([GoogleScope::Tasks]))
        .await
        .unwrap();
    assert!(!clean);
    assert!(w.store.google().get(&w.member).await.unwrap().is_none());
    assert_eq!(w.pass().await, PassOutcome::NotConnected);
}

// ---------------------------------------------------------------------------
// The REST client against a local fake of the Calendar and Tasks APIs.

mod http {
    use axum::Router;
    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::{delete, patch, post};
    use fa_google::GoogleEndpoints;
    use serde_json::{Value, json};

    use super::*;

    type Seen = Arc<Mutex<Vec<(String, String, String, Value)>>>;

    async fn serve() -> (HttpGoogleApi, Seen) {
        let seen: Seen = Arc::default();
        async fn create(
            State(seen): State<Seen>,
            Path(kind): Path<String>,
            headers: HeaderMap,
            axum::Json(body): axum::Json<Value>,
        ) -> axum::response::Response {
            let auth = headers["authorization"].to_str().unwrap().to_owned();
            seen.lock()
                .unwrap()
                .push(("POST".into(), kind.clone(), auth.clone(), body));
            if auth == "Bearer expired" {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            if auth == "Bearer busy" {
                return (
                    StatusCode::FORBIDDEN,
                    axum::Json(json!({"error": {"errors": [{"reason": "rateLimitExceeded"}]}})),
                )
                    .into_response();
            }
            if auth == "Bearer scopeless" {
                return (
                    StatusCode::FORBIDDEN,
                    axum::Json(
                        json!({"error": {"errors": [{"reason": "insufficientPermissions"}]}}),
                    ),
                )
                    .into_response();
            }
            axum::Json(json!({"id": format!("new-{kind}")})).into_response()
        }
        async fn update(
            State(seen): State<Seen>,
            Path((kind, id)): Path<(String, String)>,
            axum::Json(body): axum::Json<Value>,
        ) -> axum::response::Response {
            seen.lock().unwrap().push((
                "PATCH".into(),
                format!("{kind}/{id}"),
                String::new(),
                body,
            ));
            if id == "gone" {
                return StatusCode::NOT_FOUND.into_response();
            }
            axum::Json(json!({"id": id})).into_response()
        }
        async fn remove(
            State(seen): State<Seen>,
            Path((kind, id)): Path<(String, String)>,
        ) -> StatusCode {
            seen.lock().unwrap().push((
                "DELETE".into(),
                format!("{kind}/{id}"),
                String::new(),
                Value::Null,
            ));
            if id == "gone" {
                StatusCode::GONE
            } else {
                StatusCode::NO_CONTENT
            }
        }
        // `kind` is `events` or `tasks`; the two APIs differ only in path prefix.
        let app = Router::new()
            .route("/calendar/v3/calendars/primary/{kind}", post(create))
            .route("/calendar/v3/calendars/primary/{kind}/{id}", patch(update))
            .route("/calendar/v3/calendars/primary/{kind}/{id}", delete(remove))
            .route("/tasks/v1/lists/@default/{kind}", post(create))
            .route("/tasks/v1/lists/@default/{kind}/{id}", patch(update))
            .route("/tasks/v1/lists/@default/{kind}/{id}", delete(remove))
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let endpoints = GoogleEndpoints {
            api_base: url::Url::parse(&base).unwrap(),
            ..GoogleEndpoints::default()
        };
        (HttpGoogleApi::new(&endpoints).unwrap(), seen)
    }

    fn event() -> CalendarEvent {
        CalendarEvent {
            summary: "Private reminder".into(),
            description: "Open Family Assistant to see the details.".into(),
            start: EventTime::Date(NaiveDate::from_ymd_opt(2026, 12, 10).unwrap()),
            end: EventTime::Date(NaiveDate::from_ymd_opt(2026, 12, 11).unwrap()),
        }
    }

    fn item(done: bool) -> TaskItem {
        TaskItem {
            title: "Buy milk".into(),
            notes: String::new(),
            due: NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(),
            completed: done,
        }
    }

    #[tokio::test]
    async fn requests_have_the_right_shape() {
        let (api, seen) = serve().await;
        assert_eq!(
            api.upsert_event("tok", None, &event()).await.unwrap(),
            "new-events"
        );
        assert_eq!(
            api.upsert_event("tok", Some("abc"), &event())
                .await
                .unwrap(),
            "abc"
        );
        api.delete_event("tok", "abc").await.unwrap();
        assert_eq!(
            api.upsert_task("tok", None, &item(false)).await.unwrap(),
            "new-tasks"
        );
        api.upsert_task("tok", Some("t1"), &item(true))
            .await
            .unwrap();
        api.delete_task("tok", "t1").await.unwrap();

        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].2, "Bearer tok");
        assert_eq!(seen[0].3["start"], json!({"date": "2026-12-10"}));
        assert_eq!(seen[0].3["end"], json!({"date": "2026-12-11"}));
        assert_eq!(
            (seen[1].0.as_str(), seen[1].1.as_str()),
            ("PATCH", "events/abc")
        );
        assert_eq!(
            (seen[2].0.as_str(), seen[2].1.as_str()),
            ("DELETE", "events/abc")
        );
        assert_eq!(seen[3].3["status"], "needsAction");
        assert_eq!(seen[3].3["due"], "2026-12-10T00:00:00.000Z");
        assert_eq!(seen[4].3["status"], "completed");
        assert_eq!(
            (seen[5].0.as_str(), seen[5].1.as_str()),
            ("DELETE", "tasks/t1")
        );
    }

    #[tokio::test]
    async fn statuses_map_to_the_errors_the_sync_acts_on() {
        let (api, _) = serve().await;
        assert_eq!(
            api.upsert_event("expired", None, &event()).await,
            Err(ApiError::Auth)
        );
        assert!(matches!(
            api.upsert_event("busy", None, &event()).await,
            Err(ApiError::Transient(_))
        ));
        assert_eq!(
            api.upsert_event("scopeless", None, &event()).await,
            Err(ApiError::Forbidden)
        );
        assert_eq!(
            api.delete_event("tok", "gone").await,
            Err(ApiError::NotFound)
        );
        assert_eq!(
            api.upsert_task("tok", Some("gone"), &item(false)).await,
            Err(ApiError::NotFound)
        );
        // An id that is not one of Google's is refused before any request.
        assert!(matches!(
            api.delete_event("tok", "../../etc").await,
            Err(ApiError::Rejected(_))
        ));
    }

    #[tokio::test]
    async fn an_unreachable_google_is_transient() {
        let endpoints = GoogleEndpoints {
            api_base: url::Url::parse("http://127.0.0.1:9").unwrap(),
            ..GoogleEndpoints::default()
        };
        let api = HttpGoogleApi::new(&endpoints).unwrap();
        assert!(matches!(
            api.upsert_event("tok", None, &event()).await,
            Err(ApiError::Transient(_))
        ));
    }
}
