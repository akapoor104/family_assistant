//! Enrolled devices: the only places PIN login works (DESIGN_SPEC section 3).
//!
//! Enrolling gives the browser a long-lived opaque token. Only its SHA-256
//! hash is stored, like session tokens, so a copy of the database cannot be
//! used as a device. Revoking a device ends its PIN sessions.

use fa_core::{MemberId, Timestamp};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteRow;
use sqlx::{FromRow, Row};

use crate::members::conflict;
use crate::sessions::SessionToken;
use crate::{StoreError, time};

/// The opaque device token held in the device cookie. Never printed.
pub struct DeviceToken(SessionToken);

impl DeviceToken {
    fn generate() -> Result<Self, StoreError> {
        SessionToken::generate().map(Self)
    }

    /// Wraps a token received from a cookie. Any string is accepted; an
    /// unknown token simply finds no device.
    #[must_use]
    pub fn from_cookie(value: &str) -> Self {
        Self(SessionToken::from_cookie(value))
    }

    /// The token text, for setting the cookie.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for DeviceToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceToken(..)")
    }
}

/// Whose device it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    /// Belongs to one member and offers only their profile.
    Personal,
    /// A family tablet: offers every profile allowed to use a PIN, and keeps
    /// no offline copy of anyone's data.
    Shared,
}

impl DeviceKind {
    fn to_db(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Shared => "shared",
        }
    }

    fn from_db(text: &str) -> Result<Self, StoreError> {
        match text {
            "personal" => Ok(Self::Personal),
            "shared" => Ok(Self::Shared),
            _ => Err(StoreError::Corrupt("devices.kind")),
        }
    }
}

/// An enrolled device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// `dev_` id.
    pub id: String,
    /// What the admin called it.
    pub name: String,
    /// Personal or shared.
    pub kind: DeviceKind,
    /// The owner of a personal device.
    pub member_id: Option<MemberId>,
    /// The admin who enrolled it, if they still exist.
    pub enrolled_by: Option<MemberId>,
    /// When it was enrolled.
    pub created_at: Timestamp,
    /// Last time the device was used for PIN login.
    pub last_seen_at: Timestamp,
    /// When it was revoked, if it was.
    pub revoked_at: Option<Timestamp>,
}

/// Fields for [`Devices::enrol`].
#[derive(Debug, Clone)]
pub struct NewDevice {
    /// `dev_` id chosen by the caller.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Personal or shared.
    pub kind: DeviceKind,
    /// Required for a personal device, not allowed for a shared one.
    pub member_id: Option<MemberId>,
    /// The admin enrolling it.
    pub enrolled_by: MemberId,
}

impl<'r> FromRow<'r, SqliteRow> for Device {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        let corrupt = |e: StoreError| sqlx::Error::Decode(Box::new(e));
        let member = |col: &'static str| -> Result<Option<MemberId>, sqlx::Error> {
            row.try_get::<Option<String>, _>(col)?
                .map(|v| MemberId::parse(v).map_err(|_| corrupt(StoreError::Corrupt("devices"))))
                .transpose()
        };
        let revoked: Option<String> = row.try_get("revoked_at")?;
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            kind: DeviceKind::from_db(row.try_get("kind")?).map_err(corrupt)?,
            member_id: member("member_id")?,
            enrolled_by: member("enrolled_by")?,
            created_at: time::from_db(row.try_get("created_at")?, "devices.created_at")
                .map_err(corrupt)?,
            last_seen_at: time::from_db(row.try_get("last_seen_at")?, "devices.last_seen_at")
                .map_err(corrupt)?,
            revoked_at: revoked
                .map(|t| time::from_db(&t, "devices.revoked_at"))
                .transpose()
                .map_err(corrupt)?,
        })
    }
}

