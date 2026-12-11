//! Which plugins are available to the family and on for which subject
//! (WP-2.2; DESIGN_SPEC section 4).
//!
//! This is storage only. Who may change what, and whether a plugin may be on
//! for a subject at all (audience, scope, children and money), is decided in
//! `fa-server` (CLAUDE.md rule 4). The one rule kept here is structural: a
//! plugin can only be turned on while it is available, and making it
//! unavailable turns it off everywhere.

use fa_core::{MemberId, PluginId, Subject, Timestamp};
use sqlx::SqlitePool;

use crate::files::Vault;
use crate::{StoreError, time};

/// What [`Enablement::erase`] removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Erased {
    /// Records deleted.
    pub records: u64,
    /// Attachments deleted.
    pub files: u64,
}

/// Availability and per-subject switches.
pub struct Enablement<'a> {
    pool: &'a SqlitePool,
    vault: &'a Vault,
}

impl<'a> Enablement<'a> {
    pub(crate) fn new(pool: &'a SqlitePool, vault: &'a Vault) -> Self {
        Self { pool, vault }
    }

    /// Makes `plugin` available to the family. Returns false if it already was.
    pub async fn make_available(
        &self,
        plugin: &PluginId,
        by: &MemberId,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "INSERT OR IGNORE INTO plugin_availability (plugin, made_by, made_at) VALUES (?, ?, ?)",
        )
        .bind(plugin.as_str())
        .bind(by.as_str())
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Withdraws `plugin` and turns it off for every subject. Returns the
    /// subjects it was on for. Stored data is kept.
    pub async fn make_unavailable(&self, plugin: &PluginId) -> Result<Vec<Subject>, StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT subject FROM plugin_enablement WHERE plugin = ? ORDER BY subject",
        )
        .bind(plugin.as_str())
        .fetch_all(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM plugin_enablement WHERE plugin = ?")
            .bind(plugin.as_str())
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM plugin_availability WHERE plugin = ?")
            .bind(plugin.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        parse_subjects(rows)
    }

    /// Is `plugin` available to the family?
    pub async fn is_available(&self, plugin: &PluginId) -> Result<bool, StoreError> {
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM plugin_availability WHERE plugin = ?")
                .bind(plugin.as_str())
                .fetch_optional(self.pool)
                .await?;
        Ok(row.is_some())
    }

    /// Every available plugin, ordered by id.
    pub async fn available(&self) -> Result<Vec<PluginId>, StoreError> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT plugin FROM plugin_availability ORDER BY plugin")
                .fetch_all(self.pool)
                .await?;
        rows.into_iter()
            .map(|(p,)| PluginId::parse(p).map_err(|_| StoreError::Corrupt("plugin id")))
            .collect()
    }

    /// Turns `plugin` on for `subject`. Returns false if it was already on or
    /// is not available (nothing is written then).
    pub async fn enable(
        &self,
        plugin: &PluginId,
        subject: &Subject,
        by: &MemberId,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "INSERT OR IGNORE INTO plugin_enablement (plugin, subject, enabled_by, enabled_at)
             SELECT plugin, ?, ?, ? FROM plugin_availability WHERE plugin = ?",
        )
        .bind(subject.as_str())
        .bind(by.as_str())
        .bind(time::to_db(&now))
        .bind(plugin.as_str())
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Turns `plugin` off for `subject`; data is untouched. Returns false if
    /// it was not on.
    pub async fn disable(&self, plugin: &PluginId, subject: &Subject) -> Result<bool, StoreError> {
        let done = sqlx::query("DELETE FROM plugin_enablement WHERE plugin = ? AND subject = ?")
            .bind(plugin.as_str())
            .bind(subject.as_str())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Is a switch on for this plugin and subject? This is only the stored
    /// switch; `fa-server` adds eligibility (its `enablement::is_on`).
    pub async fn is_enabled(
        &self,
        plugin: &PluginId,
        subject: &Subject,
    ) -> Result<bool, StoreError> {
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM plugin_enablement WHERE plugin = ? AND subject = ?")
                .bind(plugin.as_str())
                .bind(subject.as_str())
                .fetch_optional(self.pool)
                .await?;
        Ok(row.is_some())
    }

    /// The plugins switched on for `subject`, ordered by id.
    pub async fn enabled_for(&self, subject: &Subject) -> Result<Vec<PluginId>, StoreError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT plugin FROM plugin_enablement WHERE subject = ? ORDER BY plugin",
        )
        .bind(subject.as_str())
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|(p,)| PluginId::parse(p).map_err(|_| StoreError::Corrupt("plugin id")))
            .collect()
    }

    /// The subjects `plugin` is switched on for, ordered by id.
    pub async fn subjects_of(&self, plugin: &PluginId) -> Result<Vec<Subject>, StoreError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT subject FROM plugin_enablement WHERE plugin = ? ORDER BY subject",
        )
        .bind(plugin.as_str())
        .fetch_all(self.pool)
        .await?;
        parse_subjects(rows)
    }

    /// Deletes `plugin`'s records and attachments for `subject`, nothing
    /// else. Used when a plugin is turned off with "delete my data".
    pub async fn erase(&self, plugin: &PluginId, subject: &Subject) -> Result<Erased, StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        let ids: Vec<(String,)> =
            sqlx::query_as("SELECT id FROM files WHERE plugin = ? AND subject = ?")
                .bind(plugin.as_str())
                .bind(subject.as_str())
                .fetch_all(&mut *tx)
                .await?;
        let files = sqlx::query("DELETE FROM files WHERE plugin = ? AND subject = ?")
            .bind(plugin.as_str())
            .bind(subject.as_str())
            .execute(&mut *tx)
            .await?
            .rows_affected();
        let records = sqlx::query("DELETE FROM records WHERE plugin = ? AND subject = ?")
            .bind(plugin.as_str())
            .bind(subject.as_str())
            .execute(&mut *tx)
            .await?
            .rows_affected();
        // Tasks the plugin made for this subject go with its records.
        sqlx::query("DELETE FROM tasks WHERE source = ? AND owner = ?")
            .bind(plugin.as_str())
            .bind(subject.as_str())
            .execute(&mut *tx)
            .await?;
        // So do its queued and finished decide jobs (prompts and results).
        sqlx::query("DELETE FROM decide_jobs WHERE plugin = ? AND subject = ?")
            .bind(plugin.as_str())
            .bind(subject.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        // Bytes after the rows: a crash leaves bytes with no row, which the
        // files sweep removes.
        for (id,) in ids {
            self.vault.remove(&id).await;
        }
        Ok(Erased { records, files })
    }
}

