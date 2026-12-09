//! The decision gateway's job queue (WP-4.1). `fa-gateway` owns the logic.
//!
//! A job is one `decide.generate` or `decide.research` request. Its prompt
//! and its result are sealed when the job is personal or sensitive, bound to
//! the job id and subject so a copy in another row fails to open. Timestamps
//! and the state are plain so the worker's queries can work.

use fa_core::{DataClass, MemberId, PluginId, RequestId, Subject, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Row, SqlitePool, sqlite::SqliteRow};

use crate::crypto::FieldCipher;
use crate::{StoreError, time};

/// What a job asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// `decide.generate`.
    Generate,
    /// `decide.research`.
    Research,
}

impl JobKind {
    fn name(self) -> &'static str {
        match self {
            Self::Generate => "generate",
            Self::Research => "research",
        }
    }
}

/// Where a job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    /// Waiting for the worker.
    Queued,
    /// The worker took it (a restart makes it runnable again).
    Running,
    /// Finished, with a result or a reason.
    Done,
}

/// One cited web page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSource {
    /// Page title.
    pub title: String,
    /// Page address.
    pub url: String,
}

/// A finished job's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobResult {
    /// The text.
    pub text: String,
    /// Cited sources, if any.
    pub sources: Vec<JobSource>,
}

/// Fields for [`Jobs::insert`].
#[derive(Debug, Clone)]
pub struct NewJob {
    /// `req_` id.
    pub id: RequestId,
    /// The requesting plugin.
    pub plugin: PluginId,
    /// Whose data (`ctx.subject`).
    pub subject: Subject,
    /// The signed-in member who triggered it, if any.
    pub viewer: Option<MemberId>,
    /// Generate or research.
    pub kind: JobKind,
    /// The plugin's label.
    pub data_class: DataClass,
    /// The plugin's `tag`.
    pub tag: Option<String>,
    /// The validated `opts` JSON.
    pub opts: Value,
    /// The prompt or question. Sealed unless public.
    pub prompt: String,
}

/// A job as stored (prompt and result opened).
#[derive(Debug, Clone, PartialEq)]
pub struct DecideJob {
    /// `req_` id.
    pub id: RequestId,
    /// The requesting plugin.
    pub plugin: PluginId,
    /// Whose data.
    pub subject: Subject,
    /// Who triggered it.
    pub viewer: Option<MemberId>,
    /// Generate or research.
    pub kind: JobKind,
    /// The plugin's label.
    pub data_class: DataClass,
    /// The plugin's tag.
    pub tag: Option<String>,
    /// The `opts` JSON.
    pub opts: Value,
    /// The prompt or question.
    pub prompt: String,
    /// Where it is.
    pub state: JobState,
    /// Whether there is an answer (when done).
    pub ok: Option<bool>,
    /// `unavailable` or `failed` (when done without an answer).
    pub reason: Option<String>,
    /// The answer (when done with one).
    pub result: Option<JobResult>,
    /// When it was queued.
    pub created_at: Timestamp,
    /// When the result was handed to the bus.
    pub delivered_at: Option<Timestamp>,
}

macro_rules! select {
    ($tail:literal) => {
        concat!(
            "SELECT id, plugin, subject, viewer, kind, data_class, tag, opts, prompt, ",
            "prompt_sealed, state, ok, reason, result, result_sealed, created_at, delivered_at ",
            $tail
        )
    };
}

pub(crate) fn aad(id: &str, subject: &str) -> Vec<u8> {
    format!("decide_jobs\u{1f}{id}\u{1f}{subject}").into_bytes()
}

fn class_str(c: DataClass) -> &'static str {
    match c {
        DataClass::Public => "public",
        DataClass::Personal => "personal",
        DataClass::Sensitive => "sensitive",
    }
}

/// Job rows.
pub struct Jobs<'a> {
    pool: &'a SqlitePool,
    cipher: &'a FieldCipher,
}

impl<'a> Jobs<'a> {
    pub(crate) fn new(pool: &'a SqlitePool, cipher: &'a FieldCipher) -> Self {
        Self { pool, cipher }
    }

