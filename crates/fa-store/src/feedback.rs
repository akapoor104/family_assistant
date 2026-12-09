//! Comments and cheers left under a shared plugin screen (WP-6.7;
//! DATA_FORMATS section 9).
//!
//! Storage only: who may leave or read feedback is decided in `fa-server`
//! (CLAUDE.md rule 4).

use fa_core::{DataClass, MemberId, PluginId, Subject, Timestamp};
use sqlx::{Row, SqlitePool};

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

/// The feedback table.
pub struct Feedback<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Feedback<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Stores one. [`StoreError::NotFound`] if `from` is gone.
    pub async fn insert(&self, row: &FeedbackRow) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feedback (id, plugin, view, subject, from_member, kind, text, data_class, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&row.id)
        .bind(row.plugin.as_str())
        .bind(&row.view)
        .bind(row.subject.to_string())
        .bind(row.from.as_str())
        .bind(row.kind.as_str())
        .bind(&row.text)
        .bind(if row.data_class.is_sensitive() {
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
            "SELECT id, plugin, view, subject, from_member, kind, text, data_class, created_at
             FROM feedback WHERE plugin = ? AND view = ? AND subject = ?
             ORDER BY seq DESC LIMIT ?",
        )
        .bind(plugin.as_str())
        .bind(view)
        .bind(subject.to_string())
        .bind(i64::from(MAX_PAGE))
        .fetch_all(self.pool)
        .await?;
        rows.iter().map(row_of).collect()
    }
}

fn row_of(row: &sqlx::sqlite::SqliteRow) -> Result<FeedbackRow, StoreError> {
    let corrupt = StoreError::Corrupt;
    let class: String = row.try_get("data_class")?;
    Ok(FeedbackRow {
        id: row.try_get("id")?,
        plugin: PluginId::parse(row.try_get::<String, _>("plugin")?)
            .map_err(|_| corrupt("feedback.plugin"))?,
        view: row.try_get("view")?,
        subject: Subject::parse(&row.try_get::<String, _>("subject")?)
            .map_err(|_| corrupt("feedback.subject"))?,
        from: MemberId::parse(row.try_get::<String, _>("from_member")?)
            .map_err(|_| corrupt("feedback.from_member"))?,
        kind: FeedbackKind::parse(&row.try_get::<String, _>("kind")?)
            .ok_or(corrupt("feedback.kind"))?,
        text: row.try_get("text")?,
        data_class: if class == "sensitive" {
            DataClass::Sensitive
        } else {
            DataClass::Personal
        },
        at: time::from_db(&row.try_get::<String, _>("created_at")?, "feedback.at")?,
    })
}
