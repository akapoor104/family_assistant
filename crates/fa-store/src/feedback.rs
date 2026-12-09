//! Comments and cheers left under a shared plugin screen (WP-6.7;
//! DATA_FORMATS section 9).
//!
//! Storage only: who may leave or read feedback is decided in `fa-server`
//! (CLAUDE.md rule 4).

use fa_core::{DataClass, MemberId, PluginId, Subject, Timestamp};
use sqlx::{Row, SqlitePool};

use crate::crypto::FieldCipher;
use crate::{StoreError, time};

/// Longest comment, in characters (the feedback schema's `text`).
pub const MAX_TEXT: usize = 1000;

/// Most rows one [`Feedback::list`] call returns.
pub const MAX_PAGE: u32 = 200;

/// What was left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackKind {
    /// Words.
    Comment,
    /// A cheer, no text.
    Cheer,
}

impl FeedbackKind {
    /// The stored and API text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Cheer => "cheer",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "comment" => Some(Self::Comment),
            "cheer" => Some(Self::Cheer),
            _ => None,
        }
    }
}

/// A stored comment or cheer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackRow {
    /// `fb_` id.
    pub id: String,
    /// The plugin whose screen it was left on.
    pub plugin: PluginId,
    /// The view.
    pub view: String,
    /// Whose data the screen showed.
    pub subject: Subject,
    /// Who left it.
    pub from: MemberId,
    /// Comment or cheer.
    pub kind: FeedbackKind,
    /// The comment; empty for a cheer.
    pub text: String,
    /// `personal`, or `sensitive` for a money or health plugin.
    pub data_class: DataClass,
    /// When.
    pub at: Timestamp,
}

/// Additional data binding a sealed comment to its row.
pub(crate) fn aad(id: &str) -> Vec<u8> {
    let mut aad = b"feedback\0".to_vec();
    aad.extend_from_slice(id.as_bytes());
    aad
}

/// The feedback table. A sensitive comment's text is sealed at rest with the
/// records key; the plain `text` column is then empty.
pub struct Feedback<'a> {
    pool: &'a SqlitePool,
    cipher: &'a FieldCipher,
}

impl<'a> Feedback<'a> {
    pub(crate) fn new(pool: &'a SqlitePool, cipher: &'a FieldCipher) -> Self {
        Self { pool, cipher }
    }

    /// Stores one. [`StoreError::NotFound`] if `from` is gone.
    pub async fn insert(&self, row: &FeedbackRow) -> Result<(), StoreError> {
        let sensitive = row.data_class.is_sensitive();
        let (text, sealed) = if sensitive && !row.text.is_empty() {
            (
                "",
                Some(self.cipher.seal(row.text.as_bytes(), &aad(&row.id))?),
            )
        } else {
            (row.text.as_str(), None)
        };
        sqlx::query(
            "INSERT INTO feedback (id, plugin, view, subject, from_member, kind, text, text_sealed, data_class, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&row.id)
        .bind(row.plugin.as_str())
        .bind(&row.view)
        .bind(row.subject.to_string())
        .bind(row.from.as_str())
        .bind(row.kind.as_str())
        .bind(text)
        .bind(sealed)
        .bind(if sensitive {
            "sensitive"
        } else {
            "personal"
        })
        .bind(time::to_db(&row.at))
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => StoreError::Database(e),
        })?;
        Ok(())
    }

    /// What was left on one screen, newest first (at most [`MAX_PAGE`]).
    pub async fn list(
        &self,
        plugin: &PluginId,
        view: &str,
        subject: &Subject,
    ) -> Result<Vec<FeedbackRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, plugin, view, subject, from_member, kind, text, text_sealed, data_class, created_at
             FROM feedback WHERE plugin = ? AND view = ? AND subject = ?
             ORDER BY seq DESC LIMIT ?",
        )
        .bind(plugin.as_str())
        .bind(view)
        .bind(subject.to_string())
        .bind(i64::from(MAX_PAGE))
        .fetch_all(self.pool)
        .await?;
        rows.iter().map(|row| self.row_of(row)).collect()
    }

    fn row_of(&self, row: &sqlx::sqlite::SqliteRow) -> Result<FeedbackRow, StoreError> {
        let id: String = row.try_get("id")?;
        let sealed: Option<Vec<u8>> = row.try_get("text_sealed")?;
        let text = match sealed {
            Some(sealed) => String::from_utf8(self.cipher.open(&sealed, &aad(&id))?.to_vec())
                .map_err(|_| StoreError::Corrupt("feedback.text_sealed"))?,
            None => row.try_get("text")?,
        };
        row_of(row, id, text)
    }
}

