//! Types shared by the notifier, the host seam and the web routes.

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Timelike};
use chrono_tz::Tz;
use fa_core::{DataClass, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Longest title kept, in characters.
pub const MAX_TITLE_CHARS: usize = 200;
/// Longest body kept, in characters.
pub const MAX_BODY_CHARS: usize = 2000;

/// How urgent a notification is (`common.schema.json#/$defs/severity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Nice to know.
    Info,
    /// Someone should do something.
    ActionNeeded,
    /// Now.
    Urgent,
}

impl Severity {
    /// The stored and JSON name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::ActionNeeded => "action_needed",
            Self::Urgent => "urgent",
        }
    }

    /// Reads the stored name.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "info" => Some(Self::Info),
            "action_needed" => Some(Self::ActionNeeded),
            "urgent" => Some(Self::Urgent),
            _ => None,
        }
    }
}

/// An outside channel. The in-app inbox always gets everything and is not a
/// choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    /// Email to the member's address.
    Email,
    /// Web push to their registered devices.
    Push,
}

impl Channel {
    /// The stored name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Push => "push",
        }
    }
}

/// What a caller hands to the notifier.
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    /// How urgent.
    pub severity: Severity,
    /// Headline. For a `sensitive` item it stays in the inbox.
    pub title: String,
    /// Detail text. Same rule as the title.
    pub body: String,
    /// Data class. Decides what may leave the server.
    pub data_class: DataClass,
    /// The plugin id, or `core`.
    pub source: String,
    /// The plugin's family (`money`, `health`, ...), used to pick a generic
    /// title for a sensitive item. `None` for core.
    pub category: Option<String>,
    /// A link object (`common.schema.json#/$defs/link`), or none.
    pub link: Option<Value>,
    /// A title the sender vouches for as safe to send outside even when the
    /// item is sensitive (tasks have one, DATA_FORMATS section 4).
    pub public_title: Option<String>,
}

impl Notification {
    /// A notification from core code, with no link.
    #[must_use]
    pub fn core(
        severity: Severity,
        title: impl Into<String>,
        body: impl Into<String>,
        data_class: DataClass,
    ) -> Self {
        Self {
            severity,
            title: title.into(),
            body: body.into(),
            data_class,
            source: "core".into(),
            category: None,
            link: None,
            public_title: None,
        }
    }
}

/// An inbox item as the web app sees it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InboxItem {
    /// `ntf_` id.
    pub id: String,
    /// How urgent.
    pub severity: Severity,
    /// Full title (the inbox is in-app).
    pub title: String,
    /// Full body.
    pub body: String,
    /// Data class label.
    pub data_class: DataClass,
    /// Plugin id or `core`.
    pub source: String,
    /// Link object, if any.
    pub link: Option<Value>,
    /// Whether it was read.
    pub read: bool,
    /// Whether it was archived.
    pub archived: bool,
    /// When it arrived.
    pub created_at: Timestamp,
}

/// One page of the inbox.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InboxPage {
    /// Newest first.
    pub items: Vec<InboxItem>,
    /// Pass back as `before` for the next page; none at the end.
    pub next_cursor: Option<String>,
}

/// A message to open screens: a new item arrived. Carries no text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveNotice {
    /// The recipient.
    pub member: fa_core::MemberId,
    /// The item.
    pub id: String,
    /// Its severity.
    pub severity: Severity,
}

/// Which outside channels a severity uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeverityChannels {
    /// Channels for `info`.
    pub info: Vec<Channel>,
    /// Channels for `action_needed`.
    pub action_needed: Vec<Channel>,
    /// Channels for `urgent`.
    pub urgent: Vec<Channel>,
}

impl Default for SeverityChannels {
    fn default() -> Self {
        Self {
            info: vec![],
            action_needed: vec![Channel::Push, Channel::Email],
            urgent: vec![Channel::Push, Channel::Email],
        }
    }
}

impl SeverityChannels {
    /// The channels for `severity`.
    #[must_use]
    pub fn for_severity(&self, severity: Severity) -> &[Channel] {
        match severity {
            Severity::Info => &self.info,
            Severity::ActionNeeded => &self.action_needed,
            Severity::Urgent => &self.urgent,
        }
    }
}

/// Quiet hours, in the family time zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuietHours {
    /// Whether they apply.
    pub enabled: bool,
    /// Start, `HH:MM`.
    pub start: String,
    /// End, `HH:MM`. May be earlier than the start (overnight).
    pub end: String,
    /// Whether `urgent` items go out anyway. Off by default: nothing
    /// wakes a member unless they say so (DECISIONS 174).
    pub urgent_breaks_through: bool,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self {
            enabled: false,
            start: "22:00".into(),
            end: "07:00".into(),
            urgent_breaks_through: false,
        }
    }
}

/// The daily email digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DigestPrefs {
    /// Whether email for `info` and `action_needed` is batched into one
    /// message a day. `urgent` is never held.
    pub enabled: bool,
    /// When to send it, `HH:MM` family time.
    pub time: String,
}

impl Default for DigestPrefs {
    fn default() -> Self {
        Self {
            enabled: false,
            time: "08:00".into(),
        }
    }
}

/// A member's notification preferences.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Prefs {
    /// Outside channels per severity.
    pub channels: SeverityChannels,
    /// Quiet hours.
    pub quiet_hours: QuietHours,
    /// Daily digest.
    pub digest: DigestPrefs,
}

fn parse_time(s: &str) -> Option<NaiveTime> {
    let (h, m) = s.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, 0)
}

