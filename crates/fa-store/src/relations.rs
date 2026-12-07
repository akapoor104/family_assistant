//! Who is related to whom: guardian links and the questions other packages
//! ask about people (consent in WP-2.3, tasks in WP-2.5).
//!
//! Everything here is a plain yes/no or list answer from the database. None
//! of it decides consent; `fa-server` combines these answers with the
//! sharing rules.
//!
//! | Question | Method |
//! |---|---|
//! | Is X a guardian of Y? | [`Relations::is_guardian_of`] |
//! | Who are Y's guardians / X's children? | [`Relations::guardians_of`], [`Relations::children_of`] |
//! | Which households does X belong to? | [`Relations::households_of`] |
//! | Is X an adult of household H? | [`Relations::is_adult_of_household`] |
//! | Do X and Y share a household? | [`Relations::share_household`] |
//! | Has owner O granted delegate D the plugin P? | [`Relations::has_delegate_grant`] |
//!
//! "Adult" means role `adult` or `admin`; children never are. A member that
//! does not exist is simply not related to anyone.

use fa_core::{HouseholdId, MemberId, PluginId, Timestamp};
use sqlx::SqlitePool;

use crate::households::parse_members;
use crate::members::conflict;
use crate::{StoreError, time};

/// Read access to relationships, plus the guardian links themselves.
pub struct Relations<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Relations<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Links `guardian` to `child`. Returns false if already linked. The
    /// caller checks roles (a guardian is an adult, a child has role child);
    /// [`StoreError::NotFound`] if either member does not exist and
    /// [`StoreError::Invalid`] if they are the same.
    pub async fn link_guardian(
        &self,
        guardian: &MemberId,
        child: &MemberId,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        if guardian == child {
            return Err(StoreError::Invalid("a member cannot guard themselves"));
        }
        let done = sqlx::query(
            "INSERT OR IGNORE INTO guardianships (guardian_id, child_id, created_at) VALUES (?, ?, ?)",
        )
        .bind(guardian.as_str())
        .bind(child.as_str())
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => conflict("guardianship")(e),
        })?;
        Ok(done.rows_affected() == 1)
    }

    /// Removes a guardian link. Returns false if there was none.
    pub async fn unlink_guardian(
        &self,
        guardian: &MemberId,
        child: &MemberId,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query("DELETE FROM guardianships WHERE guardian_id = ? AND child_id = ?")
            .bind(guardian.as_str())
            .bind(child.as_str())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Is `guardian` a guardian of `child`?
    pub async fn is_guardian_of(
        &self,
        guardian: &MemberId,
        child: &MemberId,
    ) -> Result<bool, StoreError> {
        self.exists(
            "SELECT 1 FROM guardianships WHERE guardian_id = ? AND child_id = ?",
            &[guardian.as_str(), child.as_str()],
        )
        .await
    }

    /// The guardians of `child`, ordered by id.
    pub async fn guardians_of(&self, child: &MemberId) -> Result<Vec<MemberId>, StoreError> {
        self.ids(
            "SELECT guardian_id FROM guardianships WHERE child_id = ? ORDER BY guardian_id",
            child.as_str(),
        )
        .await
    }

    /// The children `guardian` is a guardian of, ordered by id.
    pub async fn children_of(&self, guardian: &MemberId) -> Result<Vec<MemberId>, StoreError> {
        self.ids(
            "SELECT child_id FROM guardianships WHERE guardian_id = ? ORDER BY child_id",
            guardian.as_str(),
        )
        .await
    }

    /// The households `member` belongs to, ordered by id.
    pub async fn households_of(&self, member: &MemberId) -> Result<Vec<HouseholdId>, StoreError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT household_id FROM household_members WHERE member_id = ? ORDER BY household_id",
        )
        .bind(member.as_str())
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|(id,)| HouseholdId::parse(id).map_err(|_| StoreError::Corrupt("household id")))
            .collect()
    }

    /// Is `member` an adult (role adult or admin) belonging to `household`?
    /// Household data is owned jointly by these members.
    pub async fn is_adult_of_household(
        &self,
        member: &MemberId,
        household: &HouseholdId,
    ) -> Result<bool, StoreError> {
        self.exists(
            "SELECT 1 FROM household_members hm JOIN members m ON m.id = hm.member_id
             WHERE hm.household_id = ? AND hm.member_id = ? AND m.role IN ('admin', 'adult')",
            &[household.as_str(), member.as_str()],
        )
        .await
    }

    /// The adults of `household`, ordered by id.
    pub async fn adults_of_household(
        &self,
        household: &HouseholdId,
    ) -> Result<Vec<MemberId>, StoreError> {
        self.ids(
            "SELECT hm.member_id FROM household_members hm JOIN members m ON m.id = hm.member_id
             WHERE hm.household_id = ? AND m.role IN ('admin', 'adult') ORDER BY hm.member_id",
            household.as_str(),
        )
        .await
    }

    /// Do `a` and `b` belong to at least one household together?
    pub async fn share_household(&self, a: &MemberId, b: &MemberId) -> Result<bool, StoreError> {
        self.exists(
            "SELECT 1 FROM household_members x JOIN household_members y
               ON x.household_id = y.household_id
             WHERE x.member_id = ? AND y.member_id = ?",
            &[a.as_str(), b.as_str()],
        )
        .await
    }

    /// Has `owner` granted `delegate` the delegate permission for `plugin`,
    /// and not withdrawn it?
    pub async fn has_delegate_grant(
        &self,
        owner: &MemberId,
        delegate: &MemberId,
        plugin: &PluginId,
    ) -> Result<bool, StoreError> {
        self.exists(
            "SELECT 1 FROM delegations
             WHERE owner_id = ? AND delegate_id = ? AND plugin = ? AND revoked_at IS NULL",
            &[owner.as_str(), delegate.as_str(), plugin.as_str()],
        )
        .await
    }

    async fn exists(&self, sql: &'static str, binds: &[&str]) -> Result<bool, StoreError> {
        let mut q = sqlx::query_scalar::<_, i64>(sql);
        for b in binds {
            q = q.bind(*b);
        }
        Ok(q.fetch_optional(self.pool).await?.is_some())
    }

    async fn ids(&self, sql: &'static str, bind: &str) -> Result<Vec<MemberId>, StoreError> {
        let rows: Vec<(String,)> = sqlx::query_as(sql).bind(bind).fetch_all(self.pool).await?;
        parse_members(rows)
    }
}