fn row_of(
    row: &sqlx::sqlite::SqliteRow,
    id: String,
    text: String,
) -> Result<FeedbackRow, StoreError> {
    let corrupt = StoreError::Corrupt;
    let class: String = row.try_get("data_class")?;
    Ok(FeedbackRow {
        id,
        plugin: PluginId::parse(row.try_get::<String, _>("plugin")?)
            .map_err(|_| corrupt("feedback.plugin"))?,
        view: row.try_get("view")?,
        subject: Subject::parse(&row.try_get::<String, _>("subject")?)
            .map_err(|_| corrupt("feedback.subject"))?,
        from: MemberId::parse(row.try_get::<String, _>("from_member")?)
            .map_err(|_| corrupt("feedback.from_member"))?,
        kind: FeedbackKind::parse(&row.try_get::<String, _>("kind")?)
            .ok_or(corrupt("feedback.kind"))?,
        text,
        data_class: if class == "sensitive" {
            DataClass::Sensitive
        } else {
            DataClass::Personal
        },
        at: time::from_db(&row.try_get::<String, _>("created_at")?, "feedback.at")?,
    })
}

#[cfg(test)]
mod tests {
    use fa_core::{Mode, Role};

    use super::*;
    use crate::{MasterKey, NewMember, Store};

    fn at() -> Timestamp {
        chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap()
    }

    fn row(id: &str, class: DataClass, text: &str) -> FeedbackRow {
        FeedbackRow {
            id: id.into(),
            plugin: PluginId::parse("health-coach").unwrap(),
            view: "home".into(),
            subject: Subject::parse("m_kid").unwrap(),
            from: MemberId::parse("m_mom").unwrap(),
            kind: FeedbackKind::Comment,
            text: text.into(),
            data_class: class,
            at: at(),
        }
    }

    #[tokio::test]
    async fn a_sensitive_comment_is_sealed_at_rest() {
        let store = Store::open_in_memory(&MasterKey::from_bytes([5; 32]))
            .await
            .unwrap();
        store
            .members()
            .insert(
                NewMember {
                    id: MemberId::parse("m_mom").unwrap(),
                    name: "mom".into(),
                    role: Role::Adult,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: None,
                },
                at(),
            )
            .await
            .unwrap();
        let fb = store.feedback();
        fb.insert(&row("fb_1", DataClass::Sensitive, "Walked every day"))
            .await
            .unwrap();
        fb.insert(&row("fb_2", DataClass::Personal, "Nice list"))
            .await
            .unwrap();

        let raw: Vec<(String, String, Option<Vec<u8>>)> =
            sqlx::query_as("SELECT id, text, text_sealed FROM feedback ORDER BY id")
                .fetch_all(store.pool())
                .await
                .unwrap();
        assert_eq!(raw[0].1, "", "no plain text for a sensitive comment");
        let sealed = raw[0].2.as_ref().unwrap();
        assert!(!sealed.windows(6).any(|w| w == b"Walked"));
        assert_eq!(raw[1].1, "Nice list");
        assert!(raw[1].2.is_none());

        let listed = fb
            .list(
                &PluginId::parse("health-coach").unwrap(),
                "home",
                &Subject::parse("m_kid").unwrap(),
            )
            .await
            .unwrap();
        let texts: Vec<&str> = listed.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["Nice list", "Walked every day"]);
    }
}