impl Prefs {
    /// Checks the times. Returns a short reason when they are wrong.
    pub fn validate(&self) -> Result<(), &'static str> {
        let (Some(start), Some(end)) = (
            parse_time(&self.quiet_hours.start),
            parse_time(&self.quiet_hours.end),
        ) else {
            return Err("quiet hours must be HH:MM");
        };
        if start == end {
            return Err("quiet hours must start and end at different times");
        }
        if parse_time(&self.digest.time).is_none() {
            return Err("digest time must be HH:MM");
        }
        Ok(())
    }

    /// The channels to use for `severity`, without repeats.
    #[must_use]
    pub fn channels_for(&self, severity: Severity) -> Vec<Channel> {
        let mut out: Vec<Channel> = Vec::new();
        for c in self.channels.for_severity(severity) {
            if !out.contains(c) {
                out.push(*c);
            }
        }
        out
    }

    /// When an outside message of `severity` may go out, given `now`: now,
    /// or the end of the current quiet period.
    #[must_use]
    pub fn release_time(&self, severity: Severity, now: &Timestamp, tz: Tz) -> Timestamp {
        let q = &self.quiet_hours;
        if !q.enabled || (severity == Severity::Urgent && q.urgent_breaks_through) {
            return *now;
        }
        let (Some(start), Some(end)) = (parse_time(&q.start), parse_time(&q.end)) else {
            return *now;
        };
        let local = now.with_timezone(&tz);
        let t = local.time();
        let inside = if start < end {
            t >= start && t < end
        } else {
            t >= start || t < end
        };
        if !inside {
            return *now;
        }
        // The next time the clock reads `end`: today if still ahead, else tomorrow.
        let date = if t < end {
            local.date_naive()
        } else {
            local.date_naive() + Duration::days(1)
        };
        resolve_local(tz, date.and_time(end)).map_or(*now, |d| d.fixed_offset())
    }

    /// The parsed digest time.
    #[must_use]
    pub fn digest_time(&self) -> NaiveTime {
        parse_time(&self.digest.time).unwrap_or_default()
    }
}

/// A local wall-clock time as an instant, skipping over a DST gap.
pub(crate) fn resolve_local(tz: Tz, naive: chrono::NaiveDateTime) -> Option<DateTime<Tz>> {
    tz.from_local_datetime(&naive).earliest().or_else(|| {
        tz.from_local_datetime(&(naive + Duration::hours(1)))
            .earliest()
            .map(|d| d.with_minute(0).unwrap_or(d))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    fn quiet(urgent: bool) -> Prefs {
        Prefs {
            quiet_hours: QuietHours {
                enabled: true,
                urgent_breaks_through: urgent,
                ..QuietHours::default()
            },
            ..Prefs::default()
        }
    }

    #[test]
    fn quiet_hours_use_the_family_zone_and_wrap_midnight() {
        let tz: Tz = "America/New_York".parse().unwrap();
        let p = quiet(false);
        // 03:30 UTC is 22:30 the evening before in New York (EST, -05:00).
        let late = at("2026-12-08T03:30:00Z");
        let release = p.release_time(Severity::Info, &late, tz);
        assert_eq!(release, at("2026-12-08T07:00:00-05:00"));
        // Before midnight local: held until 07:00 the next local day.
        let before_midnight = at("2026-12-07T23:30:00-05:00");
        assert_eq!(
            p.release_time(Severity::ActionNeeded, &before_midnight, tz),
            at("2026-12-08T07:00:00-05:00")
        );
        // Outside the window: now.
        let noon = at("2026-12-07T12:00:00-05:00");
        assert_eq!(p.release_time(Severity::Info, &noon, tz), noon);
        // The same instant in UTC would be daytime: the zone matters.
        assert_eq!(p.release_time(Severity::Info, &noon, Tz::UTC), noon);
        let utc_night = at("2026-12-07T23:30:00Z");
        assert_ne!(
            p.release_time(Severity::Info, &utc_night, Tz::UTC),
            utc_night
        );
        assert_eq!(p.release_time(Severity::Info, &utc_night, tz), utc_night);
    }

    #[test]
    fn urgent_breaks_through_only_when_allowed() {
        let tz = Tz::UTC;
        let night = at("2026-12-07T23:30:00Z");
        assert_ne!(
            quiet(false).release_time(Severity::Urgent, &night, tz),
            night
        );
        assert_eq!(
            quiet(true).release_time(Severity::Urgent, &night, tz),
            night
        );
        assert_ne!(quiet(true).release_time(Severity::Info, &night, tz), night);
    }

    #[test]
    fn disabled_quiet_hours_never_hold() {
        let night = at("2026-12-07T23:30:00Z");
        assert_eq!(
            Prefs::default().release_time(Severity::Info, &night, Tz::UTC),
            night
        );
    }

    #[test]
    fn validation_and_defaults() {
        assert!(Prefs::default().validate().is_ok());
        let mut p = Prefs::default();
        p.quiet_hours.start = "25:00".into();
        assert!(p.validate().is_err());
        let mut p = Prefs::default();
        p.quiet_hours.end = p.quiet_hours.start.clone();
        assert!(p.validate().is_err());
        let mut p = Prefs::default();
        p.digest.time = "8:00".into();
        assert!(p.validate().is_err());
        let parsed: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, Prefs::default());
        assert!(serde_json::from_str::<Prefs>(r#"{"bogus":1}"#).is_err());
    }
}
