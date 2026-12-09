//! Consent levels owners set explicitly, and the audit log (WP-2.3;
//! DESIGN_SPEC section 5, ARCHITECTURE section 6).
//!
//! Storage only. Which level a viewer gets (defaults, the most specific
//! audience, the rules that cannot be overridden) is decided in `fa-server`
//! and nowhere else (CLAUDE.md rule 4).

use fa_core::{Audience, ConsentLevel, MemberId, PluginId, Subject, Timestamp};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteRow;
use sqlx::{FromRow, Row};

use crate::{StoreError, time};

/// How long audit entries are kept (ARCHITECTURE section 14: two years).
pub const AUDIT_KEEP_DAYS: i64 = 730;

/// Longest `detail` kept, in characters.
pub const MAX_AUDIT_DETAIL: usize = 200;

/// Most entries one [`Audit::for_subject`] call returns.
pub const MAX_AUDIT_PAGE: u32 = 200;

/// The text form of a level, as stored and as in the API.
#[must_use]
pub fn level_str(level: ConsentLevel) -> &'static str {
    match level {
        ConsentLevel::Private => "private",
        ConsentLevel::Summary => "summary",
        ConsentLevel::Full => "full",
    }
}

/// Parses the text form of a level.
#[must_use]
pub fn parse_level(text: &str) -> Option<ConsentLevel> {
    match text {
        "private" => Some(ConsentLevel::Private),
        "summary" => Some(ConsentLevel::Summary),
        "full" => Some(ConsentLevel::Full),
        _ => None,
    }
}

/// One explicit level an owner set for one plugin and audience.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The member or household whose data it is.
    pub owner: Subject,
    /// The plugin.
    pub plugin: PluginId,
    /// Who it is for.
    pub audience: Audience,
    /// How much they see.
    pub level: ConsentLevel,
    /// Who set it (the owner, a household adult or a guardian); `None` once
    /// that member is gone.
    pub set_by: Option<MemberId>,
    /// When.
    pub set_at: Timestamp,
}

impl<'r> FromRow<'r, SqliteRow> for Grant {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        let corrupt = |what| sqlx::Error::Decode(Box::new(StoreError::Corrupt(what)));
        let set_by: Option<String> = row.try_get("set_by")?;
        Ok(Self {
            owner: Subject::parse(row.try_get::<String, _>("owner")?)
                .map_err(|_| corrupt("consent.owner"))?,
            plugin: PluginId::parse(row.try_get::<String, _>("plugin")?)
                .map_err(|_| corrupt("consent.plugin"))?,
            audience: Audience::parse(row.try_get::<String, _>("audience")?)
                .map_err(|_| corrupt("consent.audience"))?,
            level: parse_level(&row.try_get::<String, _>("level")?)
                .ok_or_else(|| corrupt("consent.level"))?,
            set_by: set_by
                .map(MemberId::parse)
                .transpose()
                .map_err(|_| corrupt("consent.set_by"))?,
            set_at: time::from_db(&row.try_get::<String, _>("set_at")?, "consent.set_at")
                .map_err(|e| sqlx::Error::Decode(Box::new(e)))?,
        })
    }
}

/// Access to the `consent` table.
pub struct Consent<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Consent<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Sets (or replaces) the level for one owner, plugin and audience.
    /// [`StoreError::Invalid`] if the audience is the owner itself.
    pub async fn set(
        &self,
        owner: &Subject,
        plugin: &PluginId,
        audience: &Audience,
        level: ConsentLevel,
        by: &MemberId,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let audience = audience.to_string();
        if audience == owner.to_string() {
            return Err(StoreError::Invalid("an owner is not their own audience"));
        }
        sqlx::query(
            "INSERT INTO consent (owner, plugin, audience, level, set_by, set_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (owner, plugin, audience)
             DO UPDATE SET level = excluded.level, set_by = excluded.set_by, set_at = excluded.set_at",
        )
        .bind(owner.to_string())
        .bind(plugin.as_str())
        .bind(audience)
        .bind(level_str(level))
        .bind(by.as_str())
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            // `set_by` names a member that does not exist.
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => StoreError::Database(e),
        })?;
        Ok(())
    }

    /// Removes an explicit level, so the default applies again. Returns
    /// false if there was none.
    pub async fn clear(
        &self,
        owner: &Subject,
        plugin: &PluginId,
        audience: &Audience,
    ) -> Result<bool, StoreError> {
        let done =
            sqlx::query("DELETE FROM consent WHERE owner = ? AND plugin = ? AND audience = ?")
                .bind(owner.to_string())
                .bind(plugin.as_str())
                .bind(audience.to_string())
                .execute(self.pool)
                .await?;
        Ok(done.rows_affected() == 1)
    }

    /// The explicit levels `owner` set for `plugin`, ordered by audience.
    pub async fn for_plugin(
        &self,
        owner: &Subject,
        plugin: &PluginId,
    ) -> Result<Vec<Grant>, StoreError> {
        Ok(
            sqlx::query_as(
                "SELECT * FROM consent WHERE owner = ? AND plugin = ? ORDER BY audience",
            )
            .bind(owner.to_string())
            .bind(plugin.as_str())
            .fetch_all(self.pool)
            .await?,
        )
    }

    /// Every explicit level `owner` set, ordered by plugin and audience.
    pub async fn for_owner(&self, owner: &Subject) -> Result<Vec<Grant>, StoreError> {
        Ok(
            sqlx::query_as("SELECT * FROM consent WHERE owner = ? ORDER BY plugin, audience")
                .bind(owner.to_string())
                .fetch_all(self.pool)
                .await?,
        )
    }
}

