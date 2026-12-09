//! Task rows (WP-2.5). `fa-bus` owns the rules (who may be assigned what,
//! recurrence, approval); this module keeps the rows, seals sensitive titles
//! and makes each state change one conditional statement.
//!
//! A sensitive task's title is sealed with a key used only for tasks, bound to
//! the task's id and owner, and `title` stays NULL (migration 0008 checks it).

use fa_core::{DataClass, MemberId, Subject, TaskId, Timestamp};
use serde_json::Value;
use sqlx::SqlitePool;
use zeroize::Zeroizing;

use crate::crypto::FieldCipher;
use crate::filter::{Fields, Filter};
use crate::members::conflict;
use crate::{StoreError, time};

/// Where a task is (DATA_FORMATS section 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    /// Waiting for the assignee to accept or decline.
    Requested,
    /// To do.
    Open,
    /// Done by the assignee, waiting for the approver.
    AwaitingApproval,
    /// Finished.
    Done,
    /// The assignee declined the request.
    Declined,
}

impl TaskState {
    /// The stored and API name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Open => "open",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Done => "done",
            Self::Declined => "declined",
        }
    }

    fn parse(s: &str) -> Result<Self, StoreError> {
        Ok(match s {
            "requested" => Self::Requested,
            "open" => Self::Open,
            "awaiting_approval" => Self::AwaitingApproval,
            "done" => Self::Done,
            "declined" => Self::Declined,
            _ => return Err(StoreError::Corrupt("tasks.state")),
        })
    }
}

/// A task as the core sees it: the title is the real one (opened if sealed).
#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    /// `tsk_...`.
    pub id: TaskId,
    /// Whose data it is: the subject the plugin ran for, or the member who made a plain task.
    pub owner: Subject,
    /// The plugin id, or `core` for a plain task.
    pub source: String,
    /// Identifies the task within its source (for a plain task, its id).
    pub source_ref: String,
    /// 1 for the first; a recurring task adds one per completion.
    pub occurrence: u32,
    /// Who has to do it.
    pub assignee: MemberId,
    /// Who asked, for a request.
    pub requester: Option<MemberId>,
    /// Who confirms it is done.
    pub approver: Option<MemberId>,
    /// The real title. Sensitive: kept sealed.
    pub title: String,
    /// The only title that leaves the server for a sensitive task.
    pub public_title: Option<String>,
    /// The task's data class.
    pub data_class: DataClass,
    /// `info`, `action_needed` or `urgent`.
    pub severity: String,
    /// A date or a timestamp with offset, as given.
    pub due: Option<String>,
    /// The first occurrence's due, so month-end rules do not drift.
    pub anchor_due: Option<String>,
    /// `daily`, `weekly`, `monthly`, `yearly` or `every:<n><d|w|m|y>`.
    pub recurrence: Option<String>,
    /// A plugin view this leads to.
    pub link: Option<Value>,
    /// Where it is.
    pub state: TaskState,
    /// Google Calendar event id (M3).
    pub external_calendar_id: Option<String>,
    /// When the due reminder went out.
    pub reminded_at: Option<Timestamp>,
    /// When it was completed.
    pub completed_at: Option<Timestamp>,
    /// Created.
    pub created_at: Timestamp,
    /// Last changed.
    pub updated_at: Timestamp,
}

impl Task {
    /// The task as `task.schema.json` describes it, which is also what
    /// `tasks.list` filters look at.
    #[must_use]
    pub fn schema_json(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "source": self.source,
            "source_ref": self.source_ref,
            "assignee": self.assignee,
            "title": self.title,
            "due": self.due,
            "recurrence": self.recurrence,
            "severity": self.severity,
            "data_class": self.data_class,
            "public_title": self.public_title,
            "approver": self.approver,
            "state": self.state.as_str(),
            "link": self.link,
        })
    }
}

struct Row(Task, Value);

impl Fields for Row {
    fn special(&self, name: &str) -> Option<Value> {
        match name {
            "id" => Some(Value::String(self.0.id.to_string())),
            "created_at" => Some(Value::String(time::to_db(&self.0.created_at))),
            "updated_at" => Some(Value::String(time::to_db(&self.0.updated_at))),
            _ => None,
        }
    }
    fn body(&self) -> &Value {
        &self.1
    }
}

