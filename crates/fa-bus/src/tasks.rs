//! The Tasks entity (WP-2.5; DESIGN_SPEC section 7, ARCHITECTURE sections 4 and 6).
//!
//! - **Plugins** reach it through the host's `tasks` service
//!   ([`Tasks::plugin_upsert`] and friends): upsert by (plugin, subject,
//!   `source_ref`), complete, remove, list. Nothing here checks consent
//!   (CLAUDE.md rule 4); the host checks the manifest and the data class
//!   ceiling, and the plugin always runs for one subject.
//! - **Members** reach it through the server's routes ([`Tasks::list`],
//!   [`Tasks::today`], [`Tasks::create_plain`], [`Tasks::complete`],
//!   [`Tasks::approve`], [`Tasks::send_back`], [`Tasks::accept`],
//!   [`Tasks::decline`], [`Tasks::update_plain`], [`Tasks::delete_plain`]).
//!   A member sees tasks assigned to them, tasks they approve, their
//!   children's tasks and the plain tasks they made; anything else is
//!   [`TaskError::NotFound`].
//! - **Assignment** (ARCHITECTURE section 6): a task goes straight to its
//!   assignee when the assignee is the subject member, belongs to the subject
//!   household, shares a household with the subject member, or the acting
//!   person is the assignee's guardian. Otherwise it is a *request*
//!   (`requested`) the assignee accepts or declines.
//! - **Approval**: a task with an approver other than the assignee becomes
//!   `awaiting_approval` when the assignee completes it, and `done` when the
//!   approver approves (or `open` again when sent back).
//! - **Recurrence**: completing a recurring task leaves its row `done` and
//!   adds the next occurrence ([`crate::recurrence`]).
//! - **Events** (`task.created`, `task.requested`, `task.accepted`,
//!   `task.declined`, `task.awaiting-approval`, `task.approved`,
//!   `task.sent-back`, `task.completed`, `task.removed`) carry ids and the
//!   state, never a title (CLAUDE.md rule 6). They are best effort: a failure
//!   to publish is logged, the change stands.
//! - **Reminders** go through the [`TaskReminders`] seam; see its docs for
//!   where `fa-notify` plugs in. Everything the seam receives already uses
//!   the outward title.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use chrono_tz::Tz;
use fa_contract::{Schema, validate};
use fa_core::{DataClass, MemberId, PluginId, Subject, TaskId, Timestamp};
use fa_store::{Filter, Store, StoreError, Task, TaskState};
use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::ids::new_task_id;
use crate::recurrence::{Recurrence, due_instant, next_due, parse_due};
use crate::{BoxFuture, Bus, BusError};

/// The source recorded on tasks members make themselves.
pub const CORE_TASK_SOURCE: &str = "core";

/// The title that leaves the server for a sensitive task that has no
/// `public_title` (DECISIONS 157).
pub const GENERIC_TITLE: &str = "Private reminder";

/// Most done tasks the Done list returns.
const DONE_LIMIT: usize = 50;

/// Longest schema error text handed back to a plugin.
const MAX_ERROR_CHARS: usize = 300;

/// Why a task operation failed.
#[derive(Debug, Error)]
pub enum TaskError {
    /// The input is wrong; the text says how (never contains stored data).
    #[error("invalid: {0}")]
    Invalid(String),
    /// Allowed to see it, not allowed to do this.
    #[error("denied: {0}")]
    Denied(String),
    /// No such task, or the caller may not see it.
    #[error("not found")]
    NotFound,
    /// The task is not in a state this applies to.
    #[error("the task is not in a state this applies to")]
    WrongState,
    /// The database failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// An id could not be made.
    #[error(transparent)]
    Bus(#[from] BusError),
}

fn invalid(text: impl Into<String>) -> TaskError {
    TaskError::Invalid(text.into())
}

/// What a reminder is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderKind {
    /// A task came due.
    Due,
    /// Someone asked the member to take a task.
    Request,
    /// A task is waiting for the member's approval.
    ApprovalNeeded,
}

/// What the notifier is told. The title is always the outward one (the real
/// title, or for a sensitive task its public title or [`GENERIC_TITLE`]), so
/// an implementation cannot leak a sensitive title by accident.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskReminder {
    /// The task.
    pub task_id: TaskId,
    /// Who to tell.
    pub member: MemberId,
    /// What about.
    pub kind: ReminderKind,
    /// The outward title.
    pub title: String,
    /// The task's data class (the notification carries the same label).
    pub data_class: DataClass,
    /// The task's due, as stored.
    pub due: Option<String>,
}