/// What an audit entry records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    /// A Full view of someone else's data.
    View,
    /// An action on someone else's data (a guardian or a delegate).
    Act,
    /// Someone else opened an attachment.
    FileOpen,
    /// Someone else uploaded an attachment.
    FileUpload,
    /// Someone else deleted an attachment.
    FileDelete,
    /// The owner let a delegate act for them.
    DelegateGranted,
    /// The owner withdrew a delegate grant.
    DelegateWithdrawn,
    /// Sharing levels changed.
    SharingChanged,
}

impl AuditAction {
    /// Stored and API form.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Act => "act",
            Self::FileOpen => "file_open",
            Self::FileUpload => "file_upload",
            Self::FileDelete => "file_delete",
            Self::DelegateGranted => "delegate_granted",
            Self::DelegateWithdrawn => "delegate_withdrawn",
            Self::SharingChanged => "sharing_changed",
        }
    }
}

/// Why the actor was let in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditVia {
    /// The owner (or a household adult) made a change.
    Owner,
    /// A guardian of the child.
    Guardian,
    /// A delegate grant for this plugin.
    Delegate,
    /// A level the owner set.
    Grant,
    /// A default level (DESIGN_SPEC section 5).
    Default,
}

impl AuditVia {
    /// Stored and API form.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Guardian => "guardian",
            Self::Delegate => "delegate",
            Self::Grant => "grant",
            Self::Default => "default",
        }
    }
}

/// An entry to write.
#[derive(Debug, Clone)]
pub struct NewAuditEntry {
    /// Who acted; `None` for the system.
    pub actor: Option<MemberId>,
    /// What they did.
    pub action: AuditAction,
    /// Why they were let in.
    pub via: Option<AuditVia>,
    /// Whose data.
    pub subject: Subject,
    /// Which plugin, if any.
    pub plugin: Option<PluginId>,
    /// A view, action or audience name. Never record content: control
    /// characters are removed and it is cut at [`MAX_AUDIT_DETAIL`].
    pub detail: String,
}

/// A stored entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    /// Increasing id; also the paging cursor.
    pub id: i64,
    /// When.
    pub at: Timestamp,
    /// Who acted.
    pub actor: Option<MemberId>,
    /// What they did ([`AuditAction::as_str`]).
    pub action: String,
    /// Why they were let in ([`AuditVia::as_str`]).
    pub via: Option<String>,
    /// Whose data.
    pub subject: Subject,
    /// Which plugin.
    pub plugin: Option<String>,
    /// The detail.
    pub detail: String,
}

impl<'r> FromRow<'r, SqliteRow> for AuditEntry {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        let corrupt = |what| sqlx::Error::Decode(Box::new(StoreError::Corrupt(what)));
        let actor: Option<String> = row.try_get("actor")?;
        Ok(Self {
            id: row.try_get("id")?,
            at: time::from_db(&row.try_get::<String, _>("at")?, "audit.at")
                .map_err(|e| sqlx::Error::Decode(Box::new(e)))?,
            actor: actor
                .map(MemberId::parse)
                .transpose()
                .map_err(|_| corrupt("audit.actor"))?,
            action: row.try_get("action")?,
            via: row.try_get("via")?,
            subject: Subject::parse(row.try_get::<String, _>("subject")?)
                .map_err(|_| corrupt("audit.subject"))?,
            plugin: row.try_get("plugin")?,
            detail: row.try_get("detail")?,
        })
    }
}

