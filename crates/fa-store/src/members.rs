//! The `members` table.

use fa_core::{MemberId, Mode, Role, Timestamp};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteRow;
use sqlx::{FromRow, Row};

use crate::{StoreError, time};

/// A family member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// `m_` id.
    pub id: MemberId,
    /// Display name.
    pub name: String,
    /// What the member may do.
    pub role: Role,
    /// How the interface looks for them.
    pub mode: Mode,
    /// Birth year, used for age-dependent rules such as turning 13.
    pub birth_year: Option<i32>,
    /// Parent, grandparent, child or other, when an admin has said so.
    pub generation: Option<Generation>,
    /// Lower-cased Google account email on the sign-in allow-list.
    pub email: Option<String>,
    /// Google OpenID Connect subject, recorded at first sign-in.
    pub google_subject: Option<String>,
    /// PIN hash as produced by the server. The store never sees a PIN.
    pub pin_hash: Option<String>,
    /// When the member was added.
    pub created_at: Timestamp,
    /// When the row last changed.
    pub updated_at: Timestamp,
}

/// Which generation of the family a member belongs to. Decides the
/// `parents` and `grandparents` sharing audiences when set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Generation {
    /// A parent of the family's children.
    Parent,
    /// A grandparent.
    Grandparent,
    /// A child.
    Child,
    /// Anyone else (an aunt, a carer).
    Other,
}

impl Generation {
    /// The stored and API name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Parent => "parent",
            Self::Grandparent => "grandparent",
            Self::Child => "child",
            Self::Other => "other",
        }
    }

    /// The generation called `text`, if any.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "parent" => Some(Self::Parent),
            "grandparent" => Some(Self::Grandparent),
            "child" => Some(Self::Child),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}

/// Fields for [`Members::insert`].
#[derive(Debug, Clone)]
pub struct NewMember {
    /// `m_` id chosen by the caller.
    pub id: MemberId,
    /// Display name.
    pub name: String,
    /// Role.
    pub role: Role,
    /// Interface mode.
    pub mode: Mode,
    /// Birth year, if known.
    pub birth_year: Option<i32>,
    /// Google account email for sign-in; stored lower-cased.
    pub email: Option<String>,
}

fn role_to_db(role: Role) -> &'static str {
    match role {
        Role::Admin => "admin",
        Role::Adult => "adult",
        Role::Child => "child",
    }
}

fn role_from_db(text: &str) -> Result<Role, StoreError> {
    match text {
        "admin" => Ok(Role::Admin),
        "adult" => Ok(Role::Adult),
        "child" => Ok(Role::Child),
        _ => Err(StoreError::Corrupt("members.role")),
    }
}

fn mode_to_db(mode: Mode) -> &'static str {
    match mode {
        Mode::Standard => "standard",
        Mode::Kid => "kid",
        Mode::Senior => "senior",
        Mode::Hub => "hub",
    }
}

fn mode_from_db(text: &str) -> Result<Mode, StoreError> {
    match text {
        "standard" => Ok(Mode::Standard),
        "kid" => Ok(Mode::Kid),
        "senior" => Ok(Mode::Senior),
        "hub" => Ok(Mode::Hub),
        _ => Err(StoreError::Corrupt("members.mode")),
    }
}

fn normalise_email(email: &str) -> String {
    email.trim().to_lowercase()
}

impl<'r> FromRow<'r, SqliteRow> for Member {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        let corrupt = |e: StoreError| sqlx::Error::Decode(Box::new(e));
        Ok(Self {
            id: MemberId::parse(row.try_get::<String, _>("id")?)
                .map_err(|_| corrupt(StoreError::Corrupt("members.id")))?,
            name: row.try_get("name")?,
            role: role_from_db(row.try_get("role")?).map_err(corrupt)?,
            mode: mode_from_db(row.try_get("mode")?).map_err(corrupt)?,
            birth_year: row.try_get("birth_year")?,
            generation: match row.try_get::<Option<String>, _>("generation")? {
                None => None,
                Some(text) => Some(
                    Generation::parse(&text)
                        .ok_or_else(|| corrupt(StoreError::Corrupt("members.generation")))?,
                ),
            },
            email: row.try_get("email")?,
            google_subject: row.try_get("google_subject")?,
            pin_hash: row.try_get("pin_hash")?,
            created_at: time::from_db(row.try_get("created_at")?, "members.created_at")
                .map_err(corrupt)?,
            updated_at: time::from_db(row.try_get("updated_at")?, "members.updated_at")
                .map_err(corrupt)?,
        })
    }
}

