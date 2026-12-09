//! Installed plugin versions, the live pointer and rollback snapshots
//! (WP-1.6). The hot-swap logic lives in `fa-host`'s registry; this module
//! keeps its state and makes each step one transaction.

use fa_core::{MemberId, PluginId, Timestamp};
use sqlx::SqlitePool;

use crate::StoreError;
use crate::time::to_db;

/// Where a version is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionState {
    /// Asks for permissions not yet approved.
    Pending,
    /// Live.
    Active,
    /// The version rollback returns to.
    Previous,
    /// Refused at activation (migration failed); the error says why.
    Failed,
    /// Superseded and no longer a rollback target.
    Retired,
    /// Was live, then rolled back.
    RolledBack,
}

impl VersionState {
    /// The stored name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Previous => "previous",
            Self::Failed => "failed",
            Self::Retired => "retired",
            Self::RolledBack => "rolled_back",
        }
    }

    fn parse(s: &str) -> Result<Self, StoreError> {
        Ok(match s {
            "pending" => Self::Pending,
            "active" => Self::Active,
            "previous" => Self::Previous,
            "failed" => Self::Failed,
            "retired" => Self::Retired,
            "rolled_back" => Self::RolledBack,
            _ => return Err(StoreError::Corrupt("plugin_versions.state")),
        })
    }
}

/// One installed version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginVersion {
    /// Plugin id.
    pub plugin: String,
    /// Version text.
    pub version: String,
    /// SHA-256 of plugin.wasm, hex.
    pub hash: String,
    /// Manifest TOML as validated at install.
    pub manifest: String,
    /// State.
    pub state: VersionState,
    /// Why it failed, for `Failed`.
    pub error: Option<String>,
    /// When the host first saw it (UTC RFC 3339).
    pub installed_at: String,
    /// The admin who approved it.
    pub approved_by: Option<String>,
}

/// A plugin with a live version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPlugin {
    /// Plugin id.
    pub plugin: String,
    /// Live version.
    pub active_version: String,
    /// Rollback target.
    pub previous_version: Option<String>,
    /// Approved permission items.
    pub approved_permissions: Vec<String>,
    /// When the live version was switched in (UTC RFC 3339).
    pub switched_at: String,
}

type VersionRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    Option<String>,
);

type PluginRow = (String, String, Option<String>, String, String);

fn version_from(r: VersionRow) -> Result<PluginVersion, StoreError> {
    Ok(PluginVersion {
        plugin: r.0,
        version: r.1,
        hash: r.2,
        manifest: r.3,
        state: VersionState::parse(&r.4)?,
        error: r.5,
        installed_at: r.6,
        approved_by: r.7,
    })
}

fn plugin_from(r: PluginRow) -> Result<InstalledPlugin, StoreError> {
    Ok(InstalledPlugin {
        plugin: r.0,
        active_version: r.1,
        previous_version: r.2,
        approved_permissions: serde_json::from_str(&r.3)
            .map_err(|_| StoreError::Corrupt("plugins.approved_permissions"))?,
        switched_at: r.4,
    })
}

macro_rules! version_columns {
    () => {
        "plugin, version, hash, manifest, state, error, installed_at, approved_by"
    };
}

macro_rules! record_columns {
    () => {
        "plugin, subject, collection, id, data_class, private, schema, body, created_at, updated_at"
    };
}

/// A switch to a new live version.
#[derive(Debug, Clone)]
pub struct Switch<'a> {
    /// The version going live.
    pub to: &'a str,
    /// The version it replaces, kept for rollback (its snapshot is kept).
    pub previous: Option<&'a str>,
    /// Approved permission items after the switch.
    pub approved_permissions: &'a [String],
}

