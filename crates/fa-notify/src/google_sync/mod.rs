//! Google Calendar and Tasks sync (WP-3.3).
//!
//! A member who turned the feature on (Settings, `fa-google` incremental
//! consent) gets the tasks **assigned to them** that have a due mirrored into
//! their own Google account:
//!
//! - **Calendar** (`calendar` scope): one event per open task with a due. A
//!   date makes an all-day event, a time a 30-minute event. This is how items
//!   reach the Nest Hub (DECISIONS 14). A finished task's event is deleted.
//! - **Google Tasks** (`tasks` scope): one item per task in the default list,
//!   marked completed when the task is done.
//!
//! The sync reconciles: every pass compares the tasks that should exist with
//! what was mirrored last time (`google_sync_items`, a hash of what was sent)
//! and sends only the difference, so an unchanged task costs no request, and
//! a deleted task, a disabled plugin (DECISIONS 226) or a finished task is
//! removed from Google. A pass runs every minute (the worker) and right after
//! a member connects.
//!
//! **Nothing leaves except the outward form.** Titles and descriptions come
//! from [`crate::outbound::outbound`] fed with `fa_bus::outward_title`: a
//! sensitive task goes out under its public title or "Private reminder", with
//! the fixed body and a link to the app, never its real title (CLAUDE.md rule
//! 6; DECISIONS 229, 235). Rule 8: tasks of a plugin that is off are not read.
//!
//! **Failures.** A network error, `429` or `5xx` backs the member's sync off
//! (one minute, doubling, up to an hour) and the next pass retries; an item
//! Google rejects is skipped the same way. If Google refuses the token
//! (revoked or expired), the grant is marked broken, the member gets one
//! inbox notice that says nothing about their tasks, and nothing more is
//! tried until they connect again.

mod api;
#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use chrono::NaiveDate;
use chrono_tz::Tz;
use fa_core::{DataClass, MemberId, Timestamp};
use fa_google::{AccessError, GoogleAccess};
use fa_store::{GoogleScope, GrantStatus, Store, StoreError, SyncItem, SyncState, Task, TaskState};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

pub use api::{
    ApiError, CalendarEvent, EventTime, GoogleApi, HttpGoogleApi, TaskItem, event_json, task_json,
};

use crate::outbound::{self, Content};
use crate::send::BoxFuture;
use crate::{Clock, Notification, Notifier, Severity};

/// Where access tokens come from. [`GoogleAccess`] in production, a fake in tests.
pub trait TokenSource: Send + Sync {
    /// A working token for `member`'s `scope`.
    fn access_token<'a>(
        &'a self,
        member: &'a MemberId,
        scope: GoogleScope,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<String, AccessError>>;
    /// Drops a cached token Google did not accept.
    fn forget(&self, member: &MemberId);
    /// Turns `scopes` off; with none left, revokes and deletes the token.
    fn disconnect<'a>(
        &'a self,
        member: &'a MemberId,
        scopes: &'a BTreeSet<GoogleScope>,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<(), AccessError>>;
}

impl TokenSource for GoogleAccess {
    fn access_token<'a>(
        &'a self,
        member: &'a MemberId,
        scope: GoogleScope,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<String, AccessError>> {
        Box::pin(GoogleAccess::access_token(self, member, scope, now))
    }

    fn forget(&self, member: &MemberId) {
        GoogleAccess::forget(self, member);
    }

    fn disconnect<'a>(
        &'a self,
        member: &'a MemberId,
        scopes: &'a BTreeSet<GoogleScope>,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<(), AccessError>> {
        Box::pin(GoogleAccess::disconnect(self, member, scopes, now))
    }
}

/// Settings of the sync.
#[derive(Debug, Clone)]
pub struct SyncConfig {
    /// The family's time zone (a task due at a time is dated in it for Google Tasks).
    pub timezone: Tz,
    /// The family's public URL; links in Google point to `<url>/tasks`.
    pub app_url: String,
    /// How often the worker looks at every member.
    pub interval: Duration,
    /// First retry delay; it doubles per failure.
    pub base_backoff: Duration,
    /// Longest retry delay.
    pub max_backoff: Duration,
    /// How long a finished task stays mirrored (marked done) before it is dropped.
    pub done_window: chrono::Duration,
}

impl SyncConfig {
    /// Defaults: a pass a minute, backoff from a minute to an hour.
    #[must_use]
    pub fn new(timezone: Tz, app_url: impl Into<String>) -> Self {
        Self {
            timezone,
            app_url: app_url.into(),
            interval: Duration::from_secs(60),
            base_backoff: Duration::from_secs(60),
            max_backoff: Duration::from_secs(3600),
            done_window: chrono::Duration::days(7),
        }
    }

