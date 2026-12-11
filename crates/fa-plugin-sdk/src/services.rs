//! Host services. Each needs its name under `[permissions] services` in the
//! manifest; otherwise calls fail with [`Error::Denied`].

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::bindings::family::assistant as wit;
use crate::{Error, Filter, Result};

/// How sensitive data is. Every `put`, `publish` and `decide` call carries
/// one; when unsure, choose the stricter (PLUGIN_SDK section 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataClass {
    /// May go anywhere.
    Public,
    /// About a person.
    Personal,
    /// Financial or health data: encrypted at rest, never leaves the server.
    Sensitive,
}

impl From<DataClass> for wit::types::DataClass {
    fn from(c: DataClass) -> Self {
        match c {
            DataClass::Public => Self::Public,
            DataClass::Personal => Self::Personal,
            DataClass::Sensitive => Self::Sensitive,
        }
    }
}

impl From<wit::types::DataClass> for DataClass {
    fn from(c: wit::types::DataClass) -> Self {
        match c {
            wit::types::DataClass::Public => Self::Public,
            wit::types::DataClass::Personal => Self::Personal,
            wit::types::DataClass::Sensitive => Self::Sensitive,
        }
    }
}

/// How urgent a notification or task is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// For information.
    Info,
    /// Something to do.
    ActionNeeded,
    /// Needs attention now.
    Urgent,
}

/// Options for [`store::put`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Put {
    /// Data class of the body.
    pub data_class: DataClass,
    /// Hidden from everyone but the subject.
    pub private: bool,
    /// The body's schema number, for `migrate`.
    pub schema: u32,
}

impl Put {
    /// A record with this data class, not private, schema 1.
    #[must_use]
    pub fn class(data_class: DataClass) -> Self {
        Self {
            data_class,
            private: false,
            schema: 1,
        }
    }

    /// `public`, not private, schema 1.
    #[must_use]
    pub fn public() -> Self {
        Self::class(DataClass::Public)
    }

    /// `personal`, not private, schema 1.
    #[must_use]
    pub fn personal() -> Self {
        Self::class(DataClass::Personal)
    }

    /// `sensitive` (stored encrypted), not private, schema 1.
    #[must_use]
    pub fn sensitive() -> Self {
        Self::class(DataClass::Sensitive)
    }

    /// Marks the record private: only the subject sees it.
    #[must_use]
    pub fn private(mut self) -> Self {
        self.private = true;
        self
    }

    /// Sets the body schema number.
    #[must_use]
    pub fn schema(mut self, schema: u32) -> Self {
        self.schema = schema;
        self
    }
}

/// A stored record (`schemas/record.schema.json`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Record {
    /// Collection.
    pub collection: String,
    /// Record id.
    pub id: String,
    /// Member or household.
    pub subject: String,
    /// Data class.
    pub data_class: DataClass,
    /// Private flag.
    pub private: bool,
    /// Body schema number.
    pub schema: u32,
    /// The body.
    pub body: Value,
    /// First written.
    pub created_at: String,
    /// Last written.
    pub updated_at: String,
}

impl Record {
    /// The body as a typed value.
    pub fn body_as<T: DeserializeOwned>(&self) -> Result<T> {
        Ok(serde_json::from_value(self.body.clone())?)
    }

    /// A string field of the body, or `""`.
    #[must_use]
    pub fn str(&self, field: &str) -> &str {
        self.body.get(field).and_then(Value::as_str).unwrap_or("")
    }
}

/// This plugin's records for `ctx.subject`.
pub mod store {
    use super::*;

    /// One record, or `None`.
    pub fn get(collection: &str, id: &str) -> Result<Option<Record>> {
        match wit::store::get(collection, id)? {
            Some(text) => Ok(Some(serde_json::from_str(&text)?)),
            None => Ok(None),
        }
    }