/// The seam to notifications. `fa-notify` (WP-2.6) is wired in at
/// integration: build an implementation over `Notifier::notify` that turns a
/// [`TaskReminder`] into a notification for `member` (severity from the kind,
/// `data_class` copied, `public_title` set for sensitive tasks, link to the
/// Tasks screen) and give it to [`Tasks::set_reminders`] in `fa-server`'s
/// `main`. Until then [`NoReminders`] does nothing.
pub trait TaskReminders: Send + Sync {
    /// Tells `reminder.member`. Failures are the implementation's to log.
    fn remind<'a>(&'a self, reminder: &'a TaskReminder) -> BoxFuture<'a, ()>;
}

/// Sends nothing.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoReminders;

impl TaskReminders for NoReminders {
    fn remind<'a>(&'a self, _reminder: &'a TaskReminder) -> BoxFuture<'a, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// Which tasks a list is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Assigned to the viewer.
    Mine,
    /// Assigned to the viewer's children.
    Children,
    /// Plain tasks the viewer made for someone else.
    Created,
}

/// Which part of a scope a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bucket {
    /// Open and due today or earlier.
    Today,
    /// Open with a later or no due, and tasks waiting for approval.
    Upcoming,
    /// Finished, newest first.
    Done,
    /// Requests waiting for the assignee.
    Requests,
}

/// The Home "Today" list.
#[derive(Debug, Clone, Default)]
pub struct TodayList {
    /// Open and due today or overdue, assigned to the viewer.
    pub today: Vec<Task>,
    /// Waiting for the viewer's approval.
    pub approvals: Vec<Task>,
    /// Requests the viewer may accept or decline.
    pub requests: Vec<Task>,
    /// Tasks the viewer finished today.
    pub done_today: usize,
    /// Days in a row (up to today, or yesterday if nothing yet today) with a finished task.
    pub streak_days: u32,
}

/// Who is calling and for whom, when a plugin (or the core on a member's
/// behalf) makes a task.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    /// The plugin id, or [`CORE_TASK_SOURCE`].
    pub source: &'a str,
    /// The member or household whose data it is.
    pub owner: &'a Subject,
    /// The signed-in person, if any (`None` for the system); the guardian exception looks at it.
    pub actor: Option<&'a MemberId>,
    /// The highest data class the source may use.
    pub max_class: DataClass,
}

struct Inner {
    store: Store,
    timezone: Tz,
    bus: OnceLock<Bus>,
    reminders: OnceLock<Arc<dyn TaskReminders>>,
}

/// The tasks service. Cheap to clone; clones share everything.
#[derive(Clone)]
pub struct Tasks {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Tasks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tasks").finish_non_exhaustive()
    }
}

/// When a task due on a date (no time) is reminded, in the family time zone.
const DATE_ONLY_REMINDER: chrono::NaiveTime = chrono::NaiveTime::from_hms_opt(8, 0, 0).unwrap();

/// The title that may leave the server: the real one unless the task is
/// sensitive, then its public title or [`GENERIC_TITLE`].
#[must_use]
pub fn outward_title(task: &Task) -> String {
    if task.data_class.is_sensitive() {
        task.public_title
            .clone()
            .unwrap_or_else(|| GENERIC_TITLE.to_owned())
    } else {
        task.title.clone()
    }
}

/// The title a viewer sees on a screen: the real one unless the task is
/// sensitive and the viewer is not its owner (`is_owner`: the member it
/// belongs to, or an adult of the household that owns it). Everyone else, the
/// assignee, approver or guardian included, gets the outward title.
#[must_use]
pub fn title_for(task: &Task, is_owner: bool) -> String {
    if is_owner || !task.data_class.is_sensitive() {
        task.title.clone()
    } else {
        outward_title(task)
    }
}