/// Maps a unique-constraint failure to [`StoreError::Conflict`].
pub(crate) fn conflict(what: &'static str) -> impl FnOnce(sqlx::Error) -> StoreError {
    move |e| match e.as_database_error() {
        Some(db) if db.is_unique_violation() => StoreError::Conflict(what),
        _ => StoreError::Database(e),
    }
}

/// Access to the `members` table.
pub struct Members<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Members<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Adds a member. Fails with [`StoreError::Conflict`] if the id or email
    /// is taken.
    pub async fn insert(&self, new: NewMember, now: Timestamp) -> Result<Member, StoreError> {
        let now_db = time::to_db(&now);
        let email = new.email.as_deref().map(normalise_email);
        sqlx::query(
            "INSERT INTO members (id, name, role, mode, birth_year, email, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(new.id.as_str())
        .bind(&new.name)
        .bind(role_to_db(new.role))
        .bind(mode_to_db(new.mode))
        .bind(new.birth_year)
        .bind(&email)
        .bind(&now_db)
        .bind(&now_db)
        .execute(self.pool)
        .await
        .map_err(conflict("member id or email"))?;
        self.get(&new.id)
            .await?
            .ok_or(StoreError::Corrupt("members"))
    }

    /// Looks a member up by id.
    pub async fn get(&self, id: &MemberId) -> Result<Option<Member>, StoreError> {
        Ok(sqlx::query_as("SELECT * FROM members WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(self.pool)
            .await?)
    }

    /// Looks a member up by sign-in email, ignoring case.
    pub async fn by_email(&self, email: &str) -> Result<Option<Member>, StoreError> {
        Ok(sqlx::query_as("SELECT * FROM members WHERE email = ?")
            .bind(normalise_email(email))
            .fetch_optional(self.pool)
            .await?)
    }

    /// Looks a member up by Google subject.
    pub async fn by_google_subject(&self, subject: &str) -> Result<Option<Member>, StoreError> {
        Ok(
            sqlx::query_as("SELECT * FROM members WHERE google_subject = ?")
                .bind(subject)
                .fetch_optional(self.pool)
                .await?,
        )
    }

    /// All members, ordered by id.
    pub async fn list(&self) -> Result<Vec<Member>, StoreError> {
        Ok(sqlx::query_as("SELECT * FROM members ORDER BY id")
            .fetch_all(self.pool)
            .await?)
    }

    /// Records the Google subject at first sign-in. Returns false if no such
    /// member.
    pub async fn set_google_subject(
        &self,
        id: &MemberId,
        subject: &str,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done =
            sqlx::query("UPDATE members SET google_subject = ?, updated_at = ? WHERE id = ?")
                .bind(subject)
                .bind(time::to_db(&now))
                .bind(id.as_str())
                .execute(self.pool)
                .await
                .map_err(conflict("google subject"))?;
        Ok(done.rows_affected() == 1)
    }

    /// Sets or clears the PIN hash. Returns false if no such member.
    pub async fn set_pin_hash(
        &self,
        id: &MemberId,
        pin_hash: Option<&str>,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query("UPDATE members SET pin_hash = ?, updated_at = ? WHERE id = ?")
            .bind(pin_hash)
            .bind(time::to_db(&now))
            .bind(id.as_str())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Changes the interface mode. Returns false if no such member.
    pub async fn set_mode(
        &self,
        id: &MemberId,
        mode: Mode,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query("UPDATE members SET mode = ?, updated_at = ? WHERE id = ?")
            .bind(mode_to_db(mode))
            .bind(time::to_db(&now))
            .bind(id.as_str())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Sets or clears the generation. Returns false if no such member.
    pub async fn set_generation(
        &self,
        id: &MemberId,
        generation: Option<Generation>,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query("UPDATE members SET generation = ?, updated_at = ? WHERE id = ?")
            .bind(generation.map(Generation::as_str))
            .bind(time::to_db(&now))
            .bind(id.as_str())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Changes the role. The caller enforces the rules (a child profile is
    /// never converted here). Returns false if no such member.
    pub async fn set_role(
        &self,
        id: &MemberId,
        role: Role,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query("UPDATE members SET role = ?, updated_at = ? WHERE id = ?")
            .bind(role_to_db(role))
            .bind(time::to_db(&now))
            .bind(id.as_str())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Removes a member and, through the foreign key, their sessions.
    /// Returns false if no such member.
    pub async fn delete(&self, id: &MemberId) -> Result<bool, StoreError> {
        let done = sqlx::query("DELETE FROM members WHERE id = ?")
            .bind(id.as_str())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{MasterKey, Store};
    use chrono::DateTime;

    pub(crate) fn at(text: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(text).unwrap()
    }

    pub(crate) fn parent() -> NewMember {
        NewMember {
            id: MemberId::parse("m_parent1").unwrap(),
            name: "Parent One".into(),
            role: Role::Admin,
            mode: Mode::Standard,
            birth_year: Some(1971),
            email: Some(" Parent.One@Example.com ".into()),
        }
    }

    pub(crate) async fn store() -> Store {
        Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn insert_get_and_lookups() {
        let store = store().await;
        let now = at("2026-12-06T10:00:00+00:00");
        let m = store.members().insert(parent(), now).await.unwrap();
        assert_eq!(m.email.as_deref(), Some("parent.one@example.com"));
        assert_eq!(m.role, Role::Admin);
        assert_eq!(m.created_at, now);
        assert_eq!(store.members().get(&m.id).await.unwrap(), Some(m.clone()));
        assert_eq!(
            store
                .members()
                .by_email("PARENT.ONE@example.com")
                .await
                .unwrap(),
            Some(m.clone())
        );
        assert!(
            store
                .members()
                .by_email("other@example.com")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(store.members().list().await.unwrap(), vec![m]);
    }

    #[tokio::test]
    async fn duplicate_id_or_email_is_a_conflict() {
        let store = store().await;
        let now = at("2026-12-06T10:00:00Z");
        store.members().insert(parent(), now).await.unwrap();
        let err = store.members().insert(parent(), now).await.unwrap_err();
        assert!(matches!(err, StoreError::Conflict(_)), "{err:?}");
        let mut other = parent();
        other.id = MemberId::parse("m_parent2").unwrap();
        other.email = Some("parent.one@EXAMPLE.com".into());
        let err = store.members().insert(other, now).await.unwrap_err();
        assert!(matches!(err, StoreError::Conflict(_)), "{err:?}");
    }

    #[tokio::test]
    async fn updates_change_fields_and_timestamp() {
        let store = store().await;
        let m = store
            .members()
            .insert(parent(), at("2026-12-06T10:00:00Z"))
            .await
            .unwrap();
        let later = at("2026-12-06T11:00:00Z");
        assert!(
            store
                .members()
                .set_google_subject(&m.id, "sub-123", later)
                .await
                .unwrap()
        );
        assert!(
            store
                .members()
                .set_pin_hash(&m.id, Some("$argon2id$..."), later)
                .await
                .unwrap()
        );
        assert!(
            store
                .members()
                .set_mode(&m.id, Mode::Senior, later)
                .await
                .unwrap()
        );
        let got = store
            .members()
            .by_google_subject("sub-123")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.mode, Mode::Senior);
        assert_eq!(got.pin_hash.as_deref(), Some("$argon2id$..."));
        assert_eq!(got.updated_at, later);
        let missing = MemberId::parse("m_nobody").unwrap();
        assert!(
            !store
                .members()
                .set_mode(&missing, Mode::Kid, later)
                .await
                .unwrap()
        );
        assert!(store.members().delete(&m.id).await.unwrap());
        assert!(store.members().get(&m.id).await.unwrap().is_none());
    }
}
