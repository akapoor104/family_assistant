//! Hub displays (WP-6.2; DESIGN_SPEC section 2, Hub mode).
//!
//! An admin creates a display for one household and gets a one-time enrol
//! code that expires in minutes. Redeeming it on the screen gives the screen
//! a long-lived opaque token (a cookie). Only SHA-256 hashes of the code and
//! the token are stored. Revoking a display ends it at once.

use fa_core::{HouseholdId, MemberId, Timestamp};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteRow;
use sqlx::{FromRow, Row};

use crate::members::conflict;
use crate::sessions::SessionToken;
use crate::{StoreError, time};

/// An opaque secret (an enrol code or a display token). Never printed.
pub struct HubToken(SessionToken);

impl HubToken {
    fn generate() -> Result<Self, StoreError> {
        SessionToken::generate().map(Self)
    }

    /// Wraps text received from a request or cookie. Any string is accepted;
    /// an unknown one finds nothing.
    #[must_use]
    pub fn from_text(value: &str) -> Self {
        Self(SessionToken::from_cookie(value))
    }

    /// The secret text, for the enrol link or the cookie.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for HubToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HubToken(..)")
    }
}

/// A hub display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubDisplay {
    /// `hub_` id.
    pub id: String,
    /// What the admin called it.
    pub name: String,
    /// The household it shows.
    pub household_id: HouseholdId,
    /// The admin who created it, if they still exist.
    pub enrolled_by: Option<MemberId>,
    /// When it was created.
    pub created_at: Timestamp,
    /// While the enrol code is unused: when it stops working.
    pub code_expires_at: Option<Timestamp>,
    /// The screen has redeemed its code and holds a token.
    pub enrolled: bool,
    /// Last time the screen fetched its page.
    pub last_seen_at: Option<Timestamp>,
    /// When it was revoked, if it was.
    pub revoked_at: Option<Timestamp>,
}

/// Fields for [`Hubs::create`].
#[derive(Debug, Clone)]
pub struct NewHubDisplay {
    /// `hub_` id chosen by the caller.
    pub id: String,
    /// Display name.
    pub name: String,
    /// The household it shows.
    pub household_id: HouseholdId,
    /// The admin creating it.
    pub enrolled_by: MemberId,
}

impl<'r> FromRow<'r, SqliteRow> for HubDisplay {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        let corrupt = |e: StoreError| sqlx::Error::Decode(Box::new(e));
        let opt_time =
            |col: &'static str, what: &'static str| -> Result<Option<Timestamp>, sqlx::Error> {
                row.try_get::<Option<String>, _>(col)?
                    .map(|t| time::from_db(&t, what))
                    .transpose()
                    .map_err(corrupt)
            };
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            household_id: HouseholdId::parse(row.try_get::<String, _>("household_id")?)
                .map_err(|_| corrupt(StoreError::Corrupt("hub_displays.household_id")))?,
            enrolled_by: row
                .try_get::<Option<String>, _>("enrolled_by")?
                .map(|v| {
                    MemberId::parse(v).map_err(|_| corrupt(StoreError::Corrupt("hub_displays")))
                })
                .transpose()?,
            created_at: time::from_db(row.try_get("created_at")?, "hub_displays.created_at")
                .map_err(corrupt)?,
            code_expires_at: opt_time("code_expires_at", "hub_displays.code_expires_at")?,
            enrolled: row.try_get::<Option<String>, _>("token_hash")?.is_some(),
            last_seen_at: opt_time("last_seen_at", "hub_displays.last_seen_at")?,
            revoked_at: opt_time("revoked_at", "hub_displays.revoked_at")?,
        })
    }
}