impl Tasks {
    /// A tasks service over `store`, in the family's time zone.
    #[must_use]
    pub fn new(store: Store, timezone: Tz) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                timezone,
                bus: OnceLock::new(),
                reminders: OnceLock::new(),
            }),
        }
    }

    /// Publishes `task.*` events on `bus`. Only the first call has an effect.
    pub fn attach_bus(&self, bus: Bus) {
        let _ = self.inner.bus.set(bus);
    }

    /// Sets where reminders go. Only the first call has an effect.
    pub fn set_reminders(&self, reminders: Arc<dyn TaskReminders>) {
        let _ = self.inner.reminders.set(reminders);
    }

    fn store(&self) -> &Store {
        &self.inner.store
    }

    fn today(&self, now: Timestamp) -> chrono::NaiveDate {
        now.with_timezone(&self.inner.timezone).date_naive()
    }

    // ----- events and reminders --------------------------------------------

    async fn emit(&self, topic: &str, t: &Task) {
        let Some(bus) = self.inner.bus.get() else {
            return;
        };
        let class = if t.data_class == DataClass::Public {
            DataClass::Public
        } else {
            DataClass::Personal
        };
        let payload = json!({
            "task_id": t.id,
            "source": t.source,
            "assignee": t.assignee,
            "approver": t.approver,
            "state": t.state.as_str(),
        });
        // Only the plugin that made the task hears about it; a plain task's
        // events go to no plugin (another plugin would learn of tasks that
        // are not its own).
        let to: Vec<PluginId> = PluginId::parse(&t.source)
            .ok()
            .filter(|p| p.as_str() != crate::CORE_SOURCE)
            .into_iter()
            .collect();
        if let Err(e) = bus
            .publish_core_to(
                &format!("task.{topic}"),
                t.owner.clone(),
                class,
                payload,
                &to,
            )
            .await
        {
            tracing::warn!(topic, error = %e, "task event was not published");
        }
    }

    async fn remind(&self, kind: ReminderKind, member: &MemberId, t: &Task) {
        let Some(reminders) = self.inner.reminders.get() else {
            return;
        };
        let reminder = TaskReminder {
            task_id: t.id.clone(),
            member: member.clone(),
            kind,
            title: outward_title(t),
            data_class: t.data_class,
            due: t.due.clone(),
        };
        reminders.remind(&reminder).await;
    }

    /// Sends the due reminder for every open task that has come due and has
    /// not been reminded. Call it about once a minute. Returns how many.
    pub async fn remind_due(&self, now: Timestamp) -> Result<u32, TaskError> {
        let mut sent = 0;
        for t in self.store().tasks().unreminded().await? {
            let Some(due) = t
                .due
                .as_deref()
                .and_then(|d| parse_due(d, self.inner.timezone))
            else {
                continue;
            };
            // A date-only due is reminded at 08:00 family time, not at midnight.
            let at = crate::recurrence::Due {
                time: due.time.or(Some(DATE_ONLY_REMINDER)),
                ..due
            };
            let reached = due_instant(at, self.inner.timezone).is_some_and(|i| now >= i);
            if !reached {
                continue;
            }
            self.store().tasks().mark_reminded(&t.id, now).await?;
            self.remind(ReminderKind::Due, &t.assignee, &t).await;
            sent += 1;
        }
        Ok(sent)
    }

    // ----- rules -------------------------------------------------------------

    /// Whether a task for `assignee` made in `owner`'s name goes straight to
    /// them (`true`) or is a request (`false`).
    async fn goes_direct(
        &self,
        owner: &Subject,
        assignee: &MemberId,
        actor: Option<&MemberId>,
    ) -> Result<bool, TaskError> {
        let rel = self.store().relations();
        let direct = match owner {
            Subject::Member(m) => m == assignee || rel.share_household(m, assignee).await?,
            Subject::Household(h) => rel.households_of(assignee).await?.contains(h),
        };
        if direct {
            return Ok(true);
        }
        match actor {
            Some(a) => Ok(rel.is_guardian_of(a, assignee).await?),
            None => Ok(false),
        }
    }

    /// An approver is the owner, the assignee, the assignee's guardian or
    /// someone in the assignee's household: not an arbitrary member.
    async fn approver_ok(
        &self,
        owner: &Subject,
        assignee: &MemberId,
        approver: &MemberId,
    ) -> Result<bool, TaskError> {
        if approver == assignee || owner.as_str() == approver.as_str() {
            return Ok(true);
        }
        let rel = self.store().relations();
        Ok(rel.is_guardian_of(approver, assignee).await?
            || rel.share_household(approver, assignee).await?)
    }

    async fn member_exists(&self, id: &MemberId) -> Result<bool, TaskError> {
        Ok(self.store().members().get(id).await?.is_some())
    }

    // ----- plugin side -------------------------------------------------------

    /// Creates or updates the task with `input["source_ref"]` for the
    /// source's owner (`task-input.schema.json`). Returns its id. Calling it
    /// again with the same input changes nothing; a changed `due` reopens a
    /// done task (DECISIONS 158).
    pub async fn plugin_upsert(
        &self,
        src: &Source<'_>,
        input: &Value,
        now: Timestamp,
    ) -> Result<TaskId, TaskError> {
        Ok(self.upsert(src, input, now).await?.0.id)
    }

    /// Marks the source's task done, or awaiting approval. Completing a task
    /// that is already done or awaiting approval is accepted.
    pub async fn plugin_complete(
        &self,
        src: &Source<'_>,
        id: &str,
        now: Timestamp,
    ) -> Result<(), TaskError> {
        let t = self.owned(src, id).await?;
        match t.state {
            TaskState::Open => {
                self.finish(t, now).await?;
                Ok(())
            }
            TaskState::AwaitingApproval | TaskState::Done => Ok(()),
            TaskState::Requested | TaskState::Declined => Err(TaskError::WrongState),
        }
    }

    /// Removes the source's task (and the other occurrences of a recurring one).
    pub async fn plugin_remove(&self, src: &Source<'_>, id: &str) -> Result<(), TaskError> {
        let t = self.owned(src, id).await?;
        self.store().tasks().delete_series(&t.id).await?;
        self.emit("removed", &t).await;
        Ok(())
    }

    /// The source's tasks for its owner matching `filter` (`store-filter.schema.json`,
    /// fields as in `task.schema.json`), as `task.schema.json` objects.
    pub async fn plugin_list(
        &self,
        src: &Source<'_>,
        filter: &Value,
    ) -> Result<Vec<Value>, TaskError> {
        let filter = Filter::from_json(filter).map_err(|e| match e {
            StoreError::Invalid(r) => invalid(r),
            other => other.into(),
        })?;
        let rows = self
            .store()
            .tasks()
            .query_source(src.source, src.owner, &filter)
            .await?;
        Ok(rows.iter().map(Task::schema_json).collect())
    }

    async fn owned(&self, src: &Source<'_>, id: &str) -> Result<Task, TaskError> {
        let id = TaskId::parse(id).map_err(|_| invalid("not a task id"))?;
        self.store()
            .tasks()
            .get(&id)
            .await?
            .filter(|t| t.source == src.source && &t.owner == src.owner)
            .ok_or(TaskError::NotFound)
    }

    // ----- upsert ----------------------------------------------------------

    async fn upsert(
        &self,
        src: &Source<'_>,
        input: &Value,
        now: Timestamp,
    ) -> Result<(Task, bool), TaskError> {
        validate(Schema::TaskInput, input).map_err(|e| {
            let mut text = e.to_string();
            text.truncate(
                (0..=MAX_ERROR_CHARS.min(text.len()))
                    .rev()
                    .find(|&i| text.is_char_boundary(i))
                    .unwrap_or(0),
            );
            invalid(text)
        })?;
        let text = |k: &str| input.get(k).and_then(Value::as_str).map(str::to_owned);
        let class: DataClass = serde_json::from_value(input["data_class"].clone())
            .map_err(|_| invalid("data_class"))?;
        if class > src.max_class {
            return Err(TaskError::Denied(
                "data class is stricter than the source's data_class_max".into(),
            ));
        }
        let assignee = match (text("assignee"), src.owner) {
            (Some(a), _) => MemberId::parse(a).map_err(|_| invalid("assignee"))?,
            (None, Subject::Member(m)) => m.clone(),
            (None, Subject::Household(_)) => {
                return Err(invalid("a household's task needs an assignee"));
            }
        };
        if !self.member_exists(&assignee).await? {
            return Err(invalid("the assignee is not a member"));
        }
        let approver = text("approver")
            .map(|a| MemberId::parse(a).map_err(|_| invalid("approver")))
            .transpose()?;
        if let Some(a) = &approver
            && (!self.member_exists(a).await? || !self.approver_ok(src.owner, &assignee, a).await?)
        {
            return Err(invalid(
                "the approver must be the assignee's guardian or share their household",
            ));
        }
        let recurrence = text("recurrence");
        if recurrence
            .as_deref()
            .is_some_and(|r| Recurrence::parse(r).is_none())
        {
            return Err(invalid("recurrence"));
        }
        let due = text("due");
        if due
            .as_deref()
            .is_some_and(|d| parse_due(d, self.inner.timezone).is_none())
        {
            return Err(invalid("due is not a date or a timestamp"));
        }
        let source_ref = text("source_ref").unwrap_or_default();
        let existing = self
            .store()
            .tasks()
            .latest(src.source, src.owner, &source_ref)
            .await?;

        let fields = |t: &mut Task| {
            t.title = text("title").unwrap_or_default();
            t.public_title = text("public_title");
            t.data_class = class;
            t.severity = text("severity").unwrap_or_else(|| "info".to_owned());
            t.recurrence = recurrence.clone();
            t.approver = approver.clone();
            t.link = input.get("link").cloned();
        };

        let Some(mut t) = existing else {
            let direct = self.goes_direct(src.owner, &assignee, src.actor).await?;
            let mut t = Task {
                id: new_task_id(now)?,
                owner: src.owner.clone(),
                source: src.source.to_owned(),
                source_ref,
                occurrence: 1,
                assignee: assignee.clone(),
                requester: if direct { None } else { src.actor.cloned() },
                approver: None,
                title: String::new(),
                public_title: None,
                data_class: class,
                severity: String::new(),
                due: due.clone(),
                anchor_due: due,
                recurrence: None,
                link: None,
                state: if direct {
                    TaskState::Open
                } else {
                    TaskState::Requested
                },
                external_calendar_id: None,
                reminded_at: None,
                completed_at: None,
                created_at: now,
                updated_at: now,
            };
            fields(&mut t);
            self.store().tasks().insert(&t).await.map_err(|e| match e {
                StoreError::Conflict(_) => invalid("the task was created at the same time"),
                other => other.into(),
            })?;
            self.emit("created", &t).await;
            if t.state == TaskState::Requested {
                self.emit("requested", &t).await;
                self.remind(ReminderKind::Request, &t.assignee, &t).await;
            }
            return Ok((t, true));
        };

        let before = t.state;
        let due_changed = t.due != due;
        if t.assignee != assignee {
            let direct = self.goes_direct(src.owner, &assignee, src.actor).await?;
            t.assignee = assignee;
            t.requester = if direct { None } else { src.actor.cloned() };
            if matches!(
                t.state,
                TaskState::Open | TaskState::Requested | TaskState::Declined
            ) {
                t.state = if direct {
                    TaskState::Open
                } else {
                    TaskState::Requested
                };
            }
            t.reminded_at = None;
        }
        fields(&mut t);
        if due_changed {
            t.due.clone_from(&due);
            t.anchor_due = due;
            t.reminded_at = None;
            if t.state == TaskState::Done {
                t.state = TaskState::Open;
                t.completed_at = None;
            }
        }
        t.updated_at = now;
        if !self.store().tasks().save(&t, before).await? {
            return Err(TaskError::WrongState);
        }
        if before != TaskState::Requested && t.state == TaskState::Requested {
            self.emit("requested", &t).await;
            self.remind(ReminderKind::Request, &t.assignee, &t).await;
        }
        Ok((t, false))
    }

    // ----- completion --------------------------------------------------------

    /// The assignee finished it: done, or awaiting approval.
    async fn finish(&self, mut t: Task, now: Timestamp) -> Result<Task, TaskError> {
        match &t.approver {
            Some(approver) if approver != &t.assignee => {
                let approver = approver.clone();
                t.state = TaskState::AwaitingApproval;
                t.completed_at = Some(now);
                t.updated_at = now;
                if !self.store().tasks().save(&t, TaskState::Open).await? {
                    return Err(TaskError::WrongState);
                }
                self.emit("awaiting-approval", &t).await;
                self.remind(ReminderKind::ApprovalNeeded, &approver, &t)
                    .await;
                Ok(t)
            }
            _ => self.mark_done(t, TaskState::Open, now).await,
        }
    }

    /// Done for good: the row is closed and a recurring task gets its next occurrence.
    async fn mark_done(
        &self,
        mut t: Task,
        from: TaskState,
        now: Timestamp,
    ) -> Result<Task, TaskError> {
        t.state = TaskState::Done;
        t.completed_at = Some(now);
        t.updated_at = now;
        if !self.store().tasks().save(&t, from).await? {
            return Err(TaskError::WrongState);
        }
        self.emit("completed", &t).await;
        let next = t
            .recurrence
            .as_deref()
            .and_then(Recurrence::parse)
            .and_then(|rec| {
                next_due(
                    rec,
                    t.anchor_due.as_deref(),
                    t.due.as_deref(),
                    now,
                    self.inner.timezone,
                )
            });
        if let Some((due, anchor)) = next {
            let mut n = t.clone();
            n.id = new_task_id(now)?;
            n.occurrence += 1;
            n.state = TaskState::Open;
            n.requester = None;
            n.due = Some(due);
            n.anchor_due = Some(anchor);
            n.reminded_at = None;
            n.completed_at = None;
            n.external_calendar_id = None;
            n.created_at = now;
            n.updated_at = now;
            self.store().tasks().insert(&n).await?;
            self.emit("created", &n).await;
        }
        Ok(t)
    }

    // ----- member side -----------------------------------------------------

    /// The task, if `viewer` may see it.
    async fn visible(
        &self,
        viewer: &MemberId,
        id: &str,
    ) -> Result<(Task, Vec<MemberId>), TaskError> {
        let id = TaskId::parse(id).map_err(|_| TaskError::NotFound)?;
        let t = self
            .store()
            .tasks()
            .get(&id)
            .await?
            .ok_or(TaskError::NotFound)?;
        let children = self.store().relations().children_of(viewer).await?;
        let sees = &t.assignee == viewer
            || t.approver.as_ref() == Some(viewer)
            || children.contains(&t.assignee)
            || (t.source == CORE_TASK_SOURCE && t.owner.as_str() == viewer.as_str());
        if sees {
            Ok((t, children))
        } else {
            Err(TaskError::NotFound)
        }
    }

    /// One task `viewer` may see.
    pub async fn get(&self, viewer: &MemberId, id: &str) -> Result<Task, TaskError> {
        Ok(self.visible(viewer, id).await?.0)
    }

    /// `viewer`'s tasks in `scope`, narrowed to `bucket`, in the family time zone.
    pub async fn list(
        &self,
        viewer: &MemberId,
        scope: Scope,
        bucket: Bucket,
        now: Timestamp,
    ) -> Result<Vec<Task>, TaskError> {
        let children = self.store().relations().children_of(viewer).await?;
        let all = self.store().tasks().visible_to(viewer, &children).await?;
        let today = self.today(now);
        let tz = self.inner.timezone;
        let in_scope = |t: &Task| match scope {
            Scope::Mine => &t.assignee == viewer,
            Scope::Children => children.contains(&t.assignee),
            Scope::Created => {
                t.source == CORE_TASK_SOURCE
                    && t.owner.as_str() == viewer.as_str()
                    && &t.assignee != viewer
            }
        };
        let due_date = |t: &Task| {
            t.due
                .as_deref()
                .and_then(|d| parse_due(d, tz))
                .map(|d| d.date)
        };
        let mut rows: Vec<Task> = all
            .into_iter()
            .filter(|t| in_scope(t))
            .filter(|t| match bucket {
                Bucket::Today => {
                    t.state == TaskState::Open && due_date(t).is_some_and(|d| d <= today)
                }
                Bucket::Upcoming => match t.state {
                    TaskState::Open => due_date(t).is_none_or(|d| d > today),
                    TaskState::AwaitingApproval => true,
                    _ => false,
                },
                Bucket::Done => t.state == TaskState::Done,
                Bucket::Requests => t.state == TaskState::Requested,
            })
            .collect();
        if bucket == Bucket::Done {
            rows.sort_by_key(|a| std::cmp::Reverse(a.completed_at));
            rows.truncate(DONE_LIMIT);
        } else {
            rows.sort_by(|a, b| {
                (a.due.is_none(), &a.due, a.created_at).cmp(&(
                    b.due.is_none(),
                    &b.due,
                    b.created_at,
                ))
            });
        }
        Ok(rows)
    }

    /// Tasks waiting for `viewer`'s approval.
    pub async fn approvals(&self, viewer: &MemberId) -> Result<Vec<Task>, TaskError> {
        let children = self.store().relations().children_of(viewer).await?;
        Ok(self
            .store()
            .tasks()
            .visible_to(viewer, &children)
            .await?
            .into_iter()
            .filter(|t| {
                t.state == TaskState::AwaitingApproval && t.approver.as_ref() == Some(viewer)
            })
            .collect())
    }

    /// The Home "Today" list.
    pub async fn today_list(
        &self,
        viewer: &MemberId,
        now: Timestamp,
    ) -> Result<TodayList, TaskError> {
        let today = self.list(viewer, Scope::Mine, Bucket::Today, now).await?;
        let requests = self
            .list(viewer, Scope::Mine, Bucket::Requests, now)
            .await?;
        let approvals = self.approvals(viewer).await?;
        let tz = self.inner.timezone;
        let finished: Vec<chrono::NaiveDate> = self
            .store()
            .tasks()
            .visible_to(viewer, &[])
            .await?
            .iter()
            .filter(|t| &t.assignee == viewer && t.state == TaskState::Done)
            .filter_map(|t| t.completed_at)
            .map(|c| c.with_timezone(&tz).date_naive())
            .collect();
        let t0 = self.today(now);
        let done_today = finished.iter().filter(|d| **d == t0).count();
        let days: BTreeSet<chrono::NaiveDate> = finished.into_iter().collect();
        let mut day = if days.contains(&t0) {
            Some(t0)
        } else {
            t0.pred_opt()
        };
        let mut streak = 0;
        while let Some(d) = day.filter(|d| days.contains(d)) {
            streak += 1;
            day = d.pred_opt();
        }
        Ok(TodayList {
            today,
            approvals,
            requests,
            done_today,
            streak_days: streak,
        })
    }

    /// A member makes a plain task (no plugin). `body` has the fields of
    /// `task-input.schema.json` except `source_ref` and `link`; `data_class`
    /// defaults to `personal`.
    pub async fn create_plain(
        &self,
        viewer: &MemberId,
        body: &Value,
        now: Timestamp,
    ) -> Result<Task, TaskError> {
        let mut input: Map<String, Value> = body
            .as_object()
            .cloned()
            .ok_or_else(|| invalid("a task must be a JSON object"))?;
        input.remove("link");
        input.insert(
            "source_ref".into(),
            Value::String(new_task_id(now)?.to_string()),
        );
        input
            .entry("data_class")
            .or_insert_with(|| json!("personal"));
        let owner = Subject::Member(viewer.clone());
        let src = Source {
            source: CORE_TASK_SOURCE,
            owner: &owner,
            actor: Some(viewer),
            max_class: DataClass::Sensitive,
        };
        Ok(self.upsert(&src, &Value::Object(input), now).await?.0)
    }

    /// Changes a plain task the viewer made: `title`, `due`, `recurrence`,
    /// `public_title` (a `null` clears the optional ones).
    pub async fn update_plain(
        &self,
        viewer: &MemberId,
        id: &str,
        patch: &Value,
        now: Timestamp,
    ) -> Result<Task, TaskError> {
        let (t, _) = self.visible(viewer, id).await?;
        self.require_creator(viewer, &t)?;
        let patch = patch
            .as_object()
            .ok_or_else(|| invalid("a change must be a JSON object"))?;
        let mut input = Map::new();
        input.insert("source_ref".into(), json!(t.source_ref));
        input.insert("title".into(), json!(t.title));
        input.insert("assignee".into(), json!(t.assignee));
        input.insert("data_class".into(), json!(t.data_class));
        input.insert("severity".into(), json!(t.severity));
        for (k, v) in [
            ("due", t.due.as_ref().map(|v| json!(v))),
            ("recurrence", t.recurrence.as_ref().map(|v| json!(v))),
            ("public_title", t.public_title.as_ref().map(|v| json!(v))),
            ("approver", t.approver.as_ref().map(|v| json!(v))),
        ] {
            if let Some(v) = v {
                input.insert(k.into(), v);
            }
        }
        for (k, v) in patch {
            if !matches!(k.as_str(), "title" | "due" | "recurrence" | "public_title") {
                return Err(invalid(format!("{k} cannot be changed")));
            }
            if v.is_null() && k != "title" {
                input.remove(k);
            } else {
                input.insert(k.clone(), v.clone());
            }
        }
        let src = Source {
            source: CORE_TASK_SOURCE,
            owner: &t.owner,
            actor: Some(viewer),
            max_class: DataClass::Sensitive,
        };
        Ok(self.upsert(&src, &Value::Object(input), now).await?.0)
    }

    /// Deletes a plain task the viewer made.
    pub async fn delete_plain(&self, viewer: &MemberId, id: &str) -> Result<(), TaskError> {
        let (t, _) = self.visible(viewer, id).await?;
        self.require_creator(viewer, &t)?;
        self.store().tasks().delete_series(&t.id).await?;
        self.emit("removed", &t).await;
        Ok(())
    }

    fn require_creator(&self, viewer: &MemberId, t: &Task) -> Result<(), TaskError> {
        if t.source == CORE_TASK_SOURCE && t.owner.as_str() == viewer.as_str() {
            Ok(())
        } else {
            Err(TaskError::Denied(
                "only the member who made a plain task changes it".into(),
            ))
        }
    }

    /// The assignee (or their guardian) marks an open task done.
    pub async fn complete(
        &self,
        viewer: &MemberId,
        id: &str,
        now: Timestamp,
    ) -> Result<Task, TaskError> {
        let (t, children) = self.visible(viewer, id).await?;
        if &t.assignee != viewer && !children.contains(&t.assignee) {
            return Err(TaskError::Denied(
                "only the assignee completes a task".into(),
            ));
        }
        if t.state != TaskState::Open {
            return Err(TaskError::WrongState);
        }
        self.finish(t, now).await
    }

    /// The approver confirms a task that is awaiting approval.
    pub async fn approve(
        &self,
        viewer: &MemberId,
        id: &str,
        now: Timestamp,
    ) -> Result<Task, TaskError> {
        let t = self.awaiting(viewer, id).await?;
        let done = self.mark_done(t, TaskState::AwaitingApproval, now).await?;
        self.emit("approved", &done).await;
        Ok(done)
    }

    /// The approver sends a task back to the assignee.
    pub async fn send_back(
        &self,
        viewer: &MemberId,
        id: &str,
        now: Timestamp,
    ) -> Result<Task, TaskError> {
        let mut t = self.awaiting(viewer, id).await?;
        t.state = TaskState::Open;
        t.completed_at = None;
        t.updated_at = now;
        if !self
            .store()
            .tasks()
            .save(&t, TaskState::AwaitingApproval)
            .await?
        {
            return Err(TaskError::WrongState);
        }
        self.emit("sent-back", &t).await;
        Ok(t)
    }

    async fn awaiting(&self, viewer: &MemberId, id: &str) -> Result<Task, TaskError> {
        let (t, _) = self.visible(viewer, id).await?;
        if t.approver.as_ref() != Some(viewer) {
            return Err(TaskError::Denied("only the approver does this".into()));
        }
        if t.state != TaskState::AwaitingApproval {
            return Err(TaskError::WrongState);
        }
        Ok(t)
    }

    /// The assignee accepts a request.
    pub async fn accept(
        &self,
        viewer: &MemberId,
        id: &str,
        now: Timestamp,
    ) -> Result<Task, TaskError> {
        self.answer(viewer, id, now, true).await
    }

    /// The assignee declines a request.
    pub async fn decline(
        &self,
        viewer: &MemberId,
        id: &str,
        now: Timestamp,
    ) -> Result<Task, TaskError> {
        self.answer(viewer, id, now, false).await
    }

    async fn answer(
        &self,
        viewer: &MemberId,
        id: &str,
        now: Timestamp,
        accept: bool,
    ) -> Result<Task, TaskError> {
        let (mut t, _) = self.visible(viewer, id).await?;
        if &t.assignee != viewer {
            return Err(TaskError::Denied(
                "only the assignee answers a request".into(),
            ));
        }
        if t.state != TaskState::Requested {
            return Err(TaskError::WrongState);
        }
        t.state = if accept {
            TaskState::Open
        } else {
            TaskState::Declined
        };
        t.updated_at = now;
        if !self.store().tasks().save(&t, TaskState::Requested).await? {
            return Err(TaskError::WrongState);
        }
        self.emit(if accept { "accepted" } else { "declined" }, &t)
            .await;
        Ok(t)
    }
}