fn parse_subjects(rows: Vec<(String,)>) -> Result<Vec<Subject>, StoreError> {
    rows.into_iter()
        .map(|(s,)| Subject::parse(s).map_err(|_| StoreError::Corrupt("subject")))
        .collect()
}

#[cfg(test)]
mod tests {
    use fa_core::{DataClass, Mode, Role};

    use super::*;
    use crate::{MasterKey, NewFile, NewMember, PutOptions, RecordScope, Store};

    fn now() -> Timestamp {
        chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap()
    }

    async fn store() -> Store {
        let store = Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
            .await
            .unwrap();
        for id in ["m_a", "m_b"] {
            store
                .members()
                .insert(
                    NewMember {
                        id: MemberId::parse(id).unwrap(),
                        name: id.into(),
                        role: Role::Adult,
                        mode: Mode::Standard,
                        birth_year: None,
                        email: None,
                    },
                    now(),
                )
                .await
                .unwrap();
        }
        store
    }

    fn plugin() -> PluginId {
        PluginId::parse("notes").unwrap()
    }

    fn member(id: &str) -> Subject {
        Subject::parse(id).unwrap()
    }

    async fn put_note(store: &Store, subject: &str) {
        let scope = RecordScope::owner(plugin(), member(subject));
        store
            .records()
            .put(
                &scope,
                "notes",
                "n1",
                &serde_json::json!({"t": 1}),
                PutOptions {
                    data_class: DataClass::Personal,
                    private: false,
                    schema: 1,
                },
                now(),
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn nothing_is_on_until_available_and_enabled() {
        let store = store().await;
        let e = store.enablement();
        let a = MemberId::parse("m_a").unwrap();
        assert!(!e.is_available(&plugin()).await.unwrap());
        // Not available: refused, nothing written.
        assert!(
            !e.enable(&plugin(), &member("m_a"), &a, now())
                .await
                .unwrap()
        );
        assert!(!e.is_enabled(&plugin(), &member("m_a")).await.unwrap());

        assert!(e.make_available(&plugin(), &a, now()).await.unwrap());
        assert!(!e.make_available(&plugin(), &a, now()).await.unwrap());
        assert!(e.is_available(&plugin()).await.unwrap());
        assert!(!e.is_enabled(&plugin(), &member("m_a")).await.unwrap());

        assert!(
            e.enable(&plugin(), &member("m_a"), &a, now())
                .await
                .unwrap()
        );
        assert!(
            !e.enable(&plugin(), &member("m_a"), &a, now())
                .await
                .unwrap()
        );
        assert!(e.is_enabled(&plugin(), &member("m_a")).await.unwrap());
        assert!(!e.is_enabled(&plugin(), &member("m_b")).await.unwrap());
        assert_eq!(e.enabled_for(&member("m_a")).await.unwrap(), vec![plugin()]);
        assert_eq!(e.subjects_of(&plugin()).await.unwrap(), vec![member("m_a")]);

        assert!(e.disable(&plugin(), &member("m_a")).await.unwrap());
        assert!(!e.disable(&plugin(), &member("m_a")).await.unwrap());
        assert!(e.available().await.unwrap().contains(&plugin()));
    }

    #[tokio::test]
    async fn unavailable_turns_it_off_for_everyone_and_keeps_data() {
        let store = store().await;
        let e = store.enablement();
        let a = MemberId::parse("m_a").unwrap();
        e.make_available(&plugin(), &a, now()).await.unwrap();
        for s in ["m_a", "m_b", "h_home"] {
            e.enable(&plugin(), &member(s), &a, now()).await.unwrap();
        }
        put_note(&store, "m_a").await;
        let off = e.make_unavailable(&plugin()).await.unwrap();
        assert_eq!(off.len(), 3);
        assert!(!e.is_available(&plugin()).await.unwrap());
        assert!(e.subjects_of(&plugin()).await.unwrap().is_empty());
        assert_eq!(store.records().count(&plugin()).await.unwrap(), 1);
        // Available again: still off.
        e.make_available(&plugin(), &a, now()).await.unwrap();
        assert!(!e.is_enabled(&plugin(), &member("m_a")).await.unwrap());
    }

    #[tokio::test]
    async fn erase_removes_one_subjects_records_and_files_only() {
        let store = store().await;
        let e = store.enablement();
        let png: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];
        for s in ["m_a", "m_b"] {
            put_note(&store, s).await;
            store
                .files()
                .put(
                    NewFile {
                        plugin: plugin(),
                        subject: member(s),
                        name: "x.png".into(),
                        data_class: DataClass::Personal,
                        uploaded_by: MemberId::parse("m_a").unwrap(),
                    },
                    png,
                    now(),
                )
                .await
                .unwrap();
        }
        let gone = e.erase(&plugin(), &member("m_a")).await.unwrap();
        assert_eq!(
            gone,
            Erased {
                records: 1,
                files: 1
            }
        );
        assert_eq!(store.records().count(&plugin()).await.unwrap(), 1);
        assert_eq!(
            store.records().subjects(&plugin()).await.unwrap(),
            vec![member("m_b")]
        );
    }

    #[tokio::test]
    async fn deleting_a_member_drops_their_switches() {
        let store = store().await;
        let e = store.enablement();
        let a = MemberId::parse("m_a").unwrap();
        e.make_available(&plugin(), &a, now()).await.unwrap();
        e.enable(&plugin(), &member("m_b"), &a, now())
            .await
            .unwrap();
        store
            .members()
            .delete(&MemberId::parse("m_b").unwrap())
            .await
            .unwrap();
        assert!(e.subjects_of(&plugin()).await.unwrap().is_empty());
    }
}
