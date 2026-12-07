//! The call context and events, as plain Rust values.

use serde_json::Value;

use crate::DataClass;
use crate::bindings;

/// Who is calling, about whom, and when (`ctx` in the contract).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ctx {
    /// Member id of who is acting, or `system`.
    pub viewer: String,
    /// Member or household id whose data this call concerns. Every store
    /// call is scoped to it.
    pub subject: String,
    /// `admin`, `adult`, `child` or `system`.
    pub role: String,
    /// `standard`, `kid`, `senior` or `hub`.
    pub mode: String,
    /// The current time, ISO 8601 with offset. The only clock a plugin has.
    pub now: String,
    /// The family's IANA time zone.
    pub timezone: String,
}

impl Ctx {
    /// Whether the core is calling (an event, schedule or migration).
    #[must_use]
    pub fn is_system(&self) -> bool {
        self.viewer == "system"
    }

    /// Whether the viewer is looking at their own data.
    #[must_use]
    pub fn is_own(&self) -> bool {
        self.viewer == self.subject
    }

    /// Kid or Senior mode, where simpler wording is wanted.
    #[must_use]
    pub fn wants_simple(&self) -> bool {
        matches!(self.mode.as_str(), "kid" | "senior")
    }

    /// Today's date in the family's time zone, `YYYY-MM-DD` (the date part
    /// of [`Ctx::now`], which the host gives in local time).
    #[must_use]
    pub fn today(&self) -> &str {
        self.now.get(..10).unwrap_or(&self.now)
    }
}

impl From<bindings::Ctx> for Ctx {
    fn from(c: bindings::Ctx) -> Self {
        Self {
            viewer: c.viewer,
            subject: c.subject,
            role: c.role,
            mode: c.mode,
            now: c.now,
            timezone: c.timezone,
        }
    }
}

/// An event delivered to [`crate::Plugin::handle_event`].
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// `evt_...`; drop duplicates by id (delivery is at least once).
    pub id: String,
    /// For example `schedule.my-plugin.daily` or `decide.result`.
    pub topic: String,
    /// Member or household the event concerns.
    pub owner: String,
    /// Publishing plugin, or `core`.
    pub source: String,
    /// `public` or `personal`.
    pub data_class: DataClass,
    /// Topic-specific content.
    pub payload: Value,
    /// When it happened.
    pub at: String,
}

impl Event {
    pub(crate) fn from_wit(e: bindings::Event) -> Self {
        Self {
            id: e.id,
            topic: e.topic,
            owner: e.owner,
            source: e.source,
            data_class: e.data_class.into(),
            payload: serde_json::from_str(&e.payload).unwrap_or(Value::Null),
            at: e.at,
        }
    }
}