    fn backoff(&self, failures: u32) -> chrono::Duration {
        let shift = failures.saturating_sub(1).min(20);
        let secs = self
            .base_backoff
            .as_secs()
            .saturating_mul(1u64 << shift)
            .min(self.max_backoff.as_secs());
        chrono::Duration::seconds(i64::try_from(secs).unwrap_or(3600))
    }
}

/// What one pass did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassOutcome {
    /// The member has no Calendar or Tasks grant.
    NotConnected,
    /// Waiting out a backoff.
    Waiting,
    /// Everything is mirrored. `calls` is how many Google requests it took.
    Synced {
        /// Requests sent to Google.
        calls: u32,
    },
    /// Some request failed; the next try is after a backoff.
    Retrying,
    /// Google refuses the grant; the member was told.
    Broken,
}

#[derive(Debug)]
enum PassError {
    /// Google did not accept the token (once is retried with a fresh one).
    AuthRejected,
    /// The grant is no longer usable.
    Broken,
    Transient(String),
    Store(StoreError),
}

impl From<StoreError> for PassError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// What a task should look like in Google, or nothing.
enum Desired {
    Event(CalendarEvent),
    Item(TaskItem),
}

/// The sync service.
#[derive(Clone)]
pub struct GoogleSync {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    notifier: Notifier,
    tokens: Arc<dyn TokenSource>,
    api: Arc<dyn GoogleApi>,
    config: SyncConfig,
    clock: Clock,
    /// One pass at a time, so the worker and "sync now" cannot interleave.
    running: Mutex<()>,
}

impl std::fmt::Debug for GoogleSync {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleSync").finish_non_exhaustive()
    }
}

