//! The `sessions` table: server-side sessions behind an opaque cookie.
//!
//! The browser holds a random 256-bit token. Only its SHA-256 hash is
//! stored, so a copy of the database cannot be used to sign in.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fa_core::{MemberId, Timestamp};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteRow;
use sqlx::{FromRow, Row};
use zeroize::Zeroizing;

use crate::{StoreError, time};

const TOKEN_BYTES: usize = 32;

/// The opaque session token sent to the browser. Never printed.
pub struct SessionToken(Zeroizing<String>);

impl SessionToken {
    pub(crate) fn generate() -> Result<Self, StoreError> {
        let mut bytes = Zeroizing::new([0u8; TOKEN_BYTES]);
        getrandom::fill(bytes.as_mut()).map_err(|_| StoreError::Random)?;
        Ok(Self(Zeroizing::new(URL_SAFE_NO_PAD.encode(*bytes))))
    }

    /// Wraps a token received from a cookie. Any string is accepted; an
    /// unknown token simply finds no session.
    #[must_use]
    pub fn from_cookie(value: &str) -> Self {
        Self(Zeroizing::new(value.to_owned()))
    }

    /// The token text, for setting the cookie.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn hash(&self) -> String {
        let digest = Sha256::digest(self.0.as_bytes());
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl std::fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionToken(..)")
    }
}

/// A live session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// Who is signed in.
    pub member_id: MemberId,
    /// When the session started.
    pub created_at: Timestamp,
    /// Last request seen on it.
    pub last_seen_at: Timestamp,
    /// When it stops working.
    pub expires_at: Timestamp,
    /// Last Google sign-in on this session; `None` for PIN sessions.
    pub google_auth_at: Option<Timestamp>,
}

/// Fields for [`Sessions::create`].
#[derive(Debug, Clone)]
pub struct NewSession {
    /// Who is signing in.
    pub member_id: MemberId,
    /// When it stops working.
    pub expires_at: Timestamp,
    /// Set when the session comes from a Google sign-in.
    pub google_auth_at: Option<Timestamp>,
}

impl<'r> FromRow<'r, SqliteRow> for Session {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        let corrupt = |e: StoreError| sqlx::Error::Decode(Box::new(e));
        let google: Option<String> = row.try_get("google_auth_at")?;
        Ok(Self {
            member_id: MemberId::parse(row.try_get::<String, _>("member_id")?)
                .map_err(|_| corrupt(StoreError::Corrupt("sessions.member_id")))?,
            created_at: time::from_db(row.try_get("created_at")?, "sessions.created_at")
                .map_err(corrupt)?,
            last_seen_at: time::from_db(row.try_get("last_seen_at")?, "sessions.last_seen_at")
                .map_err(corrupt)?,
            expires_at: time::from_db(row.try_get("expires_at")?, "sessions.expires_at")
                .map_err(corrupt)?,
            google_auth_at: google
                .map(|t| time::from_db(&t, "sessions.google_auth_at"))
                .transpose()
                .map_err(corrupt)?,
        })
    }
}