/// Access to plugin installation state.
pub struct Plugins<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Plugins<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Every version of every plugin (or of one), by plugin then install time.
    pub async fn versions(
        &self,
        plugin: Option<&PluginId>,
    ) -> Result<Vec<PluginVersion>, StoreError> {
        let rows: Vec<VersionRow> = match plugin {
            Some(p) => {
                sqlx::query_as(concat!(
                    "SELECT ",
                    version_columns!(),
                    " FROM plugin_versions WHERE plugin = ? ORDER BY installed_at, version"
                ))
                .bind(p.as_str())
                .fetch_all(self.pool)
                .await?
            }
            None => {
                sqlx::query_as(concat!(
                    "SELECT ",
                    version_columns!(),
                    " FROM plugin_versions ORDER BY plugin, installed_at, version"
                ))
                .fetch_all(self.pool)
                .await?
            }
        };
        rows.into_iter().map(version_from).collect()
    }

    /// One version.
    pub async fn version(
        &self,
        plugin: &PluginId,
        version: &str,
    ) -> Result<Option<PluginVersion>, StoreError> {
        let row: Option<VersionRow> = sqlx::query_as(concat!(
            "SELECT ",
            version_columns!(),
            " FROM plugin_versions WHERE plugin = ? AND version = ?"
        ))
        .bind(plugin.as_str())
        .bind(version)
        .fetch_optional(self.pool)
        .await?;
        row.map(version_from).transpose()
    }

    /// Records a version the host has validated. `Conflict` if it is known.
    pub async fn add_version(
        &self,
        plugin: &PluginId,
        version: &str,
        hash: &str,
        manifest: &str,
        state: VersionState,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            "INSERT INTO plugin_versions (plugin, version, hash, manifest, state, installed_at) \
             VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(plugin.as_str())
        .bind(version)
        .bind(hash)
        .bind(manifest)
        .bind(state.as_str())
        .bind(to_db(&now))
        .execute(self.pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(StoreError::Conflict("plugin version"));
        }
        Ok(())
    }

    /// Sets a version's state, with an error for `Failed`.
    pub async fn set_state(
        &self,
        plugin: &PluginId,
        version: &str,
        state: VersionState,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            "UPDATE plugin_versions SET state = ?, error = ? WHERE plugin = ? AND version = ?",
        )
        .bind(state.as_str())
        .bind(error)
        .bind(plugin.as_str())
        .bind(version)
        .execute(self.pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Notes who approved a version and when.
    pub async fn mark_approved(
        &self,
        plugin: &PluginId,
        version: &str,
        by: &MemberId,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            "UPDATE plugin_versions SET approved_by = ?, approved_at = ? WHERE plugin = ? AND version = ?",
        )
        .bind(by.as_str())
        .bind(to_db(&now))
        .bind(plugin.as_str())
        .bind(version)
        .execute(self.pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// The live state of one plugin.
    pub async fn installed(
        &self,
        plugin: &PluginId,
    ) -> Result<Option<InstalledPlugin>, StoreError> {
        let row: Option<PluginRow> = sqlx::query_as(
            "SELECT plugin, active_version, previous_version, approved_permissions, switched_at \
             FROM plugins WHERE plugin = ?",
        )
        .bind(plugin.as_str())
        .fetch_optional(self.pool)
        .await?;
        row.map(plugin_from).transpose()
    }

    /// Every plugin with a live version.
    pub async fn all_installed(&self) -> Result<Vec<InstalledPlugin>, StoreError> {
        let rows: Vec<PluginRow> = sqlx::query_as(
            "SELECT plugin, active_version, previous_version, approved_permissions, switched_at \
             FROM plugins ORDER BY plugin",
        )
        .fetch_all(self.pool)
        .await?;
        rows.into_iter().map(plugin_from).collect()
    }

    /// Copies the plugin's records as they are now, as the snapshot for
    /// `version` (replacing an older one for the same version).
    pub async fn take_snapshot(
        &self,
        plugin: &PluginId,
        version: &str,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        sqlx::query("DELETE FROM plugin_snapshots WHERE plugin = ? AND version = ?")
            .bind(plugin.as_str())
            .bind(version)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO plugin_snapshots (plugin, version, taken_at) VALUES (?, ?, ?)")
            .bind(plugin.as_str())
            .bind(version)
            .bind(to_db(&now))
            .execute(&mut *tx)
            .await?;
        sqlx::query(concat!(
            "INSERT INTO plugin_snapshot_records (snapshot_version, ",
            record_columns!(),
            ") SELECT ?, ",
            record_columns!(),
            " FROM records WHERE plugin = ?"
        ))
        .bind(version)
        .bind(plugin.as_str())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Puts the plugin's records back as in the snapshot for `version` and
    /// drops the snapshot. Used when a migration fails.
    pub async fn restore_snapshot(
        &self,
        plugin: &PluginId,
        version: &str,
    ) -> Result<(), StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        restore(&mut tx, plugin, version).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Number of records in the snapshot for `version`, or `None` when there
    /// is no snapshot.
    pub async fn snapshot_size(
        &self,
        plugin: &PluginId,
        version: &str,
    ) -> Result<Option<i64>, StoreError> {
        let exists: Option<(String,)> = sqlx::query_as(
            "SELECT taken_at FROM plugin_snapshots WHERE plugin = ? AND version = ?",
        )
        .bind(plugin.as_str())
        .bind(version)
        .fetch_optional(self.pool)
        .await?;
        if exists.is_none() {
            return Ok(None);
        }
        let (n,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM plugin_snapshot_records WHERE plugin = ? AND snapshot_version = ?",
        )
        .bind(plugin.as_str())
        .bind(version)
        .fetch_one(self.pool)
        .await?;
        Ok(Some(n))
    }

    /// Records written (created or changed) after `since`.
    pub async fn records_changed_since(
        &self,
        plugin: &PluginId,
        since: &str,
    ) -> Result<i64, StoreError> {
        let (n,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM records WHERE plugin = ? AND updated_at > ?")
                .bind(plugin.as_str())
                .bind(since)
                .fetch_one(self.pool)
                .await?;
        Ok(n)
    }

    /// Makes `switch.to` live in one transaction: the plugin row points at
    /// it, it becomes `active`, `switch.previous` becomes `previous` (its
    /// snapshot kept), any older previous is `retired`, and every other
    /// snapshot is dropped.
    pub async fn switch(
        &self,
        plugin: &PluginId,
        switch: &Switch<'_>,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let approved = serde_json::to_string(switch.approved_permissions)
            .map_err(|_| StoreError::Invalid("permissions"))?;
        let mut tx = crate::begin_write(self.pool).await?;
        sqlx::query("UPDATE plugin_versions SET state = 'retired' WHERE plugin = ? AND state IN ('active', 'previous')")
            .bind(plugin.as_str())
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE plugin_versions SET state = 'active', error = NULL WHERE plugin = ? AND version = ?")
            .bind(plugin.as_str())
            .bind(switch.to)
            .execute(&mut *tx)
            .await?;
        if let Some(prev) = switch.previous {
            sqlx::query(
                "UPDATE plugin_versions SET state = 'previous' WHERE plugin = ? AND version = ?",
            )
            .bind(plugin.as_str())
            .bind(prev)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query("DELETE FROM plugin_snapshots WHERE plugin = ? AND version IS NOT ?")
            .bind(plugin.as_str())
            .bind(switch.previous)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO plugins (plugin, active_version, previous_version, approved_permissions, switched_at) \
             VALUES (?, ?, ?, ?, ?) ON CONFLICT (plugin) DO UPDATE SET \
             active_version = excluded.active_version, previous_version = excluded.previous_version, \
             approved_permissions = excluded.approved_permissions, switched_at = excluded.switched_at",
        )
        .bind(plugin.as_str())
        .bind(switch.to)
        .bind(switch.previous)
        .bind(approved)
        .bind(to_db(&now))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Rolls back to the previous version in one transaction: records are
    /// restored from its snapshot, it becomes live again, and the version
    /// that was live is marked `rolled_back`. `NotFound` when there is no
    /// previous version or no snapshot.
    pub async fn rollback(
        &self,
        plugin: &PluginId,
        now: Timestamp,
    ) -> Result<InstalledPlugin, StoreError> {
        let current = self.installed(plugin).await?.ok_or(StoreError::NotFound)?;
        let previous = current
            .previous_version
            .clone()
            .ok_or(StoreError::NotFound)?;
        if self.snapshot_size(plugin, &previous).await?.is_none() {
            return Err(StoreError::NotFound);
        }
        let mut tx = crate::begin_write(self.pool).await?;
        restore(&mut tx, plugin, &previous).await?;
        sqlx::query(
            "UPDATE plugin_versions SET state = 'rolled_back' WHERE plugin = ? AND version = ?",
        )
        .bind(plugin.as_str())
        .bind(&current.active_version)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE plugin_versions SET state = 'active' WHERE plugin = ? AND version = ?")
            .bind(plugin.as_str())
            .bind(&previous)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE plugins SET active_version = ?, previous_version = NULL, switched_at = ? WHERE plugin = ?",
        )
        .bind(&previous)
        .bind(to_db(&now))
        .bind(plugin.as_str())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.installed(plugin).await?.ok_or(StoreError::NotFound)
    }
}

async fn restore(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    plugin: &PluginId,
    version: &str,
) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM records WHERE plugin = ?")
        .bind(plugin.as_str())
        .execute(&mut **tx)
        .await?;
    sqlx::query(concat!(
        "INSERT INTO records (",
        record_columns!(),
        ") SELECT ",
        record_columns!(),
        " FROM plugin_snapshot_records WHERE plugin = ? AND snapshot_version = ?"
    ))
    .bind(plugin.as_str())
    .bind(version)
    .execute(&mut **tx)
    .await?;
    sqlx::query("DELETE FROM plugin_snapshots WHERE plugin = ? AND version = ?")
        .bind(plugin.as_str())
        .bind(version)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use serde_json::json;

    use super::*;
    use crate::{MasterKey, PutOptions, RecordScope, Store};
    use fa_core::{DataClass, Subject};

    fn t(s: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    #[tokio::test]
    async fn switch_snapshot_and_rollback() {
        let store = Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
            .await
            .unwrap();
        let plugins = store.plugins();
        let records = store.records();
        let p = PluginId::parse("notes").unwrap();
        let scope = RecordScope::owner(p.clone(), Subject::parse("m_a").unwrap());
        let opts = |c| PutOptions {
            data_class: c,
            private: false,
            schema: 1,
        };
        let perms = vec!["service:store".to_owned()];

        plugins
            .add_version(
                &p,
                "1.0.0",
                "h1",
                "m1",
                VersionState::Pending,
                t("2027-01-01T00:00:00Z"),
            )
            .await
            .unwrap();
        assert!(matches!(
            plugins
                .add_version(
                    &p,
                    "1.0.0",
                    "h1",
                    "m1",
                    VersionState::Pending,
                    t("2027-01-01T00:00:00Z")
                )
                .await,
            Err(StoreError::Conflict(_))
        ));
        plugins
            .switch(
                &p,
                &Switch {
                    to: "1.0.0",
                    previous: None,
                    approved_permissions: &perms,
                },
                t("2027-01-01T00:00:00Z"),
            )
            .await
            .unwrap();
        records
            .put(
                &scope,
                "n",
                "1",
                &json!({ "v": 1 }),
                opts(DataClass::Personal),
                t("2027-01-01T01:00:00Z"),
            )
            .await
            .unwrap();
        records
            .put(
                &scope,
                "n",
                "s",
                &json!({ "secret": 1 }),
                opts(DataClass::Sensitive),
                t("2027-01-01T01:00:00Z"),
            )
            .await
            .unwrap();

        // Upgrade to 2.0.0: snapshot, "migrate", switch.
        plugins
            .add_version(
                &p,
                "2.0.0",
                "h2",
                "m2",
                VersionState::Active,
                t("2027-01-02T00:00:00Z"),
            )
            .await
            .unwrap();
        plugins
            .take_snapshot(&p, "1.0.0", t("2027-01-02T00:00:00Z"))
            .await
            .unwrap();
        assert_eq!(plugins.snapshot_size(&p, "1.0.0").await.unwrap(), Some(2));
        records
            .put(
                &scope,
                "n",
                "1",
                &json!({ "v": 2 }),
                opts(DataClass::Personal),
                t("2027-01-02T00:00:01Z"),
            )
            .await
            .unwrap();
        plugins
            .switch(
                &p,
                &Switch {
                    to: "2.0.0",
                    previous: Some("1.0.0"),
                    approved_permissions: &perms,
                },
                t("2027-01-02T00:00:01Z"),
            )
            .await
            .unwrap();
        let live = plugins.installed(&p).await.unwrap().unwrap();
        assert_eq!(
            (
                live.active_version.as_str(),
                live.previous_version.as_deref()
            ),
            ("2.0.0", Some("1.0.0"))
        );

        // Written after the switch: lost on rollback, and counted first.
        records
            .put(
                &scope,
                "n",
                "2",
                &json!({ "v": 3 }),
                opts(DataClass::Personal),
                t("2027-01-03T00:00:00Z"),
            )
            .await
            .unwrap();
        assert_eq!(
            plugins
                .records_changed_since(&p, &live.switched_at)
                .await
                .unwrap(),
            1
        );

        let back = plugins
            .rollback(&p, t("2027-01-04T00:00:00Z"))
            .await
            .unwrap();
        assert_eq!(
            (back.active_version.as_str(), back.previous_version),
            ("1.0.0", None)
        );
        assert_eq!(
            records.get(&scope, "n", "1").await.unwrap().unwrap().body,
            json!({ "v": 1 })
        );
        assert!(records.get(&scope, "n", "2").await.unwrap().is_none());
        // Sealed bodies survive the round trip.
        assert_eq!(
            records.get(&scope, "n", "s").await.unwrap().unwrap().body,
            json!({ "secret": 1 })
        );
        let states: Vec<_> = plugins
            .versions(Some(&p))
            .await
            .unwrap()
            .into_iter()
            .map(|v| (v.version, v.state))
            .collect();
        assert_eq!(
            states,
            vec![
                ("1.0.0".into(), VersionState::Active),
                ("2.0.0".into(), VersionState::RolledBack)
            ]
        );
        assert!(matches!(
            plugins.rollback(&p, t("2027-01-05T00:00:00Z")).await,
            Err(StoreError::NotFound)
        ));
    }

    #[tokio::test]
    async fn failed_migration_restores_and_keeps_the_rollback_point() {
        let store = Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
            .await
            .unwrap();
        let plugins = store.plugins();
        let records = store.records();
        let p = PluginId::parse("notes").unwrap();
        let scope = RecordScope::owner(p.clone(), Subject::parse("m_a").unwrap());
        let opts = PutOptions {
            data_class: DataClass::Personal,
            private: false,
            schema: 1,
        };
        let perms: Vec<String> = vec![];
        let now = t("2027-01-01T00:00:00Z");
        for v in ["1.0.0", "2.0.0", "3.0.0"] {
            plugins
                .add_version(&p, v, "h", "m", VersionState::Pending, now)
                .await
                .unwrap();
        }
        plugins
            .switch(
                &p,
                &Switch {
                    to: "1.0.0",
                    previous: None,
                    approved_permissions: &perms,
                },
                now,
            )
            .await
            .unwrap();
        records
            .put(&scope, "n", "1", &json!({ "v": 1 }), opts, now)
            .await
            .unwrap();
        plugins.take_snapshot(&p, "1.0.0", now).await.unwrap();
        plugins
            .switch(
                &p,
                &Switch {
                    to: "2.0.0",
                    previous: Some("1.0.0"),
                    approved_permissions: &perms,
                },
                now,
            )
            .await
            .unwrap();

        // 3.0.0's migration half-runs, then fails.
        plugins.take_snapshot(&p, "2.0.0", now).await.unwrap();
        records
            .put(&scope, "n", "1", &json!({ "v": "half" }), opts, now)
            .await
            .unwrap();
        plugins.restore_snapshot(&p, "2.0.0").await.unwrap();
        plugins
            .set_state(&p, "3.0.0", VersionState::Failed, Some("migrate failed"))
            .await
            .unwrap();

        assert_eq!(
            records.get(&scope, "n", "1").await.unwrap().unwrap().body,
            json!({ "v": 1 })
        );
        assert_eq!(plugins.snapshot_size(&p, "2.0.0").await.unwrap(), None);
        assert_eq!(plugins.snapshot_size(&p, "1.0.0").await.unwrap(), Some(1));
        let v3 = plugins.version(&p, "3.0.0").await.unwrap().unwrap();
        assert_eq!(
            (v3.state, v3.error.as_deref()),
            (VersionState::Failed, Some("migrate failed"))
        );
    }
}