fn fingerprint(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.len().to_le_bytes());
        h.update(p.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A due as the task stores it: a date, or a timestamp with offset.
fn parse_due(due: &str) -> Option<EventTime> {
    if let Ok(d) = NaiveDate::parse_from_str(due, "%Y-%m-%d") {
        return Some(EventTime::Date(d));
    }
    chrono::DateTime::parse_from_rfc3339(due)
        .ok()
        .map(EventTime::At)
}

impl GoogleSync {
    /// Builds the service.
    #[must_use]
    pub fn new(
        store: Store,
        notifier: Notifier,
        tokens: Arc<dyn TokenSource>,
        api: Arc<dyn GoogleApi>,
        config: SyncConfig,
        clock: Clock,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                notifier,
                tokens,
                api,
                config,
                clock,
                running: Mutex::new(()),
            }),
        }
    }

    /// Starts the worker: every `interval`, one pass per member with a Calendar
    /// or Tasks grant. Abort the handle to stop it.
    #[must_use]
    pub fn spawn(&self) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(this.inner.config.interval);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                this.pass_all().await;
            }
        })
    }

    /// One pass for everyone connected.
    pub async fn pass_all(&self) {
        let store = &self.inner.store;
        let mut members = BTreeSet::new();
        for scope in [GoogleScope::Calendar, GoogleScope::Tasks] {
            match store.google().with_scope(scope).await {
                Ok(grants) => members.extend(grants.into_iter().map(|g| g.member)),
                Err(e) => tracing::error!(error = %e, "google sync: cannot list grants"),
            }
        }
        for member in members {
            if let Err(e) = self.sync_member(&member).await {
                tracing::error!(error = %e, "google sync: store error");
            }
        }
    }

    /// One pass for one member, now (also run right after they connect).
    pub async fn sync_member(&self, member: &MemberId) -> Result<PassOutcome, StoreError> {
        let _one_at_a_time = self.inner.running.lock().await;
        let now = (self.inner.clock)();
        let store = &self.inner.store;
        let Some(grant) = store.google().get(member).await? else {
            return Ok(PassOutcome::NotConnected);
        };
        let services: Vec<GoogleScope> = [GoogleScope::Calendar, GoogleScope::Tasks]
            .into_iter()
            .filter(|s| grant.scopes.contains(s))
            .collect();
        if services.is_empty() {
            return Ok(PassOutcome::NotConnected);
        }
        let mut state = store.google().sync_state(member).await?;
        if grant.status == GrantStatus::Broken {
            self.tell_broken(member, &mut state).await?;
            return Ok(PassOutcome::Broken);
        }
        if state.next_attempt_at.is_some_and(|t| t > now) {
            return Ok(PassOutcome::Waiting);
        }

        let mut result = self.run_pass(member, &services, now).await;
        if matches!(result, Err(PassError::AuthRejected)) {
            // Once with a fresh token; a second refusal means the grant is dead.
            self.inner.tokens.forget(member);
            result = self.run_pass(member, &services, now).await;
            if matches!(result, Err(PassError::AuthRejected)) {
                result = Err(PassError::Broken);
            }
        }
        match result {
            Ok((calls, 0)) => {
                state.failures = 0;
                state.next_attempt_at = None;
                state.last_synced_at = Some(now);
                state.notified_broken = false;
                store.google().set_sync_state(member, &state).await?;
                Ok(PassOutcome::Synced { calls })
            }
            Ok(_) => {
                self.back_off(member, &mut state, now).await?;
                Ok(PassOutcome::Retrying)
            }
            Err(PassError::Broken) => {
                store.google().mark_broken(member, now).await?;
                self.tell_broken(member, &mut state).await?;
                Ok(PassOutcome::Broken)
            }
            Err(PassError::Transient(reason)) => {
                tracing::warn!(%reason, "google sync: will retry");
                self.back_off(member, &mut state, now).await?;
                Ok(PassOutcome::Retrying)
            }
            Err(PassError::Store(e)) => Err(e),
            Err(PassError::AuthRejected) => unreachable!("handled above"),
        }
    }

    async fn back_off(
        &self,
        member: &MemberId,
        state: &mut SyncState,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        state.failures = state.failures.saturating_add(1);
        state.next_attempt_at = Some(now + self.inner.config.backoff(state.failures));
        self.inner
            .store
            .google()
            .set_sync_state(member, state)
            .await
    }

    /// Tells the member once. The text says nothing about their tasks.
    async fn tell_broken(
        &self,
        member: &MemberId,
        state: &mut SyncState,
    ) -> Result<(), StoreError> {
        if state.notified_broken {
            return Ok(());
        }
        let n = Notification::core(
            Severity::ActionNeeded,
            "Google sync needs you",
            "Google no longer lets Family Assistant reach your account, so your tasks have \
             stopped syncing. Open Settings and connect Google again.",
            DataClass::Personal,
        );
        if let Err(e) = self.inner.notifier.notify(member, &n).await {
            tracing::warn!(error = %e, "google sync: could not tell the member");
            return Ok(());
        }
        state.notified_broken = true;
        self.inner
            .store
            .google()
            .set_sync_state(member, state)
            .await
    }

    /// Turns the outward form of a task into what Google gets.
    fn desired(&self, task: &Task, service: GoogleScope, mirrored: bool) -> Option<Desired> {
        let open = matches!(task.state, TaskState::Open | TaskState::AwaitingApproval);
        let done = task.state == TaskState::Done;
        let due = parse_due(task.due.as_deref()?)?;
        // CLAUDE.md rule 6: the text is built by `outbound` from the outward
        // title only. The real title of a sensitive task never reaches here.
        let title = fa_bus::outward_title(task);
        let out = outbound::outbound(
            task.data_class,
            None,
            &Content {
                title: title.clone(),
                body: String::new(),
                link: None,
                public_title: Some(title),
            },
            &self.inner.config.app_url,
        );
        let link = format!("{}/tasks", self.inner.config.app_url.trim_end_matches('/'));
        let description = if out.body.is_empty() {
            link
        } else {
            format!("{}\n{link}", out.body)
        };
        match service {
            GoogleScope::Calendar if open => {
                let end = match &due {
                    EventTime::Date(d) => EventTime::Date(d.succ_opt()?),
                    EventTime::At(t) => EventTime::At(*t + chrono::Duration::minutes(30)),
                };
                Some(Desired::Event(CalendarEvent {
                    summary: out.title,
                    description,
                    start: due,
                    end,
                }))
            }
            GoogleScope::Tasks if open || (done && mirrored) => {
                let date = match due {
                    EventTime::Date(d) => d,
                    EventTime::At(t) => t.with_timezone(&self.inner.config.timezone).date_naive(),
                };
                Some(Desired::Item(TaskItem {
                    title: out.title,
                    notes: description,
                    due: date,
                    completed: done,
                }))
            }
            _ => None,
        }
    }

    /// One reconcile of every service. Returns (requests sent, items that failed).
    async fn run_pass(
        &self,
        member: &MemberId,
        services: &[GoogleScope],
        now: Timestamp,
    ) -> Result<(u32, u32), PassError> {
        let store = &self.inner.store;
        let tasks = store
            .tasks()
            .for_google_sync(member, now - self.inner.config.done_window)
            .await?;
        let (mut calls, mut failed) = (0u32, 0u32);
        for &service in services {
            let token = match self.inner.tokens.access_token(member, service, now).await {
                Ok(t) => t,
                Err(AccessError::Revoked | AccessError::Broken | AccessError::NotConnected) => {
                    return Err(PassError::Broken);
                }
                Err(AccessError::Refused(_)) => return Err(PassError::Broken),
                Err(AccessError::Transient(e)) => return Err(PassError::Transient(e)),
                Err(AccessError::Store(e)) => return Err(PassError::Store(e)),
            };
            let items: HashMap<String, SyncItem> = store
                .google()
                .items(member, service)
                .await?
                .into_iter()
                .map(|i| (i.task_id.clone(), i))
                .collect();

            let mut wanted: HashMap<String, (Desired, String)> = HashMap::new();
            for task in &tasks {
                let mirrored = items.contains_key(task.id.as_str());
                if let Some(d) = self.desired(task, service, mirrored) {
                    let print = match &d {
                        Desired::Event(e) => fingerprint(&[&event_json(e).to_string()]),
                        Desired::Item(t) => fingerprint(&[&task_json(t).to_string()]),
                    };
                    wanted.insert(task.id.as_str().to_owned(), (d, print));
                }
            }

            // Gone from the wanted set: deleted, finished, plugin off, due removed.
            for (task_id, item) in &items {
                if wanted.contains_key(task_id) {
                    continue;
                }
                calls += 1;
                match self.delete(service, &token, &item.external_id).await {
                    Ok(()) | Err(ApiError::NotFound) => {
                        store.google().delete_item(member, task_id, service).await?;
                    }
                    Err(e) => self.item_error(e, &mut failed)?,
                }
            }
            for (task_id, (d, print)) in wanted {
                let existing = items.get(&task_id);
                if existing.is_some_and(|i| i.fingerprint == print) {
                    continue;
                }
                calls += 1;
                let mut id = existing.map(|i| i.external_id.as_str());
                let mut sent = self.upsert(service, &token, id, &d).await;
                if matches!(sent, Err(ApiError::NotFound)) && id.is_some() {
                    // Deleted by hand in Google: make it again.
                    id = None;
                    calls += 1;
                    sent = self.upsert(service, &token, id, &d).await;
                }
                match sent {
                    Ok(external_id) => {
                        let item = SyncItem {
                            task_id,
                            service,
                            external_id,
                            fingerprint: print,
                        };
                        store.google().put_item(member, &item, now).await?;
                    }
                    Err(e) => self.item_error(e, &mut failed)?,
                }
            }
        }
        Ok((calls, failed))
    }

    /// Auth and transient errors end the pass; the rest only fail the item.
    fn item_error(&self, e: ApiError, failed: &mut u32) -> Result<(), PassError> {
        match e {
            ApiError::Auth => Err(PassError::AuthRejected),
            ApiError::Forbidden => Err(PassError::Broken),
            ApiError::Transient(reason) => Err(PassError::Transient(reason)),
            ApiError::NotFound | ApiError::Rejected(_) => {
                *failed += 1;
                Ok(())
            }
        }
    }

    async fn upsert(
        &self,
        service: GoogleScope,
        token: &str,
        id: Option<&str>,
        d: &Desired,
    ) -> Result<String, ApiError> {
        match (service, d) {
            (GoogleScope::Calendar, Desired::Event(e)) => {
                self.inner.api.upsert_event(token, id, e).await
            }
            (_, Desired::Item(t)) => self.inner.api.upsert_task(token, id, t).await,
            _ => Err(ApiError::Rejected(0)),
        }
    }

    async fn delete(&self, service: GoogleScope, token: &str, id: &str) -> Result<(), ApiError> {
        match service {
            GoogleScope::Calendar => self.inner.api.delete_event(token, id).await,
            _ => self.inner.api.delete_task(token, id).await,
        }
    }

    /// Turns Calendar and/or Tasks off for a member: removes what was mirrored
    /// from their Google account (best effort), then drops the scopes and, if
    /// it was the last one, revokes and deletes the token. Returns whether
    /// every mirrored item was removed from Google.
    pub async fn disconnect(
        &self,
        member: &MemberId,
        scopes: &BTreeSet<GoogleScope>,
    ) -> Result<bool, AccessError> {
        let _one_at_a_time = self.inner.running.lock().await;
        let now = (self.inner.clock)();
        let store = &self.inner.store;
        let mut clean = true;
        for &service in scopes {
            if !matches!(service, GoogleScope::Calendar | GoogleScope::Tasks) {
                continue;
            }
            let items = store.google().items(member, service).await?;
            if items.is_empty() {
                continue;
            }
            let token = match self.inner.tokens.access_token(member, service, now).await {
                Ok(t) => Some(t),
                Err(AccessError::Store(e)) => return Err(AccessError::Store(e)),
                Err(_) => None,
            };
            for item in items {
                let removed = match &token {
                    Some(t) => matches!(
                        self.delete(service, t, &item.external_id).await,
                        Ok(()) | Err(ApiError::NotFound)
                    ),
                    None => false,
                };
                clean &= removed;
                store
                    .google()
                    .delete_item(member, &item.task_id, service)
                    .await?;
            }
        }
        self.inner.tokens.disconnect(member, scopes, now).await?;
        Ok(clean)
    }
}