    /// Creates or replaces a record. `body` must serialise to a JSON object.
    pub fn put(collection: &str, id: &str, body: &impl serde::Serialize, opts: Put) -> Result<()> {
        let body = serde_json::to_string(body)?;
        let opts = wit::store::PutOptions {
            data_class: opts.data_class.into(),
            private: opts.private,
            schema: opts.schema,
        };
        Ok(wit::store::put(collection, id, &body, opts)?)
    }

    /// Deletes a record. True if it existed.
    pub fn delete(collection: &str, id: &str) -> Result<bool> {
        Ok(wit::store::delete(collection, id)?)
    }

    /// Records of a collection matching `filter`.
    pub fn query(collection: &str, filter: &Filter) -> Result<Vec<Record>> {
        let text = wit::store::query(collection, &filter.to_json().to_string())?;
        Ok(serde_json::from_str(&text)?)
    }
}

/// Publishing events. Topics must be listed under `[events] publishes`.
pub mod bus {
    use super::*;

    /// Publishes a fact about `ctx.subject`. Never `sensitive`: publish that
    /// something changed and keep the figures in records. Returns the event id.
    pub fn publish(
        topic: &str,
        payload: &impl serde::Serialize,
        class: DataClass,
    ) -> Result<String> {
        let payload = serde_json::to_string(payload)?;
        Ok(wit::bus::publish(topic, &payload, class.into())?)
    }
}

/// Tasks and reminders (`schemas/task-input.schema.json`).
pub mod tasks {
    use super::*;

    /// Creates or updates the task with this `source_ref`. Returns its id.
    pub fn upsert(task: &Value) -> Result<String> {
        Ok(wit::tasks::upsert(&task.to_string())?)
    }

    /// Marks a task done (or awaiting approval).
    pub fn complete(id: &str) -> Result<()> {
        Ok(wit::tasks::complete(id)?)
    }

    /// Removes a task this plugin created.
    pub fn remove(id: &str) -> Result<()> {
        Ok(wit::tasks::remove(id)?)
    }

    /// This plugin's tasks for `ctx.subject`.
    pub fn list(filter: &Filter) -> Result<Vec<Value>> {
        let text = wit::tasks::list(&filter.to_json().to_string())?;
        Ok(serde_json::from_str(&text)?)
    }
}

/// Notifications.
pub mod notify {
    use super::*;

    /// Sends a notification. A `sensitive` one leaves the server only under
    /// a generic title. `link` is `{"plugin", "view", "params"}` or `None`.
    pub fn send(
        severity: Severity,
        title: &str,
        body: &str,
        link: Option<&Value>,
        class: DataClass,
    ) -> Result<()> {
        let severity = match severity {
            Severity::Info => wit::notify::Severity::Info,
            Severity::ActionNeeded => wit::notify::Severity::ActionNeeded,
            Severity::Urgent => wit::notify::Severity::Urgent,
        };
        let link = link.map(Value::to_string);
        Ok(wit::notify::send(
            severity,
            title,
            body,
            link.as_deref(),
            class.into(),
        )?)
    }
}

/// The decision ladder. Every call may return [`Error::Unavailable`]; always
/// have a fallback (CLAUDE.md rule 7).
pub mod decide {
    use super::*;

    /// Evaluates a decision table from `assets/`.
    pub fn rules(table: &str, input: &Value) -> Result<Value> {
        let text = wit::decide::rules(table, &input.to_string())?;
        Ok(serde_json::from_str(&text)?)
    }

    /// Picks one of `options`.
    pub fn classify(
        question: &str,
        options: &[&str],
        state: &Value,
        class: DataClass,
    ) -> Result<String> {
        let options: Vec<String> = options.iter().map(|s| (*s).to_owned()).collect();
        Ok(wit::decide::classify(
            question,
            &options,
            &state.to_string(),
            class.into(),
        )?)
    }

    /// Queues text generation; the answer arrives as `decide.result` with
    /// `tag`. Returns the request id. Show a `pending` component meanwhile.
    pub fn generate(prompt: &str, class: DataClass, tag: &str) -> Result<String> {
        let opts = serde_json::json!({ "tag": tag }).to_string();
        Ok(wit::decide::generate(prompt, class.into(), &opts)?)
    }