/// Access to the `sessions` table.
pub struct Sessions<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Sessions<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Starts a session and returns its new token.
    pub async fn create(
        &self,
        new: NewSession,
        now: Timestamp,
    ) -> Result<(SessionToken, Session), StoreError> {
        self.insert(new, None, now).await
    }

    /// Starts a PIN session that came from the enrolled device `device_id`.
    /// Revoking the device ends it.
    pub async fn create_for_device(
        &self,
        new: NewSession,
        device_id: &str,
        now: Timestamp,
    ) -> Result<(SessionToken, Session), StoreError> {
        self.insert(new, Some(device_id), now).await
    }

    /// The device a session came from, if it is a PIN session.
    pub async fn device_of(&self, token: &SessionToken) -> Result<Option<String>, StoreError> {
        let row: Option<(Option<String>,)> =
            sqlx::query_as("SELECT device_id FROM sessions WHERE token_hash = ?")
                .bind(token.hash())
                .fetch_optional(self.pool)
                .await?;
        Ok(row.and_then(|(d,)| d))
    }

    async fn insert(
        &self,
        new: NewSession,
        device_id: Option<&str>,
        now: Timestamp,
    ) -> Result<(SessionToken, Session), StoreError> {
        let token = SessionToken::generate()?;
        let now_db = time::to_db(&now);
        sqlx::query(
            "INSERT INTO sessions (token_hash, member_id, created_at, last_seen_at, expires_at, google_auth_at, device_id)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(token.hash())
        .bind(new.member_id.as_str())
        .bind(&now_db)
        .bind(&now_db)
        .bind(time::to_db(&new.expires_at))
        .bind(new.google_auth_at.as_ref().map(time::to_db))
        .bind(device_id)
        .execute(self.pool)
        .await?;
        let session = Session {
            member_id: new.member_id,
            created_at: now,
            last_seen_at: now,
            expires_at: new.expires_at,
            google_auth_at: new.google_auth_at,
        };
        Ok((token, session))
    }

    /// Finds the session for a token, or `None` if unknown or expired at `now`.
    pub async fn find(
        &self,
        token: &SessionToken,
        now: Timestamp,
    ) -> Result<Option<Session>, StoreError> {
        Ok(
            sqlx::query_as("SELECT * FROM sessions WHERE token_hash = ? AND expires_at > ?")
                .bind(token.hash())
                .bind(time::to_db(&now))
                .fetch_optional(self.pool)
                .await?,
        )
    }

    /// Records activity and moves the expiry (sliding sessions). Returns false
    /// if the session is unknown or already expired.
    pub async fn touch(
        &self,
        token: &SessionToken,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Result<bool, StoreError> {
        let now_db = time::to_db(&now);
        let done = sqlx::query(
            "UPDATE sessions SET last_seen_at = ?, expires_at = ? WHERE token_hash = ? AND expires_at > ?",
        )
        .bind(&now_db)
        .bind(time::to_db(&expires_at))
        .bind(token.hash())
        .bind(&now_db)
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Records a fresh Google sign-in on an existing session, as required
    /// before sensitive actions. Returns false if unknown or expired.
    pub async fn mark_google_auth(
        &self,
        token: &SessionToken,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let now_db = time::to_db(&now);
        let done = sqlx::query(
            "UPDATE sessions SET google_auth_at = ?, last_seen_at = ? WHERE token_hash = ? AND expires_at > ?",
        )
        .bind(&now_db)
        .bind(&now_db)
        .bind(token.hash())
        .bind(&now_db)
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Ends one session (sign-out). Returns false if it did not exist.
    pub async fn revoke(&self, token: &SessionToken) -> Result<bool, StoreError> {
        let done = sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(token.hash())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Ends every session of a member. Returns how many were ended.
    pub async fn revoke_member(&self, member_id: &MemberId) -> Result<u64, StoreError> {
        let done = sqlx::query("DELETE FROM sessions WHERE member_id = ?")
            .bind(member_id.as_str())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected())
    }

    /// Deletes sessions expired at `now`. Returns how many were deleted.
    pub async fn delete_expired(&self, now: Timestamp) -> Result<u64, StoreError> {
        let done = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
            .bind(time::to_db(&now))
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::members::tests::{at, parent, store};

    fn new_session(expires: &str) -> NewSession {
        NewSession {
            member_id: MemberId::parse("m_parent1").unwrap(),
            expires_at: at(expires),
            google_auth_at: Some(at("2026-12-06T10:00:00Z")),
        }
    }

    #[tokio::test]
    async fn create_find_touch_and_expire() {
        let store = store().await;
        let now = at("2026-12-06T10:00:00Z");
        store.members().insert(parent(), now).await.unwrap();
        let (token, session) = store
            .sessions()
            .create(new_session("2026-12-06T12:00:00Z"), now)
            .await
            .unwrap();
        assert_eq!(token.as_str().len(), 43);
        let cookie = SessionToken::from_cookie(token.as_str());
        assert_eq!(
            store.sessions().find(&cookie, now).await.unwrap(),
            Some(session)
        );

        let later = at("2026-12-06T11:30:00Z");
        assert!(
            store
                .sessions()
                .touch(&cookie, later, at("2026-12-06T13:30:00Z"))
                .await
                .unwrap()
        );
        let at_old_expiry = at("2026-12-06T12:30:00Z");
        let s = store
            .sessions()
            .find(&cookie, at_old_expiry)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(s.last_seen_at, later);

        let after = at("2026-12-06T13:30:00Z");
        assert!(
            store
                .sessions()
                .find(&cookie, after)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            !store
                .sessions()
                .touch(&cookie, after, at("2026-12-07T00:00:00Z"))
                .await
                .unwrap()
        );
        assert_eq!(store.sessions().delete_expired(after).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn only_the_token_hash_is_stored() {
        let store = store().await;
        let now = at("2026-12-06T10:00:00Z");
        store.members().insert(parent(), now).await.unwrap();
        let (token, _) = store
            .sessions()
            .create(new_session("2026-12-06T12:00:00Z"), now)
            .await
            .unwrap();
        let (stored,): (String,) = sqlx::query_as("SELECT token_hash FROM sessions")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_ne!(stored, token.as_str());
        assert_eq!(stored.len(), 64);
        assert_eq!(format!("{token:?}"), "SessionToken(..)");
        let bogus = SessionToken::from_cookie(&stored);
        assert!(store.sessions().find(&bogus, now).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn revoke_and_member_cascade() {
        let store = store().await;
        let now = at("2026-12-06T10:00:00Z");
        let m = store.members().insert(parent(), now).await.unwrap();
        let (a, _) = store
            .sessions()
            .create(new_session("2026-12-07T00:00:00Z"), now)
            .await
            .unwrap();
        let (b, _) = store
            .sessions()
            .create(new_session("2026-12-07T00:00:00Z"), now)
            .await
            .unwrap();
        let (_c, _) = store
            .sessions()
            .create(new_session("2026-12-07T00:00:00Z"), now)
            .await
            .unwrap();
        assert!(store.sessions().revoke(&a).await.unwrap());
        assert!(!store.sessions().revoke(&a).await.unwrap());
        assert!(
            store
                .sessions()
                .mark_google_auth(&b, at("2026-12-06T11:00:00Z"))
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .sessions()
                .find(&b, now)
                .await
                .unwrap()
                .unwrap()
                .google_auth_at,
            Some(at("2026-12-06T11:00:00Z"))
        );
        assert!(store.members().delete(&m.id).await.unwrap());
        assert_eq!(store.sessions().revoke_member(&m.id).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn session_for_unknown_member_is_refused() {
        let store = store().await;
        let err = store
            .sessions()
            .create(
                new_session("2026-12-07T00:00:00Z"),
                at("2026-12-06T10:00:00Z"),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, StoreError::Database(_)), "{err:?}");
    }
}