#[derive(sqlx::FromRow)]
struct Raw {
    id: String,
    owner: String,
    source: String,
    source_ref: String,
    occurrence: i64,
    assignee: String,
    requester: Option<String>,
    approver: Option<String>,
    title: Option<String>,
    title_sealed: Option<Vec<u8>>,
    public_title: Option<String>,
    data_class: String,
    severity: String,
    due: Option<String>,
    anchor_due: Option<String>,
    recurrence: Option<String>,
    link: Option<String>,
    state: String,
    external_calendar_id: Option<String>,
    reminded_at: Option<String>,
    completed_at: Option<String>,
    created_at: String,
    updated_at: String,
}

const COLUMNS: &str = "id, owner, source, source_ref, occurrence, assignee, requester, approver, \
    title, title_sealed, public_title, data_class, severity, due, anchor_due, recurrence, link, \
    state, external_calendar_id, reminded_at, completed_at, created_at, updated_at";

/// A task counts only while its source is core or its plugin is on for the
/// task's owner (CLAUDE.md rule 8). Stored data stays; it is just not shown.
const SOURCE_ON: &str = "(tasks.source = 'core' OR EXISTS (SELECT 1 FROM plugin_enablement e \
     WHERE e.plugin = tasks.source AND e.subject = tasks.owner))";

pub(crate) fn aad(id: &str, owner: &str) -> Vec<u8> {
    format!("task\0{id}\0{owner}").into_bytes()
}

fn class_name(c: DataClass) -> &'static str {
    match c {
        DataClass::Public => "public",
        DataClass::Personal => "personal",
        DataClass::Sensitive => "sensitive",
    }
}

/// Access to the `tasks` table.
pub struct Tasks<'a> {
    pool: &'a SqlitePool,
    cipher: &'a FieldCipher,
}

impl<'a> Tasks<'a> {
    pub(crate) fn new(pool: &'a SqlitePool, cipher: &'a FieldCipher) -> Self {
        Self { pool, cipher }
    }

    fn decode(&self, raw: Raw) -> Result<Task, StoreError> {
        let corrupt = StoreError::Corrupt;
        let data_class = match raw.data_class.as_str() {
            "public" => DataClass::Public,
            "personal" => DataClass::Personal,
            "sensitive" => DataClass::Sensitive,
            _ => return Err(corrupt("tasks.data_class")),
        };
        let title = match (raw.title, raw.title_sealed) {
            (Some(t), None) => t,
            (None, Some(sealed)) => {
                let plain: Zeroizing<Vec<u8>> =
                    self.cipher.open(&sealed, &aad(&raw.id, &raw.owner))?;
                String::from_utf8(plain.to_vec()).map_err(|_| corrupt("tasks.title"))?
            }
            _ => return Err(corrupt("tasks.title")),
        };
        let member = |s: String| MemberId::parse(s).map_err(|_| corrupt("tasks member id"));
        let opt_time = |t: Option<String>, c| t.map(|t| time::from_db(&t, c)).transpose();
        Ok(Task {
            id: TaskId::parse(raw.id).map_err(|_| corrupt("tasks.id"))?,
            owner: Subject::parse(raw.owner).map_err(|_| corrupt("tasks.owner"))?,
            source: raw.source,
            source_ref: raw.source_ref,
            occurrence: u32::try_from(raw.occurrence).map_err(|_| corrupt("tasks.occurrence"))?,
            assignee: member(raw.assignee)?,
            requester: raw.requester.map(member).transpose()?,
            approver: raw.approver.map(member).transpose()?,
            title,
            public_title: raw.public_title,
            data_class,
            severity: raw.severity,
            due: raw.due,
            anchor_due: raw.anchor_due,
            recurrence: raw.recurrence,
            link: raw
                .link
                .map(|l| serde_json::from_str(&l).map_err(|_| corrupt("tasks.link")))
                .transpose()?,
            state: TaskState::parse(&raw.state)?,
            external_calendar_id: raw.external_calendar_id,
            reminded_at: opt_time(raw.reminded_at, "tasks.reminded_at")?,
            completed_at: opt_time(raw.completed_at, "tasks.completed_at")?,
            created_at: time::from_db(&raw.created_at, "tasks.created_at")?,
            updated_at: time::from_db(&raw.updated_at, "tasks.updated_at")?,
        })
    }

    /// (`title`, `title_sealed`) as stored.
    fn seal(&self, t: &Task) -> Result<(Option<String>, Option<Vec<u8>>), StoreError> {
        if t.data_class.is_sensitive() {
            let sealed = self
                .cipher
                .seal(t.title.as_bytes(), &aad(t.id.as_str(), t.owner.as_str()))?;
            Ok((None, Some(sealed)))
        } else {
            Ok((Some(t.title.clone()), None))
        }
    }

