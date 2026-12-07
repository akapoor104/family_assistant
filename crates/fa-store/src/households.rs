//! Households and who belongs to them (DESIGN_SPEC section 2).
//!
//! A family is one or more households. A member may belong to several (a
//! parent who also lives part of the week with a grandparent). Who counts as
//! an *adult of* a household is answered by [`crate::Relations`].

use fa_core::{HouseholdId, MemberId, Timestamp};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteRow;
use sqlx::{FromRow, Row};

use crate::members::conflict;
use crate::{StoreError, time};

/// A household.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Household {
    /// `h_` id.
    pub id: HouseholdId,
    /// Display name, such as "Home" or "Grandparents".
    pub name: String,
    /// When it was created.
    pub created_at: Timestamp,
}

impl<'r> FromRow<'r, SqliteRow> for Household {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        let corrupt = |e: StoreError| sqlx::Error::Decode(Box::new(e));
        Ok(Self {
            id: HouseholdId::parse(row.try_get::<String, _>("id")?)
                .map_err(|_| corrupt(StoreError::Corrupt("households.id")))?,
            name: row.try_get("name")?,
            created_at: time::from_db(row.try_get("created_at")?, "households.created_at")
                .map_err(corrupt)?,
        })
    }
}

/// Access to `households` and `household_members`.
pub struct Households<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Households<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Creates a household. [`StoreError::Conflict`] if the id is taken.
    pub async fn insert(
        &self,
        id: &HouseholdId,
        name: &str,
        now: Timestamp,
    ) -> Result<Household, StoreError> {
        let now_db = time::to_db(&now);
        sqlx::query(
            "INSERT INTO households (id, name, created_at, updated_at) VALUES (?, ?, ?, ?)",
        )
        .bind(id.as_str())
        .bind(name)
        .bind(&now_db)
        .bind(&now_db)
        .execute(self.pool)
        .await
        .map_err(conflict("household id"))?;
        self.get(id).await?.ok_or(StoreError::Corrupt("households"))
    }

    /// Looks a household up.
    pub async fn get(&self, id: &HouseholdId) -> Result<Option<Household>, StoreError> {
        Ok(sqlx::query_as("SELECT * FROM households WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(self.pool)
            .await?)
    }

    /// All households, ordered by id.
    pub async fn list(&self) -> Result<Vec<Household>, StoreError> {
        Ok(sqlx::query_as("SELECT * FROM households ORDER BY id")
            .fetch_all(self.pool)
            .await?)
    }

    /// Renames a household. Returns false if there is none.
    pub async fn rename(
        &self,
        id: &HouseholdId,
        name: &str,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query("UPDATE households SET name = ?, updated_at = ? WHERE id = ?")
            .bind(name)
            .bind(time::to_db(&now))
            .bind(id.as_str())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Adds a member. Returns false if they already belong. Fails with
    /// [`StoreError::NotFound`] if the household or member does not exist.
    pub async fn add_member(
        &self,
        household: &HouseholdId,
        member: &MemberId,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "INSERT OR IGNORE INTO household_members (household_id, member_id, created_at)
             VALUES (?, ?, ?)",
        )
        .bind(household.as_str())
        .bind(member.as_str())
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => StoreError::Database(e),
        })?;
        Ok(done.rows_affected() == 1)
    }

    /// Removes a member. Returns false if they did not belong.
    pub async fn remove_member(
        &self,
        household: &HouseholdId,
        member: &MemberId,
    ) -> Result<bool, StoreError> {
        let done =
            sqlx::query("DELETE FROM household_members WHERE household_id = ? AND member_id = ?")
                .bind(household.as_str())
                .bind(member.as_str())
                .execute(self.pool)
                .await?;
        Ok(done.rows_affected() == 1)
    }

    /// The members of a household, ordered by id.
    pub async fn members(&self, household: &HouseholdId) -> Result<Vec<MemberId>, StoreError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT member_id FROM household_members WHERE household_id = ? ORDER BY member_id",
        )
        .bind(household.as_str())
        .fetch_all(self.pool)
        .await?;
        parse_members(rows)
    }
}

pub(crate) fn parse_members(rows: Vec<(String,)>) -> Result<Vec<MemberId>, StoreError> {
    rows.into_iter()
        .map(|(id,)| MemberId::parse(id).map_err(|_| StoreError::Corrupt("member id")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::members::tests::{at, parent, store};

    fn home() -> HouseholdId {
        HouseholdId::parse("h_home").unwrap()
    }

    #[tokio::test]
    async fn create_rename_and_membership() {
        let store = store().await;
        let now = at("2026-12-07T10:00:00Z");
        let m = store.members().insert(parent(), now).await.unwrap();
        let h = store
            .households()
            .insert(&home(), "Home", now)
            .await
            .unwrap();
        assert_eq!(h.name, "Home");
        assert!(matches!(
            store.households().insert(&home(), "Again", now).await,
            Err(StoreError::Conflict(_))
        ));
        assert!(
            store
                .households()
                .rename(&home(), "Our home", now)
                .await
                .unwrap()
        );
        assert!(
            !store
                .households()
                .rename(&HouseholdId::parse("h_none").unwrap(), "x", now)
                .await
                .unwrap()
        );
        assert!(
            store
                .households()
                .add_member(&home(), &m.id, now)
                .await
                .unwrap()
        );
        assert!(
            !store
                .households()
                .add_member(&home(), &m.id, now)
                .await
                .unwrap()
        );
        assert_eq!(
            store.households().members(&home()).await.unwrap(),
            vec![m.id.clone()]
        );
        assert!(matches!(
            store
                .households()
                .add_member(&HouseholdId::parse("h_none").unwrap(), &m.id, now)
                .await,
            Err(StoreError::NotFound)
        ));
        assert!(
            store
                .households()
                .remove_member(&home(), &m.id)
                .await
                .unwrap()
        );
        assert!(
            !store
                .households()
                .remove_member(&home(), &m.id)
                .await
                .unwrap()
        );
        assert_eq!(store.households().list().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn deleting_a_member_leaves_the_household() {
        let store = store().await;
        let now = at("2026-12-07T10:00:00Z");
        let m = store.members().insert(parent(), now).await.unwrap();
        store
            .households()
            .insert(&home(), "Home", now)
            .await
            .unwrap();
        store
            .households()
            .add_member(&home(), &m.id, now)
            .await
            .unwrap();
        store.members().delete(&m.id).await.unwrap();
        assert!(
            store
                .households()
                .members(&home())
                .await
                .unwrap()
                .is_empty()
        );
    }
}