fn clean_detail(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_AUDIT_DETAIL)
        .collect()
}

/// Access to the `audit` table.
pub struct Audit<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Audit<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Writes one entry and returns its id.
    pub async fn record(&self, entry: &NewAuditEntry, now: Timestamp) -> Result<i64, StoreError> {
        let done = sqlx::query(
            "INSERT INTO audit (at, actor, action, via, subject, plugin, detail)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(time::to_db(&now))
        .bind(entry.actor.as_ref().map(MemberId::as_str))
        .bind(entry.action.as_str())
        .bind(entry.via.map(AuditVia::as_str))
        .bind(entry.subject.to_string())
        .bind(entry.plugin.as_ref().map(PluginId::as_str))
        .bind(clean_detail(&entry.detail))
        .execute(self.pool)
        .await?;
        Ok(done.last_insert_rowid())
    }

    /// Entries about `subject`, newest first, with ids below `before` when
    /// given; at most `limit` (capped at [`MAX_AUDIT_PAGE`]).
    pub async fn for_subject(
        &self,
        subject: &Subject,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<AuditEntry>, StoreError> {
        Ok(sqlx::query_as(
            "SELECT * FROM audit WHERE subject = ? AND id < ? ORDER BY id DESC LIMIT ?",
        )
        .bind(subject.to_string())
        .bind(before.unwrap_or(i64::MAX))
        .bind(i64::from(limit.clamp(1, MAX_AUDIT_PAGE)))
        .fetch_all(self.pool)
        .await?)
    }

    /// Deletes entries older than [`AUDIT_KEEP_DAYS`] before `now`. Returns
    /// how many went.
    pub async fn prune(&self, now: Timestamp) -> Result<u64, StoreError> {
        let cutoff = now - chrono::Duration::days(AUDIT_KEEP_DAYS);
        let done = sqlx::query("DELETE FROM audit WHERE at < ?")
            .bind(time::to_db(&cutoff))
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use fa_core::{Group, HouseholdId, Mode, Role};

    use super::*;
    use crate::{MasterKey, NewMember, Store};

    fn at(text: &str) -> Timestamp {
        chrono::DateTime::parse_from_rfc3339(text).unwrap()
    }

    fn m(id: &str) -> MemberId {
        MemberId::parse(id).unwrap()
    }

    fn s(id: &str) -> Subject {
        Subject::parse(id).unwrap()
    }

    fn p(id: &str) -> PluginId {
        PluginId::parse(id).unwrap()
    }

    async fn store() -> Store {
        let store = Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
            .await
            .unwrap();
        for id in ["m_mom", "m_dad", "m_gran"] {
            store
                .members()
                .insert(
                    NewMember {
                        id: m(id),
                        name: id.into(),
                        role: Role::Adult,
                        mode: Mode::Standard,
                        birth_year: None,
                        email: None,
                    },
                    at("2027-01-01T00:00:00Z"),
                )
                .await
                .unwrap();
        }
        store
            .households()
            .insert(
                &HouseholdId::parse("h_home").unwrap(),
                "Home",
                at("2027-01-01T00:00:00Z"),
            )
            .await
            .unwrap();
        store
    }

    #[test]
    fn level_text_round_trips() {
        for level in [
            ConsentLevel::Private,
            ConsentLevel::Summary,
            ConsentLevel::Full,
        ] {
            assert_eq!(parse_level(level_str(level)), Some(level));
        }
        assert_eq!(parse_level("default"), None);
    }

    #[tokio::test]
    async fn set_replace_list_and_clear() {
        let store = store().await;
        let c = store.consent();
        let now = at("2027-01-02T00:00:00Z");
        let mom = s("m_mom");
        let dad = Audience::Member(m("m_dad"));
        c.set(
            &mom,
            &p("health"),
            &dad,
            ConsentLevel::Summary,
            &m("m_mom"),
            now,
        )
        .await
        .unwrap();
        c.set(
            &mom,
            &p("health"),
            &Audience::Group(Group::Grandparents),
            ConsentLevel::Private,
            &m("m_mom"),
            now,
        )
        .await
        .unwrap();
        // Setting again replaces.
        c.set(
            &mom,
            &p("health"),
            &dad,
            ConsentLevel::Full,
            &m("m_mom"),
            now,
        )
        .await
        .unwrap();
        let rows = c.for_plugin(&mom, &p("health")).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].audience.to_string(), "grandparents");
        assert_eq!(rows[1].audience, dad);
        assert_eq!(rows[1].level, ConsentLevel::Full);
        assert_eq!(rows[1].set_by, Some(m("m_mom")));
        assert!(c.for_plugin(&mom, &p("other")).await.unwrap().is_empty());
        assert_eq!(c.for_owner(&mom).await.unwrap().len(), 2);
        assert!(c.clear(&mom, &p("health"), &dad).await.unwrap());
        assert!(!c.clear(&mom, &p("health"), &dad).await.unwrap());
        assert_eq!(c.for_plugin(&mom, &p("health")).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn owner_is_not_its_own_audience_and_household_owners_work() {
        let store = store().await;
        let c = store.consent();
        let now = at("2027-01-02T00:00:00Z");
        let err = c
            .set(
                &s("m_mom"),
                &p("x"),
                &Audience::Member(m("m_mom")),
                ConsentLevel::Full,
                &m("m_mom"),
                now,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)));
        c.set(
            &s("h_home"),
            &p("home"),
            &Audience::Everyone,
            ConsentLevel::Summary,
            &m("m_mom"),
            now,
        )
        .await
        .unwrap();
        assert_eq!(c.for_owner(&s("h_home")).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn grants_go_with_their_owner_or_audience() {
        let store = store().await;
        let c = store.consent();
        let now = at("2027-01-02T00:00:00Z");
        c.set(
            &s("m_mom"),
            &p("x"),
            &Audience::Member(m("m_gran")),
            ConsentLevel::Full,
            &m("m_mom"),
            now,
        )
        .await
        .unwrap();
        c.set(
            &s("m_gran"),
            &p("x"),
            &Audience::Everyone,
            ConsentLevel::Full,
            &m("m_gran"),
            now,
        )
        .await
        .unwrap();
        store
            .audit()
            .record(
                &NewAuditEntry {
                    actor: Some(m("m_mom")),
                    action: AuditAction::View,
                    via: Some(AuditVia::Grant),
                    subject: s("m_gran"),
                    plugin: Some(p("x")),
                    detail: "home".into(),
                },
                now,
            )
            .await
            .unwrap();
        assert!(store.members().delete(&m("m_gran")).await.unwrap());
        assert!(c.for_owner(&s("m_mom")).await.unwrap().is_empty());
        assert!(c.for_owner(&s("m_gran")).await.unwrap().is_empty());
        // The audit log outlives the member (DECISIONS 820).
        assert_eq!(
            store
                .audit()
                .for_subject(&s("m_gran"), None, 10)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn audit_pages_newest_first_cleans_detail_and_prunes() {
        let store = store().await;
        let a = store.audit();
        let subject = s("m_mom");
        for (i, when) in [
            "2024-12-01T00:00:00Z",
            "2026-06-01T00:00:00Z",
            "2027-01-01T00:00:00Z",
        ]
        .iter()
        .enumerate()
        {
            a.record(
                &NewAuditEntry {
                    actor: Some(m("m_dad")),
                    action: AuditAction::View,
                    via: Some(AuditVia::Grant),
                    subject: subject.clone(),
                    plugin: Some(p("health")),
                    detail: format!("home\n{i}{}", "x".repeat(300)),
                },
                at(when),
            )
            .await
            .unwrap();
        }
        a.record(
            &NewAuditEntry {
                actor: None,
                action: AuditAction::SharingChanged,
                via: None,
                subject: s("m_dad"),
                plugin: None,
                detail: String::new(),
            },
            at("2027-01-01T00:00:00Z"),
        )
        .await
        .unwrap();
        let all = a.for_subject(&subject, None, 50).await.unwrap();
        assert_eq!(all.len(), 3);
        assert!(all[0].id > all[1].id);
        assert_eq!(all[0].detail.chars().count(), MAX_AUDIT_DETAIL);
        assert!(all[0].detail.starts_with("home 2"));
        assert_eq!(all[0].action, "view");
        assert_eq!(all[0].via.as_deref(), Some("grant"));
        let page = a.for_subject(&subject, Some(all[0].id), 1).await.unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].id, all[1].id);
        // Two years: the 2024 entry goes, the 2026 one stays.
        assert_eq!(a.prune(at("2027-01-02T00:00:00Z")).await.unwrap(), 1);
        assert_eq!(a.for_subject(&subject, None, 50).await.unwrap().len(), 2);
    }
}