#[cfg(test)]
mod tests {
    use fa_core::{Mode, Role};

    use super::*;
    use crate::members::tests::{at, store};
    use crate::{NewDelegation, NewMember, Store};

    async fn person(store: &Store, id: &str, role: Role) -> MemberId {
        let id = MemberId::parse(id).unwrap();
        store
            .members()
            .insert(
                NewMember {
                    id: id.clone(),
                    name: id.to_string(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: None,
                },
                at("2026-12-07T10:00:00Z"),
            )
            .await
            .unwrap();
        id
    }

    #[tokio::test]
    async fn guardians_and_children() {
        let store = store().await;
        let now = at("2026-12-07T10:00:00Z");
        let mum = person(&store, "m_mum", Role::Admin).await;
        let dad = person(&store, "m_dad", Role::Adult).await;
        let kid = person(&store, "m_kid", Role::Child).await;
        let rel = store.relations();
        assert!(!rel.is_guardian_of(&mum, &kid).await.unwrap());
        assert!(rel.link_guardian(&mum, &kid, now).await.unwrap());
        assert!(
            !rel.link_guardian(&mum, &kid, now).await.unwrap(),
            "idempotent"
        );
        assert!(rel.link_guardian(&dad, &kid, now).await.unwrap());
        assert!(rel.is_guardian_of(&mum, &kid).await.unwrap());
        assert!(
            !rel.is_guardian_of(&kid, &mum).await.unwrap(),
            "one direction only"
        );
        assert_eq!(
            rel.guardians_of(&kid).await.unwrap(),
            vec![dad.clone(), mum.clone()]
        );
        assert_eq!(rel.children_of(&mum).await.unwrap(), vec![kid.clone()]);
        assert!(matches!(
            rel.link_guardian(&mum, &mum, now).await,
            Err(StoreError::Invalid(_))
        ));
        assert!(matches!(
            rel.link_guardian(&mum, &MemberId::parse("m_nobody").unwrap(), now)
                .await,
            Err(StoreError::NotFound)
        ));
        assert!(rel.unlink_guardian(&mum, &kid).await.unwrap());
        assert!(!rel.unlink_guardian(&mum, &kid).await.unwrap());
        assert!(!rel.is_guardian_of(&mum, &kid).await.unwrap());
    }

    #[tokio::test]
    async fn households_and_adults() {
        let store = store().await;
        let now = at("2026-12-07T10:00:00Z");
        let mum = person(&store, "m_mum", Role::Admin).await;
        let nan = person(&store, "m_nan", Role::Adult).await;
        let kid = person(&store, "m_kid", Role::Child).await;
        let home = HouseholdId::parse("h_home").unwrap();
        let nans = HouseholdId::parse("h_nans").unwrap();
        store.households().insert(&home, "Home", now).await.unwrap();
        store
            .households()
            .insert(&nans, "Nan's", now)
            .await
            .unwrap();
        for (h, m) in [(&home, &mum), (&home, &kid), (&nans, &nan), (&nans, &kid)] {
            store.households().add_member(h, m, now).await.unwrap();
        }
        let rel = store.relations();
        assert_eq!(
            rel.households_of(&kid).await.unwrap(),
            vec![home.clone(), nans.clone()]
        );
        assert!(rel.is_adult_of_household(&mum, &home).await.unwrap());
        assert!(!rel.is_adult_of_household(&mum, &nans).await.unwrap());
        assert!(
            !rel.is_adult_of_household(&kid, &home).await.unwrap(),
            "children are not adults of it"
        );
        assert_eq!(
            rel.adults_of_household(&home).await.unwrap(),
            vec![mum.clone()]
        );
        assert!(rel.share_household(&mum, &kid).await.unwrap());
        assert!(!rel.share_household(&mum, &nan).await.unwrap());
        assert!(
            rel.households_of(&MemberId::parse("m_x").unwrap())
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn delegate_grants_end_when_withdrawn() {
        let store = store().await;
        let now = at("2026-12-07T10:00:00Z");
        let nan = person(&store, "m_nan", Role::Adult).await;
        let mum = person(&store, "m_mum", Role::Admin).await;
        let plugin = PluginId::parse("health").unwrap();
        let rel = store.relations();
        assert!(!rel.has_delegate_grant(&nan, &mum, &plugin).await.unwrap());
        let d = store
            .delegations()
            .grant(
                NewDelegation {
                    id: "dlg_1".into(),
                    owner: nan.clone(),
                    delegate: mum.clone(),
                    plugin: plugin.clone(),
                },
                now,
            )
            .await
            .unwrap();
        assert!(rel.has_delegate_grant(&nan, &mum, &plugin).await.unwrap());
        assert!(
            !rel.has_delegate_grant(&mum, &nan, &plugin).await.unwrap(),
            "not symmetric"
        );
        assert!(
            !rel.has_delegate_grant(&nan, &mum, &PluginId::parse("vehicles").unwrap())
                .await
                .unwrap()
        );
        store.delegations().revoke(&d.id, now).await.unwrap();
        assert!(!rel.has_delegate_grant(&nan, &mum, &plugin).await.unwrap());
    }
}