    /// Queues web research (never `sensitive`); the answer, with sources,
    /// arrives as `decide.result` with `tag`.
    pub fn research(question: &str, class: DataClass, tag: &str) -> Result<String> {
        let opts = serde_json::json!({ "tag": tag }).to_string();
        Ok(wit::decide::research(question, class.into(), &opts)?)
    }
}

/// Another plugin's summary card for `ctx.subject`.
pub mod peer {
    use super::*;

    /// The card, or `None` when not enabled or not allowed.
    pub fn summary(plugin_id: &str) -> Result<Option<Value>> {
        match wit::peer::summary(plugin_id)? {
            Some(text) => Ok(Some(serde_json::from_str(&text)?)),
            None => Ok(None),
        }
    }
}

/// The plugin's own data packs (`assets/<name>.json`). Always allowed.
pub mod packs {
    use super::*;

    /// The pack, checked against its schema by the host, with `reviewed`
    /// added (`false` until a person has checked the figures). Say so, or
    /// refuse what depends on the figures, when it is `false` (CLAUDE.md
    /// rule 10).
    pub fn get(name: &str) -> Result<Value> {
        Ok(serde_json::from_str(&wit::packs::get(name)?)?)
    }

    /// Whether a pack from [`get`] has been checked by a person.
    #[must_use]
    pub fn is_reviewed(pack: &Value) -> bool {
        pack.get("reviewed").and_then(Value::as_bool) == Some(true)
    }
}

/// The family's members as far as `ctx.subject` concerns them. Needs
/// `members` under `[permissions] services`.
pub mod members {
    use super::*;

    /// One member as a plugin sees them.
    #[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
    pub struct Member {
        /// `m_...`.
        pub id: String,
        /// Display name.
        pub name: String,
        /// `admin`, `adult` or `child`.
        pub role: String,
        /// `parent`, `grandparent`, `child` or `other`, when an admin set it.
        pub generation: Option<String>,
        /// Member ids of their guardians (for a child).
        pub guardians: Vec<String>,
    }

    /// For a household subject, its members; for a member, the member,
    /// their guardians and the members of their households. Use a
    /// guardian's id as a task's `approver` to have them approve it.
    pub fn list() -> Result<Vec<Member>> {
        Ok(serde_json::from_str(&wit::members::list()?)?)
    }
}

/// Requests to allow-listed hosts, public data only.
pub mod web {
    use super::*;

    /// A GET request; returns the status and body.
    pub fn get(url: &str) -> Result<(u16, String)> {
        let resp = wit::web::fetch(&wit::web::Request {
            method: "GET".into(),
            url: url.into(),
            headers: Vec::new(),
            body: None,
        })?;
        Ok((resp.status, resp.body))
    }
}

/// Attachments uploaded to this plugin.
pub mod files {
    use super::*;

    /// The file reference (`schemas/file-ref.schema.json`), or `None`.
    pub fn info(id: &str) -> Result<Option<Value>> {
        match wit::files::info(id)? {
            Some(text) => Ok(Some(serde_json::from_str(&text)?)),
            None => Ok(None),
        }
    }

    /// Text extracted locally, where possible.
    pub fn text(id: &str) -> Result<Option<String>> {
        Ok(wit::files::text(id)?)
    }

    /// Deletes a file. True if it existed.
    pub fn delete(id: &str) -> Result<bool> {
        Ok(wit::files::delete(id)?)
    }
}

/// Diagnostic lines. Never sensitive data.
pub mod log {
    use super::*;

    /// An informational line.
    pub fn info(msg: &str) {
        wit::log::info(msg);
    }

    /// A warning.
    pub fn warn(msg: &str) {
        wit::log::warn(msg);
    }
}

#[allow(dead_code)]
fn _assert_error_converts(e: wit::types::Error) -> Error {
    e.into()
}