/// Access to the `hub_displays` table.
pub struct Hubs<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Hubs<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Creates a display whose code can be redeemed until `expires`.
    /// [`StoreError::NotFound`] if the household does not exist.
    pub async fn create(
        &self,
        new: NewHubDisplay,
        expires: Timestamp,
        now: Timestamp,
    ) -> Result<(HubToken, HubDisplay), StoreError> {
        let code = HubToken::generate()?;
        sqlx::query(
            "INSERT INTO hub_displays (id, name, household_id, enrolled_by, code_hash, code_expires_at, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&new.id)
        .bind(&new.name)
        .bind(new.household_id.as_str())
        .bind(new.enrolled_by.as_str())
        .bind(code.0.hash())
        .bind(time::to_db(&expires))
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => conflict("hub display")(e),
        })?;
        let display = self
            .get(&new.id)
            .await?
            .ok_or(StoreError::Corrupt("hub_displays"))?;
        Ok((code, display))
    }

    /// Trades a valid, unused, unexpired code of a non-revoked display for
    /// the display's token. The code works once.
    pub async fn redeem(
        &self,
        code: &HubToken,
        now: Timestamp,
    ) -> Result<Option<(HubToken, HubDisplay)>, StoreError> {
        let Some(display): Option<HubDisplay> = sqlx::query_as(
            "SELECT * FROM hub_displays WHERE code_hash = ? AND revoked_at IS NULL AND token_hash IS NULL",
        )
        .bind(code.0.hash())
        .fetch_optional(self.pool)
        .await?
        else {
            return Ok(None);
        };
        if display.code_expires_at.is_none_or(|e| e <= now) {
            return Ok(None);
        }
        let token = HubToken::generate()?;
        let done = sqlx::query(
            "UPDATE hub_displays SET token_hash = ?, code_hash = NULL, code_expires_at = NULL, last_seen_at = ?
             WHERE id = ? AND code_hash = ? AND token_hash IS NULL AND revoked_at IS NULL",
        )
        .bind(token.0.hash())
        .bind(time::to_db(&now))
        .bind(&display.id)
        .bind(code.0.hash())
        .execute(self.pool)
        .await?;
        if done.rows_affected() != 1 {
            return Ok(None);
        }
        let display = self
            .get(&display.id)
            .await?
            .ok_or(StoreError::Corrupt("hub_displays"))?;
        Ok(Some((token, display)))
    }

    /// The non-revoked display for a cookie token.
    pub async fn by_token(&self, token: &HubToken) -> Result<Option<HubDisplay>, StoreError> {
        Ok(
            sqlx::query_as(
                "SELECT * FROM hub_displays WHERE token_hash = ? AND revoked_at IS NULL",
            )
            .bind(token.0.hash())
            .fetch_optional(self.pool)
            .await?,
        )
    }

    /// One display, revoked or not.
    pub async fn get(&self, id: &str) -> Result<Option<HubDisplay>, StoreError> {
        Ok(sqlx::query_as("SELECT * FROM hub_displays WHERE id = ?")
            .bind(id)
            .fetch_optional(self.pool)
            .await?)
    }

    /// Every display, oldest first.
    pub async fn list(&self) -> Result<Vec<HubDisplay>, StoreError> {
        Ok(
            sqlx::query_as("SELECT * FROM hub_displays ORDER BY created_at, id")
                .fetch_all(self.pool)
                .await?,
        )
    }

    /// Records use of the display.
    pub async fn touch(&self, id: &str, now: Timestamp) -> Result<(), StoreError> {
        sqlx::query("UPDATE hub_displays SET last_seen_at = ? WHERE id = ?")
            .bind(time::to_db(&now))
            .bind(id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Revokes the display: its code and token stop working. Returns false if
    /// unknown or already revoked.
    pub async fn revoke(&self, id: &str, now: Timestamp) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE hub_displays SET revoked_at = ?, code_hash = NULL, code_expires_at = NULL
             WHERE id = ? AND revoked_at IS NULL",
        )
        .bind(time::to_db(&now))
        .bind(id)
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use crate::members::tests::{at, parent, store};

    async fn setup(store: &Store) -> (MemberId, HouseholdId) {
        let now = at("2026-12-07T10:00:00Z");
        let admin = store.members().insert(parent(), now).await.unwrap().id;
        let h = HouseholdId::parse("h_home").unwrap();
        store.households().insert(&h, "Home", now).await.unwrap();
        (admin, h)
    }

    fn new(admin: &MemberId, h: &HouseholdId) -> NewHubDisplay {
        NewHubDisplay {
            id: "hub_1".into(),
            name: "Kitchen".into(),
            household_id: h.clone(),
            enrolled_by: admin.clone(),
        }
    }

    #[tokio::test]
    async fn code_works_once_then_the_token_finds_the_display() {
        let store = store().await;
        let (admin, h) = setup(&store).await;
        let t0 = at("2026-12-07T10:00:00Z");
        let (code, d) = store
            .hubs()
            .create(new(&admin, &h), at("2026-12-07T10:10:00Z"), t0)
            .await
            .unwrap();
        assert!(!d.enrolled);
        let t1 = at("2026-12-07T10:05:00Z");
        let (token, d) = store.hubs().redeem(&code, t1).await.unwrap().unwrap();
        assert!(d.enrolled);
        assert!(d.code_expires_at.is_none());
        assert!(store.hubs().redeem(&code, t1).await.unwrap().is_none());
        let found = store.hubs().by_token(&token).await.unwrap().unwrap();
        assert_eq!(found.household_id, h);
        assert!(store.hubs().by_token(&code).await.unwrap().is_none());
        assert!(store.hubs().revoke("hub_1", t1).await.unwrap());
        assert!(!store.hubs().revoke("hub_1", t1).await.unwrap());
        assert!(store.hubs().by_token(&token).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn expired_and_revoked_codes_are_refused() {
        let store = store().await;
        let (admin, h) = setup(&store).await;
        let t0 = at("2026-12-07T10:00:00Z");
        let (code, _) = store
            .hubs()
            .create(new(&admin, &h), at("2026-12-07T10:10:00Z"), t0)
            .await
            .unwrap();
        assert!(
            store
                .hubs()
                .redeem(&code, at("2026-12-07T10:10:00Z"))
                .await
                .unwrap()
                .is_none()
        );
        let mut other = new(&admin, &h);
        other.id = "hub_2".into();
        let (code2, _) = store
            .hubs()
            .create(other, at("2026-12-07T10:10:00Z"), t0)
            .await
            .unwrap();
        store.hubs().revoke("hub_2", t0).await.unwrap();
        assert!(store.hubs().redeem(&code2, t0).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn secrets_are_stored_hashed_and_unknown_household_is_refused() {
        let store = store().await;
        let (admin, h) = setup(&store).await;
        let t0 = at("2026-12-07T10:00:00Z");
        let (code, _) = store
            .hubs()
            .create(new(&admin, &h), at("2026-12-07T10:10:00Z"), t0)
            .await
            .unwrap();
        let (hash,): (String,) = sqlx::query_as("SELECT code_hash FROM hub_displays")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_ne!(hash, code.as_str());
        assert_eq!(hash.len(), 64);
        let mut bad = new(&admin, &h);
        bad.id = "hub_3".into();
        bad.household_id = HouseholdId::parse("h_none").unwrap();
        assert!(matches!(
            store.hubs().create(bad, t0, t0).await,
            Err(StoreError::NotFound)
        ));
    }
}
