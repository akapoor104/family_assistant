//! Delegate grants: one adult lets another act as them for one plugin
//! (DESIGN_SPEC section 2). A withdrawn grant keeps its row so the audit log
//! (WP-2.3) can still name it.

use fa_core::{MemberId, PluginId, Timestamp};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteRow;
use sqlx::{FromRow, Row};

use crate::members::conflict;
use crate::{StoreError, time};

/// A delegate grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    /// `dlg_` id.
    pub id: String,
    /// Whose data and identity are lent.
    pub owner: MemberId,
    /// Who may act as the owner.
    pub delegate: MemberId,
    /// The one plugin it covers.
    pub plugin: PluginId,
    /// When it was granted.
    pub created_at: Timestamp,
    /// When it was withdrawn; `None` while it holds.
    pub revoked_at: Option<Timestamp>,
}

/// Fields for [`Delegations::grant`].
#[derive(Debug, Clone)]
pub struct NewDelegation {
    /// `dlg_` id chosen by the caller.
    pub id: String,
    /// Whose behalf.
    pub owner: MemberId,
    /// Who may act.
    pub delegate: MemberId,
    /// The plugin.
    pub plugin: PluginId,
}

impl<'r> FromRow<'r, SqliteRow> for Delegation {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        let corrupt = |e: StoreError| sqlx::Error::Decode(Box::new(e));
        let revoked: Option<String> = row.try_get("revoked_at")?;
        Ok(Self {
            id: row.try_get("id")?,
            owner: MemberId::parse(row.try_get::<String, _>("owner_id")?)
                .map_err(|_| corrupt(StoreError::Corrupt("delegations.owner_id")))?,
            delegate: MemberId::parse(row.try_get::<String, _>("delegate_id")?)
                .map_err(|_| corrupt(StoreError::Corrupt("delegations.delegate_id")))?,
            plugin: PluginId::parse(row.try_get::<String, _>("plugin")?)
                .map_err(|_| corrupt(StoreError::Corrupt("delegations.plugin")))?,
            created_at: time::from_db(row.try_get("created_at")?, "delegations.created_at")
                .map_err(corrupt)?,
            revoked_at: revoked
                .map(|t| time::from_db(&t, "delegations.revoked_at"))
                .transpose()
                .map_err(corrupt)?,
        })
    }
}

/// Access to the `delegations` table.
pub struct Delegations<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Delegations<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Grants the permission. [`StoreError::Conflict`] if an active grant for
    /// the same owner, delegate and plugin exists or the id is taken;
    /// [`StoreError::Invalid`] if owner and delegate are the same;
    /// [`StoreError::NotFound`] if either member does not exist.
    pub async fn grant(
        &self,
        new: NewDelegation,
        now: Timestamp,
    ) -> Result<Delegation, StoreError> {
        if new.owner == new.delegate {
            return Err(StoreError::Invalid(
                "a member cannot delegate to themselves",
            ));
        }
        sqlx::query(
            "INSERT INTO delegations (id, owner_id, delegate_id, plugin, created_at)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&new.id)
        .bind(new.owner.as_str())
        .bind(new.delegate.as_str())
        .bind(new.plugin.as_str())
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => conflict("delegation")(e),
        })?;
        self.get(&new.id)
            .await?
            .ok_or(StoreError::Corrupt("delegations"))
    }

    /// Withdraws a grant. Returns false if unknown or already withdrawn.
    pub async fn revoke(&self, id: &str, now: Timestamp) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE delegations SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL",
        )
        .bind(time::to_db(&now))
        .bind(id)
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// One grant, withdrawn or not.
    pub async fn get(&self, id: &str) -> Result<Option<Delegation>, StoreError> {
        Ok(sqlx::query_as("SELECT * FROM delegations WHERE id = ?")
            .bind(id)
            .fetch_optional(self.pool)
            .await?)
    }

    /// Active grants `owner` has given, oldest first.
    pub async fn given_by(&self, owner: &MemberId) -> Result<Vec<Delegation>, StoreError> {
        Ok(sqlx::query_as(
            "SELECT * FROM delegations WHERE owner_id = ? AND revoked_at IS NULL
             ORDER BY created_at, id",
        )
        .bind(owner.as_str())
        .fetch_all(self.pool)
        .await?)
    }

    /// Active grants `delegate` has received, oldest first.
    pub async fn received_by(&self, delegate: &MemberId) -> Result<Vec<Delegation>, StoreError> {
        Ok(sqlx::query_as(
            "SELECT * FROM delegations WHERE delegate_id = ? AND revoked_at IS NULL
             ORDER BY created_at, id",
        )
        .bind(delegate.as_str())
        .fetch_all(self.pool)
        .await?)
    }
}

#[cfg(test)]
mod tests {
    use fa_core::{Mode, Role};

    use super::*;
    use crate::NewMember;
    use crate::members::tests::{at, store};

    async fn two(store: &crate::Store) -> (MemberId, MemberId) {
        let now = at("2026-12-07T10:00:00Z");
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
                    now,
                )
                .await
                .unwrap();
        }
        (
            MemberId::parse("m_a").unwrap(),
            MemberId::parse("m_b").unwrap(),
        )
    }

    fn grant(id: &str, owner: &MemberId, delegate: &MemberId, plugin: &str) -> NewDelegation {
        NewDelegation {
            id: id.into(),
            owner: owner.clone(),
            delegate: delegate.clone(),
            plugin: PluginId::parse(plugin).unwrap(),
        }
    }

    #[tokio::test]
    async fn grant_list_and_withdraw() {
        let store = store().await;
        let (a, b) = two(&store).await;
        let t1 = at("2026-12-07T10:00:00Z");
        let t2 = at("2026-12-07T11:00:00Z");
        let d = store
            .delegations()
            .grant(grant("dlg_1", &a, &b, "health"), t1)
            .await
            .unwrap();
        assert_eq!(d.revoked_at, None);
        assert!(matches!(
            store
                .delegations()
                .grant(grant("dlg_2", &a, &b, "health"), t1)
                .await,
            Err(StoreError::Conflict(_))
        ));
        store
            .delegations()
            .grant(grant("dlg_3", &a, &b, "vehicles"), t1)
            .await
            .unwrap();
        assert_eq!(store.delegations().given_by(&a).await.unwrap().len(), 2);
        assert_eq!(store.delegations().received_by(&b).await.unwrap().len(), 2);
        assert!(store.delegations().given_by(&b).await.unwrap().is_empty());

        assert!(store.delegations().revoke("dlg_1", t2).await.unwrap());
        assert!(!store.delegations().revoke("dlg_1", t2).await.unwrap());
        assert_eq!(store.delegations().given_by(&a).await.unwrap().len(), 1);
        let kept = store.delegations().get("dlg_1").await.unwrap().unwrap();
        assert_eq!(kept.revoked_at, Some(t2));
        // After withdrawal the same grant can be made again.
        store
            .delegations()
            .grant(grant("dlg_4", &a, &b, "health"), t2)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn refuses_self_grants_and_unknown_members() {
        let store = store().await;
        let (a, _) = two(&store).await;
        let now = at("2026-12-07T10:00:00Z");
        assert!(matches!(
            store
                .delegations()
                .grant(grant("dlg_1", &a, &a, "health"), now)
                .await,
            Err(StoreError::Invalid(_))
        ));
        let ghost = MemberId::parse("m_ghost").unwrap();
        assert!(matches!(
            store
                .delegations()
                .grant(grant("dlg_1", &a, &ghost, "health"), now)
                .await,
            Err(StoreError::NotFound)
        ));
    }
}