    /// Queues a job.
    pub async fn insert(&self, job: &NewJob, now: Timestamp) -> Result<(), StoreError> {
        let (prompt, sealed) = if job.data_class == DataClass::Public {
            (Some(job.prompt.clone()), None)
        } else {
            let aad = aad(job.id.as_str(), job.subject.as_str());
            (None, Some(self.cipher.seal(job.prompt.as_bytes(), &aad)?))
        };
        sqlx::query(
            "INSERT INTO decide_jobs (id, plugin, subject, viewer, kind, data_class, tag, opts, \
             prompt, prompt_sealed, state, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'queued', ?)",
        )
        .bind(job.id.as_str())
        .bind(job.plugin.as_str())
        .bind(job.subject.as_str())
        .bind(job.viewer.as_ref().map(MemberId::as_str))
        .bind(job.kind.name())
        .bind(class_str(job.data_class))
        .bind(job.tag.as_deref())
        .bind(job.opts.to_string())
        .bind(prompt)
        .bind(sealed)
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// One job.
    pub async fn get(&self, id: &RequestId) -> Result<Option<DecideJob>, StoreError> {
        let row = sqlx::query(select!("FROM decide_jobs WHERE id = ?"))
            .bind(id.as_str())
            .fetch_optional(self.pool)
            .await?;
        row.map(|r| self.decode(&r)).transpose()
    }

    /// Jobs the worker should run: queued, or running when the server last
    /// stopped. Oldest first.
    pub async fn runnable(&self, limit: u32) -> Result<Vec<DecideJob>, StoreError> {
        let rows = sqlx::query(select!(
            "FROM decide_jobs WHERE state IN ('queued', 'running') ORDER BY created_at, id LIMIT ?"
        ))
        .bind(i64::from(limit))
        .fetch_all(self.pool)
        .await?;
        rows.iter().map(|r| self.decode(r)).collect()
    }

    /// Finished jobs whose result has not yet been handed to the bus.
    pub async fn undelivered(&self, limit: u32) -> Result<Vec<DecideJob>, StoreError> {
        let rows = sqlx::query(select!(
            "FROM decide_jobs WHERE state = 'done' AND delivered_at IS NULL ORDER BY created_at, id LIMIT ?"
        ))
        .bind(i64::from(limit))
        .fetch_all(self.pool)
        .await?;
        rows.iter().map(|r| self.decode(r)).collect()
    }

    /// The worker took the job.
    pub async fn mark_running(&self, id: &RequestId, now: Timestamp) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE decide_jobs SET state = 'running', started_at = ? \
             WHERE id = ? AND state IN ('queued', 'running')",
        )
        .bind(time::to_db(&now))
        .bind(id.as_str())
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Records the outcome. A result is sealed when `seal` is true (the job
    /// is, or the privacy guard judged it, personal or sensitive).
    pub async fn finish(
        &self,
        id: &RequestId,
        outcome: Result<&JobResult, &str>,
        seal: bool,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let subject: Option<(String,)> =
            sqlx::query_as("SELECT subject FROM decide_jobs WHERE id = ?")
                .bind(id.as_str())
                .fetch_optional(self.pool)
                .await?;
        let Some((subject,)) = subject else {
            return Err(StoreError::NotFound);
        };
        let (ok, reason, plain, sealed) = match outcome {
            Ok(result) => {
                let json = serde_json::to_string(result)
                    .map_err(|_| StoreError::Corrupt("decide_jobs.result"))?;
                if seal {
                    let sealed = self
                        .cipher
                        .seal(json.as_bytes(), &aad(id.as_str(), &subject))?;
                    (true, None, None, Some(sealed))
                } else {
                    (true, None, Some(json), None)
                }
            }
            Err(reason) => (false, Some(reason), None, None),
        };
        sqlx::query(
            "UPDATE decide_jobs SET state = 'done', ok = ?, reason = ?, result = ?, \
             result_sealed = ?, finished_at = ? WHERE id = ?",
        )
        .bind(ok)
        .bind(reason)
        .bind(plain)
        .bind(sealed)
        .bind(time::to_db(&now))
        .bind(id.as_str())
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// The result was handed to the bus.
    pub async fn mark_delivered(&self, id: &RequestId, now: Timestamp) -> Result<(), StoreError> {
        sqlx::query("UPDATE decide_jobs SET delivered_at = ? WHERE id = ?")
            .bind(time::to_db(&now))
            .bind(id.as_str())
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Deletes jobs delivered before `before`, with their prompts and
    /// results. Returns how many.
    pub async fn prune_delivered(&self, before: Timestamp) -> Result<u64, StoreError> {
        let done = sqlx::query(
            "DELETE FROM decide_jobs WHERE state = 'done' AND delivered_at IS NOT NULL \
             AND delivered_at < ?",
        )
        .bind(time::to_db(&before))
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected())
    }

    fn decode(&self, row: &SqliteRow) -> Result<DecideJob, StoreError> {
        let corrupt = StoreError::Corrupt;
        let text = |col: &'static str| -> Result<String, StoreError> {
            row.try_get::<String, _>(col).map_err(|_| corrupt(col))
        };
        let opt_text = |col: &'static str| -> Result<Option<String>, StoreError> {
            row.try_get::<Option<String>, _>(col)
                .map_err(|_| corrupt(col))
        };
        let id = text("id")?;
        let subject_text = text("subject")?;
        let aad = aad(&id, &subject_text);
        let open = |sealed: Vec<u8>| -> Result<String, StoreError> {
            let plain = self.cipher.open(&sealed, &aad)?;
            String::from_utf8(plain.to_vec()).map_err(|_| corrupt("decide_jobs sealed text"))
        };
        let prompt = match (
            opt_text("prompt")?,
            row.try_get::<Option<Vec<u8>>, _>("prompt_sealed")
                .map_err(|_| corrupt("prompt_sealed"))?,
        ) {
            (Some(p), None) => p,
            (None, Some(s)) => open(s)?,
            _ => return Err(corrupt("decide_jobs.prompt")),
        };
        let result_json = match (
            opt_text("result")?,
            row.try_get::<Option<Vec<u8>>, _>("result_sealed")
                .map_err(|_| corrupt("result_sealed"))?,
        ) {
            (Some(r), None) => Some(r),
            (None, Some(s)) => Some(open(s)?),
            (None, None) => None,
            _ => return Err(corrupt("decide_jobs.result")),
        };
        let result = result_json
            .map(|j| {
                serde_json::from_str::<JobResult>(&j).map_err(|_| corrupt("decide_jobs.result"))
            })
            .transpose()?;
        let class = match text("data_class")?.as_str() {
            "public" => DataClass::Public,
            "personal" => DataClass::Personal,
            "sensitive" => DataClass::Sensitive,
            _ => return Err(corrupt("decide_jobs.data_class")),
        };
        let kind = match text("kind")?.as_str() {
            "generate" => JobKind::Generate,
            "research" => JobKind::Research,
            _ => return Err(corrupt("decide_jobs.kind")),
        };
        let state = match text("state")?.as_str() {
            "queued" => JobState::Queued,
            "running" => JobState::Running,
            "done" => JobState::Done,
            _ => return Err(corrupt("decide_jobs.state")),
        };
        let delivered_at = opt_text("delivered_at")?
            .map(|t| time::from_db(&t, "decide_jobs.delivered_at"))
            .transpose()?;
        Ok(DecideJob {
            id: RequestId::parse(id).map_err(|_| corrupt("decide_jobs.id"))?,
            plugin: PluginId::parse(text("plugin")?).map_err(|_| corrupt("decide_jobs.plugin"))?,
            subject: Subject::parse(subject_text).map_err(|_| corrupt("decide_jobs.subject"))?,
            viewer: opt_text("viewer")?
                .map(|v| MemberId::parse(v).map_err(|_| corrupt("decide_jobs.viewer")))
                .transpose()?,
            kind,
            data_class: class,
            tag: opt_text("tag")?,
            opts: serde_json::from_str(&text("opts")?).map_err(|_| corrupt("decide_jobs.opts"))?,
            prompt,
            state,
            ok: row
                .try_get::<Option<bool>, _>("ok")
                .map_err(|_| corrupt("decide_jobs.ok"))?,
            reason: opt_text("reason")?,
            result,
            created_at: time::from_db(&text("created_at")?, "decide_jobs.created_at")?,
            delivered_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MasterKey, Store};

    fn at(s: &str) -> Timestamp {
        chrono::DateTime::parse_from_rfc3339(s).unwrap()
    }

    fn job(id: &str, class: DataClass) -> NewJob {
        NewJob {
            id: RequestId::parse(id).unwrap(),
            plugin: PluginId::parse("gifts").unwrap(),
            subject: Subject::parse("m_a").unwrap(),
            viewer: Some(MemberId::parse("m_a").unwrap()),
            kind: JobKind::Generate,
            data_class: class,
            tag: Some("t".into()),
            opts: serde_json::json!({"tag": "t"}),
            prompt: "secret words".into(),
        }
    }

    #[tokio::test]
    async fn prompt_and_result_are_sealed_unless_public() {
        let store = Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
            .await
            .unwrap();
        let jobs = store.decide_jobs();
        let now = at("2027-01-01T00:00:00Z");
        jobs.insert(&job("req_1", DataClass::Personal), now)
            .await
            .unwrap();
        jobs.insert(&job("req_2", DataClass::Public), now)
            .await
            .unwrap();
        let raw: Vec<(Option<String>, Option<Vec<u8>>)> =
            sqlx::query_as("SELECT prompt, prompt_sealed FROM decide_jobs ORDER BY id")
                .fetch_all(store.pool())
                .await
                .unwrap();
        assert!(raw[0].0.is_none() && raw[0].1.is_some());
        assert!(raw[1].0.is_some() && raw[1].1.is_none());
        assert_eq!(jobs.runnable(10).await.unwrap().len(), 2);

        let result = JobResult {
            text: "answer".into(),
            sources: vec![],
        };
        let id = RequestId::parse("req_1").unwrap();
        jobs.mark_running(&id, now).await.unwrap();
        jobs.finish(&id, Ok(&result), true, now).await.unwrap();
        let got = jobs.get(&id).await.unwrap().unwrap();
        assert_eq!(got.prompt, "secret words");
        assert_eq!(got.result, Some(result));
        assert_eq!(got.state, JobState::Done);
        let raw: (Option<String>, Option<Vec<u8>>) =
            sqlx::query_as("SELECT result, result_sealed FROM decide_jobs WHERE id = 'req_1'")
                .fetch_one(store.pool())
                .await
                .unwrap();
        assert!(raw.0.is_none() && raw.1.is_some());

        assert_eq!(jobs.undelivered(10).await.unwrap().len(), 1);
        jobs.mark_delivered(&id, now).await.unwrap();
        assert!(jobs.undelivered(10).await.unwrap().is_empty());
        assert_eq!(
            jobs.prune_delivered(at("2027-01-02T00:00:00Z"))
                .await
                .unwrap(),
            1
        );
        assert!(jobs.get(&id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_failed_job_keeps_only_a_reason() {
        let store = Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
            .await
            .unwrap();
        let jobs = store.decide_jobs();
        let now = at("2027-01-01T00:00:00Z");
        jobs.insert(&job("req_3", DataClass::Sensitive), now)
            .await
            .unwrap();
        let id = RequestId::parse("req_3").unwrap();
        jobs.finish(&id, Err("unavailable"), true, now)
            .await
            .unwrap();
        let got = jobs.get(&id).await.unwrap().unwrap();
        assert_eq!(got.ok, Some(false));
        assert_eq!(got.reason.as_deref(), Some("unavailable"));
        assert!(got.result.is_none());
    }
}