    /// Adds a task. [`StoreError::Conflict`] if its (source, owner, ref,
    /// occurrence) exists; [`StoreError::NotFound`] if a member id is unknown.
    pub async fn insert(&self, t: &Task) -> Result<(), StoreError> {
        let (title, sealed) = self.seal(t)?;
        sqlx::query(
            "INSERT INTO tasks (id, owner, source, source_ref, occurrence, assignee, requester, approver, \
             title, title_sealed, public_title, data_class, severity, due, anchor_due, recurrence, link, \
             state, external_calendar_id, reminded_at, completed_at, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(t.id.as_str())
        .bind(t.owner.as_str())
        .bind(&t.source)
        .bind(&t.source_ref)
        .bind(i64::from(t.occurrence))
        .bind(t.assignee.as_str())
        .bind(t.requester.as_ref().map(MemberId::as_str))
        .bind(t.approver.as_ref().map(MemberId::as_str))
        .bind(title)
        .bind(sealed)
        .bind(&t.public_title)
        .bind(class_name(t.data_class))
        .bind(&t.severity)
        .bind(&t.due)
        .bind(&t.anchor_due)
        .bind(&t.recurrence)
        .bind(t.link.as_ref().map(Value::to_string))
        .bind(t.state.as_str())
        .bind(&t.external_calendar_id)
        .bind(t.reminded_at.as_ref().map(time::to_db))
        .bind(t.completed_at.as_ref().map(time::to_db))
        .bind(time::to_db(&t.created_at))
        .bind(time::to_db(&t.updated_at))
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => conflict("task")(e),
        })?;
        Ok(())
    }

    /// Writes every changeable field of `t`, but only if the stored state is
    /// still `expected` (so two people acting at once cannot both win).
    /// Returns whether it was written.
    pub async fn save(&self, t: &Task, expected: TaskState) -> Result<bool, StoreError> {
        let (title, sealed) = self.seal(t)?;
        let done = sqlx::query(
            "UPDATE tasks SET assignee = ?, requester = ?, approver = ?, title = ?, title_sealed = ?, \
             public_title = ?, data_class = ?, severity = ?, due = ?, anchor_due = ?, recurrence = ?, \
             link = ?, state = ?, external_calendar_id = ?, reminded_at = ?, completed_at = ?, updated_at = ? \
             WHERE id = ? AND state = ?",
        )
        .bind(t.assignee.as_str())
        .bind(t.requester.as_ref().map(MemberId::as_str))
        .bind(t.approver.as_ref().map(MemberId::as_str))
        .bind(title)
        .bind(sealed)
        .bind(&t.public_title)
        .bind(class_name(t.data_class))
        .bind(&t.severity)
        .bind(&t.due)
        .bind(&t.anchor_due)
        .bind(&t.recurrence)
        .bind(t.link.as_ref().map(Value::to_string))
        .bind(t.state.as_str())
        .bind(&t.external_calendar_id)
        .bind(t.reminded_at.as_ref().map(time::to_db))
        .bind(t.completed_at.as_ref().map(time::to_db))
        .bind(time::to_db(&t.updated_at))
        .bind(t.id.as_str())
        .bind(expected.as_str())
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => StoreError::Database(e),
        })?;
        Ok(done.rows_affected() == 1)
    }

    async fn fetch(&self, sql: &str, binds: &[&str]) -> Result<Vec<Task>, StoreError> {
        let mut q = sqlx::query_as::<_, Raw>(sqlx::AssertSqlSafe(sql.to_owned()));
        for b in binds {
            q = q.bind((*b).to_owned());
        }
        q.fetch_all(self.pool)
            .await?
            .into_iter()
            .map(|r| self.decode(r))
            .collect()
    }

    /// One task by id.
    pub async fn get(&self, id: &TaskId) -> Result<Option<Task>, StoreError> {
        let sql = format!("SELECT {COLUMNS} FROM tasks WHERE id = ? AND {SOURCE_ON}");
        Ok(self.fetch(&sql, &[id.as_str()]).await?.pop())
    }

    /// The newest occurrence of a source's task for an owner.
    pub async fn latest(
        &self,
        source: &str,
        owner: &Subject,
        source_ref: &str,
    ) -> Result<Option<Task>, StoreError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM tasks WHERE source = ? AND owner = ? AND source_ref = ? \
             ORDER BY occurrence DESC LIMIT 1"
        );
        Ok(self
            .fetch(&sql, &[source, owner.as_str(), source_ref])
            .await?
            .pop())
    }

    /// Every occurrence of every task a source has for an owner, matching
    /// `filter` (fields as in `task.schema.json`), ordered and limited by it.
    pub async fn query_source(
        &self,
        source: &str,
        owner: &Subject,
        filter: &Filter,
    ) -> Result<Vec<Task>, StoreError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM tasks WHERE source = ? AND owner = ? ORDER BY created_at, id"
        );
        let mut rows: Vec<Row> = self
            .fetch(&sql, &[source, owner.as_str()])
            .await?
            .into_iter()
            .map(|t| {
                let json = t.schema_json();
                Row(t, json)
            })
            .filter(|r| filter.matches(r))
            .collect();
        filter.finish(&mut rows);
        Ok(rows.into_iter().map(|r| r.0).collect())
    }

    /// Tasks `member` may see: assigned to them or to one of `children`,
    /// naming them as approver, or plain tasks they made.
    pub async fn visible_to(
        &self,
        member: &MemberId,
        children: &[MemberId],
    ) -> Result<Vec<Task>, StoreError> {
        let marks = std::iter::repeat_n("?", children.len() + 1)
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT {COLUMNS} FROM tasks WHERE (assignee IN ({marks}) OR approver = ? \
             OR (source = 'core' AND owner = ?)) AND {SOURCE_ON} ORDER BY created_at, id"
        );
        let mut binds: Vec<&str> = vec![member.as_str()];
        binds.extend(children.iter().map(MemberId::as_str));
        binds.push(member.as_str());
        binds.push(member.as_str());
        self.fetch(&sql, &binds).await
    }

    /// Tasks assigned to `member` that Google sync may mirror: open or
    /// awaiting approval with a due, or done since `done_since` (so a
    /// mirrored copy can be marked finished). Tasks of a disabled plugin are
    /// left out (DECISIONS 226).
    pub async fn for_google_sync(
        &self,
        member: &MemberId,
        done_since: Timestamp,
    ) -> Result<Vec<Task>, StoreError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM tasks WHERE assignee = ? AND due IS NOT NULL AND {SOURCE_ON} \
             AND (state IN ('open', 'awaiting_approval') \
                  OR (state = 'done' AND completed_at >= ?)) ORDER BY due, id"
        );
        self.fetch(&sql, &[member.as_str(), &time::to_db(&done_since)])
            .await
    }

    /// Open tasks with a due time that have not been reminded yet.
    pub async fn unreminded(&self) -> Result<Vec<Task>, StoreError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM tasks WHERE state = 'open' AND reminded_at IS NULL \
             AND due IS NOT NULL AND {SOURCE_ON} ORDER BY due, id"
        );
        self.fetch(&sql, &[]).await
    }

    /// Records that the due reminder went out.
    pub async fn mark_reminded(&self, id: &TaskId, now: Timestamp) -> Result<(), StoreError> {
        sqlx::query("UPDATE tasks SET reminded_at = ? WHERE id = ?")
            .bind(time::to_db(&now))
            .bind(id.as_str())
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Deletes every occurrence of the task `id` belongs to. Returns whether any existed.
    pub async fn delete_series(&self, id: &TaskId) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "DELETE FROM tasks WHERE (source, owner, source_ref) = \
             (SELECT source, owner, source_ref FROM tasks WHERE id = ?)",
        )
        .bind(id.as_str())
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// The raw `title` and `title_sealed` columns, to check what is on disk.
    pub async fn stored_title(
        &self,
        id: &TaskId,
    ) -> Result<Option<(Option<String>, Option<Vec<u8>>)>, StoreError> {
        Ok(
            sqlx::query_as("SELECT title, title_sealed FROM tasks WHERE id = ?")
                .bind(id.as_str())
                .fetch_optional(self.pool)
                .await?,
        )
    }
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use fa_core::{Mode, Role};

    use super::*;
    use crate::{MasterKey, NewMember, Store};

    fn now() -> Timestamp {
        DateTime::parse_from_rfc3339("2027-01-04T10:00:00Z").unwrap()
    }

    fn task(id: &str, class: DataClass) -> Task {
        Task {
            id: TaskId::parse(id).unwrap(),
            owner: Subject::parse("m_a").unwrap(),
            source: "core".into(),
            source_ref: id.into(),
            occurrence: 1,
            assignee: MemberId::parse("m_a").unwrap(),
            requester: None,
            approver: None,
            title: "Secret title".into(),
            public_title: None,
            data_class: class,
            severity: "info".into(),
            due: None,
            anchor_due: None,
            recurrence: None,
            link: None,
            state: TaskState::Open,
            external_calendar_id: None,
            reminded_at: None,
            completed_at: None,
            created_at: now(),
            updated_at: now(),
        }
    }

    async fn store() -> Store {
        let store = Store::open_in_memory(&MasterKey::from_bytes([2; 32]))
            .await
            .unwrap();
        let member = NewMember {
            id: MemberId::parse("m_a").unwrap(),
            name: "A".into(),
            role: Role::Adult,
            mode: Mode::Standard,
            birth_year: None,
            email: None,
        };
        store.members().insert(member, now()).await.unwrap();
        store
    }

    #[tokio::test]
    async fn sensitive_titles_are_sealed_and_bound_to_their_row() {
        let store = store().await;
        let a = task("tsk_a", DataClass::Sensitive);
        let b = task("tsk_b", DataClass::Sensitive);
        store.tasks().insert(&a).await.unwrap();
        store.tasks().insert(&b).await.unwrap();
        let (plain, sealed) = store.tasks().stored_title(&a.id).await.unwrap().unwrap();
        assert!(plain.is_none());
        assert!(!String::from_utf8_lossy(&sealed.unwrap()).contains("Secret"));
        let opened = store.tasks().get(&a.id).await.unwrap().unwrap();
        assert_eq!(opened.title, "Secret title");
        // Moved to another row, the ciphertext no longer opens.
        sqlx::query(
            "UPDATE tasks SET title_sealed = (SELECT title_sealed FROM tasks WHERE id = 'tsk_a') WHERE id = 'tsk_b'",
        )
        .execute(store.pool())
        .await
        .unwrap();
        assert!(store.tasks().get(&b.id).await.is_err());
        // The database refuses a sensitive row with a clear title.
        let bad = sqlx::query(
            "INSERT INTO tasks (id, owner, source, source_ref, assignee, title, data_class, state, created_at, updated_at) \
             VALUES ('tsk_d', 'm_a', 'core', 'd', 'm_a', 'clear', 'sensitive', 'open', 'x', 'x')",
        )
        .execute(store.pool())
        .await;
        assert!(bad.is_err());
    }

    #[tokio::test]
    async fn save_is_conditional_on_the_state() {
        let store = store().await;
        let mut t = task("tsk_a", DataClass::Personal);
        store.tasks().insert(&t).await.unwrap();
        t.state = TaskState::Done;
        assert!(store.tasks().save(&t, TaskState::Open).await.unwrap());
        // A second writer that still thinks it is open loses.
        assert!(!store.tasks().save(&t, TaskState::Open).await.unwrap());
        assert!(store.tasks().insert(&t).await.is_err());
    }

    #[tokio::test]
    async fn a_plugins_tasks_follow_its_switch() {
        use fa_core::PluginId;
        let store = store().await;
        let plugin = PluginId::parse("chores").unwrap();
        let me = MemberId::parse("m_a").unwrap();
        let owner = Subject::parse("m_a").unwrap();
        let mut t = task("tsk_p", DataClass::Personal);
        t.source = "chores".into();
        t.due = Some("2027-01-04".into());
        store.tasks().insert(&t).await.unwrap();
        let core = task("tsk_c", DataClass::Personal);
        store.tasks().insert(&core).await.unwrap();
        let ids = |v: Vec<Task>| v.into_iter().map(|t| t.id.to_string()).collect::<Vec<_>>();

        // Off: hidden everywhere and never reminded; core tasks unaffected.
        assert!(store.tasks().get(&t.id).await.unwrap().is_none());
        assert_eq!(
            ids(store.tasks().visible_to(&me, &[]).await.unwrap()),
            ["tsk_c"]
        );
        assert!(store.tasks().unreminded().await.unwrap().is_empty());

        let en = store.enablement();
        en.make_available(&plugin, &me, now()).await.unwrap();
        en.enable(&plugin, &owner, &me, now()).await.unwrap();
        assert!(store.tasks().get(&t.id).await.unwrap().is_some());
        assert_eq!(store.tasks().visible_to(&me, &[]).await.unwrap().len(), 2);
        assert_eq!(ids(store.tasks().unreminded().await.unwrap()), ["tsk_p"]);

        // Off and delete: the rows go; core tasks stay.
        en.disable(&plugin, &owner).await.unwrap();
        assert!(store.tasks().get(&t.id).await.unwrap().is_none());
        en.erase(&plugin, &owner).await.unwrap();
        en.enable(&plugin, &owner, &me, now()).await.unwrap();
        assert!(store.tasks().get(&t.id).await.unwrap().is_none());
        assert_eq!(
            ids(store.tasks().visible_to(&me, &[]).await.unwrap()),
            ["tsk_c"]
        );
    }
}
