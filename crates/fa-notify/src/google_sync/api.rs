//! The Google Calendar and Tasks REST calls the sync needs, behind a trait so
//! tests use a fake (never the live API). The payloads here are already the
//! outward form: [`super`] builds their text with [`crate::outbound`].

use std::time::Duration;

use chrono::{DateTime, FixedOffset, NaiveDate};
use fa_google::GoogleEndpoints;
use serde_json::{Value, json};
use url::Url;

use crate::send::BoxFuture;

/// How a Google call failed. Never carries response text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApiError {
    /// `401`: the access token is not accepted.
    #[error("access token not accepted")]
    Auth,
    /// `403` for missing permission: the grant does not cover this call.
    #[error("permission missing")]
    Forbidden,
    /// `404` or `410`: the item is gone.
    #[error("not found")]
    NotFound,
    /// Network trouble, `429`, `5xx` or a rate-limit `403`: try again later.
    #[error("google unreachable or busy: {0}")]
    Transient(String),
    /// Any other refusal (for example `400`): retrying the same item will not help soon.
    #[error("google rejected the request (status {0})")]
    Rejected(u16),
}

/// When a calendar event starts and ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventTime {
    /// An all-day date.
    Date(NaiveDate),
    /// A moment.
    At(DateTime<FixedOffset>),
}

/// A Calendar event as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarEvent {
    /// Title.
    pub summary: String,
    /// Text under the title.
    pub description: String,
    /// Start.
    pub start: EventTime,
    /// End (exclusive for all-day events).
    pub end: EventTime,
}

/// A Google Tasks item as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskItem {
    /// Title.
    pub title: String,
    /// Notes.
    pub notes: String,
    /// Due date (Google Tasks keeps only the date).
    pub due: NaiveDate,
    /// Marked finished.
    pub completed: bool,
}

/// The calls the sync makes. `id` of `None` creates; `Some` updates.
pub trait GoogleApi: Send + Sync {
    /// Creates or updates an event on the member's primary calendar; returns its id.
    fn upsert_event<'a>(
        &'a self,
        token: &'a str,
        id: Option<&'a str>,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<String, ApiError>>;
    /// Deletes an event.
    fn delete_event<'a>(
        &'a self,
        token: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), ApiError>>;
    /// Creates or updates an item in the member's default task list; returns its id.
    fn upsert_task<'a>(
        &'a self,
        token: &'a str,
        id: Option<&'a str>,
        item: &'a TaskItem,
    ) -> BoxFuture<'a, Result<String, ApiError>>;
    /// Deletes a task item.
    fn delete_task<'a>(
        &'a self,
        token: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), ApiError>>;
}

fn time_json(t: &EventTime) -> Value {
    match t {
        EventTime::Date(d) => json!({ "date": d.format("%Y-%m-%d").to_string() }),
        EventTime::At(t) => json!({ "dateTime": t.to_rfc3339() }),
    }
}

/// The request body for an event.
#[must_use]
pub fn event_json(e: &CalendarEvent) -> Value {
    json!({
        "summary": e.summary,
        "description": e.description,
        "start": time_json(&e.start),
        "end": time_json(&e.end),
    })
}

/// The request body for a task item.
#[must_use]
pub fn task_json(t: &TaskItem) -> Value {
    let mut v = json!({
        "title": t.title,
        "notes": t.notes,
        "due": format!("{}T00:00:00.000Z", t.due.format("%Y-%m-%d")),
        "status": if t.completed { "completed" } else { "needsAction" },
    });
    if !t.completed {
        // PATCH leaves a stale completion time otherwise.
        v["completed"] = Value::Null;
    }
    v
}

/// The real API over HTTPS (or a fake server in tests).
#[derive(Clone)]
pub struct HttpGoogleApi {
    http: reqwest::Client,
    base: Url,
}

impl std::fmt::Debug for HttpGoogleApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpGoogleApi").finish_non_exhaustive()
    }
}

fn is_rate_limit(body: &Value) -> bool {
    let reasons = body["error"]["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["reason"].as_str());
    let mut rate = false;
    for r in reasons {
        rate |= matches!(
            r,
            "rateLimitExceeded" | "userRateLimitExceeded" | "quotaExceeded" | "dailyLimitExceeded"
        );
    }
    rate || body["error"]["status"] == "RESOURCE_EXHAUSTED"
}

impl HttpGoogleApi {
    /// The API at `endpoints.api_base`.
    pub fn new(endpoints: &GoogleEndpoints) -> Result<Self, ApiError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ApiError::Transient(e.without_url().to_string()))?;
        Ok(Self {
            http,
            base: endpoints.api_base.clone(),
        })
    }

    fn url(&self, path: &str) -> Url {
        let mut url = self.base.clone();
        url.set_path(path);
        url
    }

    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Result<Value, ApiError> {
        let mut req = self.http.request(method, self.url(path)).bearer_auth(token);
        if let Some(b) = body {
            req = req.json(b);
        }
        let response = req
            .send()
            .await
            .map_err(|e| ApiError::Transient(e.without_url().to_string()))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response.json().await.unwrap_or(Value::Null));
        }
        let code = status.as_u16();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        Err(match code {
            401 => ApiError::Auth,
            403 if is_rate_limit(&body) => ApiError::Transient("rate limited".into()),
            403 => ApiError::Forbidden,
            404 | 410 => ApiError::NotFound,
            408 | 429 | 500..=599 => ApiError::Transient(format!("status {code}")),
            other => ApiError::Rejected(other),
        })
    }

    async fn upsert(
        &self,
        collection: &str,
        token: &str,
        id: Option<&str>,
        body: &Value,
    ) -> Result<String, ApiError> {
        let (method, path) = match id {
            Some(id) => (reqwest::Method::PATCH, format!("{collection}/{id}")),
            None => (reqwest::Method::POST, collection.to_owned()),
        };
        let answer = self.send(method, &path, token, Some(body)).await?;
        answer["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or(ApiError::Rejected(200))
    }

    async fn remove(&self, collection: &str, token: &str, id: &str) -> Result<(), ApiError> {
        let path = format!("{collection}/{id}");
        self.send(reqwest::Method::DELETE, &path, token, None)
            .await
            .map(|_| ())
    }
}

const EVENTS: &str = "/calendar/v3/calendars/primary/events";
const TASKS: &str = "/tasks/v1/lists/@default/tasks";

/// An id comes from Google, but a path is built from it: refuse anything odd.
fn safe_id(id: &str) -> Result<&str, ApiError> {
    if !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'=')
    {
        Ok(id)
    } else {
        Err(ApiError::Rejected(0))
    }
}

impl GoogleApi for HttpGoogleApi {
    fn upsert_event<'a>(
        &'a self,
        token: &'a str,
        id: Option<&'a str>,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<String, ApiError>> {
        Box::pin(async move {
            let id = id.map(safe_id).transpose()?;
            self.upsert(EVENTS, token, id, &event_json(event)).await
        })
    }

    fn delete_event<'a>(
        &'a self,
        token: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move { self.remove(EVENTS, token, safe_id(id)?).await })
    }

    fn upsert_task<'a>(
        &'a self,
        token: &'a str,
        id: Option<&'a str>,
        item: &'a TaskItem,
    ) -> BoxFuture<'a, Result<String, ApiError>> {
        Box::pin(async move {
            let id = id.map(safe_id).transpose()?;
            self.upsert(TASKS, token, id, &task_json(item)).await
        })
    }

    fn delete_task<'a>(
        &'a self,
        token: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move { self.remove(TASKS, token, safe_id(id)?).await })
    }
}