/// Access to the `devices` table.
pub struct Devices<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Devices<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Enrols a device and returns its token for the cookie.
    /// [`StoreError::Invalid`] if the owner does not match the kind.
    pub async fn enrol(
        &self,
        new: NewDevice,
        now: Timestamp,
    ) -> Result<(DeviceToken, Device), StoreError> {
        if (new.kind == DeviceKind::Personal) != new.member_id.is_some() {
            return Err(StoreError::Invalid(
                "a personal device needs an owner and a shared one has none",
            ));
        }
        let token = DeviceToken::generate()?;
        let now_db = time::to_db(&now);
        sqlx::query(
            "INSERT INTO devices (id, name, kind, member_id, token_hash, enrolled_by, created_at, last_seen_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&new.id)
        .bind(&new.name)
        .bind(new.kind.to_db())
        .bind(new.member_id.as_ref().map(MemberId::as_str))
        .bind(token.0.hash())
        .bind(new.enrolled_by.as_str())
        .bind(&now_db)
        .bind(&now_db)
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => conflict("device")(e),
        })?;
        let device = self
            .get(&new.id)
            .await?
            .ok_or(StoreError::Corrupt("devices"))?;
        Ok((token, device))
    }

    /// The non-revoked device for a cookie token.
    pub async fn by_token(&self, token: &DeviceToken) -> Result<Option<Device>, StoreError> {
        Ok(
            sqlx::query_as("SELECT * FROM devices WHERE token_hash = ? AND revoked_at IS NULL")
                .bind(token.0.hash())
                .fetch_optional(self.pool)
                .await?,
        )
    }

    /// One device, revoked or not.
    pub async fn get(&self, id: &str) -> Result<Option<Device>, StoreError> {
        Ok(sqlx::query_as("SELECT * FROM devices WHERE id = ?")
            .bind(id)
            .fetch_optional(self.pool)
            .await?)
    }

    /// Every device, oldest first.
    pub async fn list(&self) -> Result<Vec<Device>, StoreError> {
        Ok(
            sqlx::query_as("SELECT * FROM devices ORDER BY created_at, id")
                .fetch_all(self.pool)
                .await?,
        )
    }

    /// Records use of the device.
    pub async fn touch(&self, id: &str, now: Timestamp) -> Result<(), StoreError> {
        sqlx::query("UPDATE devices SET last_seen_at = ? WHERE id = ?")
            .bind(time::to_db(&now))
            .bind(id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Revokes the device and ends the PIN sessions that came from it.
    /// Returns false if unknown or already revoked.
    pub async fn revoke(&self, id: &str, now: Timestamp) -> Result<bool, StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        let done =
            sqlx::query("UPDATE devices SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                .bind(time::to_db(&now))
                .bind(id)
                .execute(&mut *tx)
                .await?;
        if done.rows_affected() == 1 {
            sqlx::query("DELETE FROM sessions WHERE device_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(done.rows_affected() == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::members::tests::{at, parent, store};
    use crate::{NewSession, Store};

    async fn admin(store: &Store) -> MemberId {
        store
            .members()
            .insert(parent(), at("2026-12-07T10:00:00Z"))
            .await
            .unwrap()
            .id
    }

    fn tablet(admin: &MemberId) -> NewDevice {
        NewDevice {
            id: "dev_1".into(),
            name: "Kitchen tablet".into(),
            kind: DeviceKind::Shared,
            member_id: None,
            enrolled_by: admin.clone(),
        }
    }

    #[tokio::test]
    async fn enrol_find_touch_and_revoke() {
        let store = store().await;
        let admin = admin(&store).await;
        let t0 = at("2026-12-07T10:00:00Z");
        let t1 = at("2026-12-08T10:00:00Z");
        let (token, device) = store.devices().enrol(tablet(&admin), t0).await.unwrap();
        assert_eq!(token.as_str().len(), 43);
        assert_eq!(device.kind, DeviceKind::Shared);
        let cookie = DeviceToken::from_cookie(token.as_str());
        assert_eq!(
            store.devices().by_token(&cookie).await.unwrap(),
            Some(device.clone())
        );
        assert!(
            store
                .devices()
                .by_token(&DeviceToken::from_cookie("nope"))
                .await
                .unwrap()
                .is_none()
        );
        store.devices().touch("dev_1", t1).await.unwrap();
        assert_eq!(
            store
                .devices()
                .get("dev_1")
                .await
                .unwrap()
                .unwrap()
                .last_seen_at,
            t1
        );

        assert!(store.devices().revoke("dev_1", t1).await.unwrap());
        assert!(!store.devices().revoke("dev_1", t1).await.unwrap());
        assert!(store.devices().by_token(&cookie).await.unwrap().is_none());
        let kept = store.devices().get("dev_1").await.unwrap().unwrap();
        assert_eq!(kept.revoked_at, Some(t1));
        assert_eq!(store.devices().list().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn the_token_is_not_stored() {
        let store = store().await;
        let admin = admin(&store).await;
        let (token, _) = store
            .devices()
            .enrol(tablet(&admin), at("2026-12-07T10:00:00Z"))
            .await
            .unwrap();
        let (hash,): (String,) = sqlx::query_as("SELECT token_hash FROM devices")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_ne!(hash, token.as_str());
        assert_eq!(hash.len(), 64);
    }

    #[tokio::test]
    async fn personal_devices_need_an_owner() {
        let store = store().await;
        let admin = admin(&store).await;
        let now = at("2026-12-07T10:00:00Z");
        let mut bad = tablet(&admin);
        bad.kind = DeviceKind::Personal;
        assert!(matches!(
            store.devices().enrol(bad.clone(), now).await,
            Err(StoreError::Invalid(_))
        ));
        bad.member_id = Some(admin.clone());
        let (_, d) = store.devices().enrol(bad, now).await.unwrap();
        assert_eq!(d.member_id, Some(admin.clone()));
        let mut shared_with_owner = tablet(&admin);
        shared_with_owner.id = "dev_2".into();
        shared_with_owner.member_id = Some(admin);
        assert!(matches!(
            store.devices().enrol(shared_with_owner, now).await,
            Err(StoreError::Invalid(_))
        ));
    }

    #[tokio::test]
    async fn revoking_ends_the_devices_pin_sessions_only() {
        let store = store().await;
        let admin = admin(&store).await;
        let now = at("2026-12-07T10:00:00Z");
        let expires = at("2026-12-08T10:00:00Z");
        store.devices().enrol(tablet(&admin), now).await.unwrap();
        let new = || NewSession {
            member_id: admin.clone(),
            expires_at: expires,
            google_auth_at: None,
        };
        let (pin, _) = store
            .sessions()
            .create_for_device(new(), "dev_1", now)
            .await
            .unwrap();
        let (google, _) = store.sessions().create(new(), now).await.unwrap();
        assert_eq!(
            store.sessions().device_of(&pin).await.unwrap().as_deref(),
            Some("dev_1")
        );
        assert_eq!(store.sessions().device_of(&google).await.unwrap(), None);
        store.devices().revoke("dev_1", now).await.unwrap();
        assert!(store.sessions().find(&pin, now).await.unwrap().is_none());
        assert!(store.sessions().find(&google, now).await.unwrap().is_some());
    }
}
