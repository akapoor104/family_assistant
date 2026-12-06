//! The event envelope (DATA_FORMATS section 2).

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CoreError, DataClass, EventId, PluginId, Subject};

/// A point in time with its UTC offset, serialised as ISO 8601 / RFC 3339.
/// A time without an offset is rejected.
pub type Timestamp = DateTime<FixedOffset>;

const MAX_TOPIC_LEN: usize = 128;

/// An event topic: two or more dot-separated segments of lowercase ASCII
/// letters, digits and `-`, for example `event.birthday.upcoming` or
/// `schedule.car-care.daily`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Topic(String);

impl Topic {
    /// Validates and wraps a topic.
    pub fn parse(value: impl Into<String>) -> Result<Self, CoreError> {
        let value = value.into();
        if value.len() > MAX_TOPIC_LEN {
            return Err(CoreError::InvalidTopic("too long"));
        }
        let mut segments = 0;
        for segment in value.split('.') {
            if segment.is_empty() {
                return Err(CoreError::InvalidTopic("empty segment"));
            }
            if !segment
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(CoreError::InvalidTopic(
                    "only lowercase ASCII letters, digits and '-' are allowed",
                ));
            }
            segments += 1;
        }
        if segments < 2 {
            return Err(CoreError::InvalidTopic("needs at least two segments"));
        }
        Ok(Self(value))
    }

    /// The topic as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Topic {
    type Error = CoreError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl FromStr for Topic {
    type Err = CoreError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl From<Topic> for String {
    fn from(topic: Topic) -> Self {
        topic.0
    }
}

impl fmt::Display for Topic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An event on the bus.
///
/// An event is never `sensitive`: [`Event::new`] and deserialisation both
/// refuse it, so a value of this type always holds `public` or `personal`
/// data. Unknown fields are ignored when reading, so that adding an optional
/// field later does not break older readers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "EventFields")]
pub struct Event {
    id: EventId,
    topic: Topic,
    owner: Subject,
    source: PluginId,
    data_class: DataClass,
    at: Timestamp,
    payload: Value,
}

/// The wire shape of [`Event`], before the data class is checked.
#[derive(Deserialize)]
struct EventFields {
    id: EventId,
    topic: Topic,
    owner: Subject,
    source: PluginId,
    data_class: DataClass,
    at: Timestamp,
    payload: Value,
}

impl TryFrom<EventFields> for Event {
    type Error = CoreError;
    fn try_from(f: EventFields) -> Result<Self, Self::Error> {
        Self::new(
            f.id,
            f.topic,
            f.owner,
            f.source,
            f.data_class,
            f.at,
            f.payload,
        )
    }
}

impl Event {
    /// Builds an event, refusing the `sensitive` data class.
    pub fn new(
        id: EventId,
        topic: Topic,
        owner: Subject,
        source: PluginId,
        data_class: DataClass,
        at: Timestamp,
        payload: Value,
    ) -> Result<Self, CoreError> {
        if data_class.is_sensitive() {
            return Err(CoreError::SensitiveEvent);
        }
        Ok(Self {
            id,
            topic,
            owner,
            source,
            data_class,
            at,
            payload,
        })
    }

    /// Unique id; subscribers use it to drop duplicate deliveries.
    #[must_use]
    pub fn id(&self) -> &EventId {
        &self.id
    }

    /// What happened, for example `event.birthday.upcoming`.
    #[must_use]
    pub fn topic(&self) -> &Topic {
        &self.topic
    }

    /// Whose data the event concerns; consent and enablement are checked against it.
    #[must_use]
    pub fn owner(&self) -> &Subject {
        &self.owner
    }

    /// The plugin that published it.
    #[must_use]
    pub fn source(&self) -> &PluginId {
        &self.source
    }

    /// `public` or `personal`; never `sensitive`.
    #[must_use]
    pub fn data_class(&self) -> DataClass {
        self.data_class
    }

    /// When it happened.
    #[must_use]
    pub fn at(&self) -> Timestamp {
        self.at
    }

    /// Topic-specific content.
    #[must_use]
    pub fn payload(&self) -> &Value {
        &self.payload
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The example from DATA_FORMATS section 2, with a full-length id.
    fn example() -> Value {
        json!({
            "id": "evt_01JEXAMPLE0000000000000000",
            "topic": "event.birthday.upcoming",
            "owner": "m_parent1",
            "source": "event-planner",
            "data_class": "personal",
            "at": "2026-12-06T07:00:00-08:00",
            "payload": { "person": "m_kid1", "date": "2027-01-15", "turning": 11, "days_ahead": 40 }
        })
    }

    #[test]
    fn reads_the_documented_example() {
        let event: Event = serde_json::from_value(example()).unwrap();
        assert_eq!(event.topic().as_str(), "event.birthday.upcoming");
        assert!(matches!(event.owner(), Subject::Member(_)));
        assert_eq!(event.source().as_str(), "event-planner");
        assert_eq!(event.data_class(), DataClass::Personal);
        assert_eq!(event.at().offset().local_minus_utc(), -8 * 3600);
        assert_eq!(event.payload()["turning"], 11);
    }

    #[test]
    fn round_trips_exactly() {
        let event: Event = serde_json::from_value(example()).unwrap();
        let written = serde_json::to_value(&event).unwrap();
        assert_eq!(written, example());
        let again: Event = serde_json::from_value(written).unwrap();
        assert_eq!(again, event);
    }

    #[test]
    fn household_owner_is_accepted() {
        let mut value = example();
        value["owner"] = json!("h_home1");
        let event: Event = serde_json::from_value(value).unwrap();
        assert!(matches!(event.owner(), Subject::Household(_)));
    }

    #[test]
    fn refuses_sensitive_when_read() {
        let mut value = example();
        value["data_class"] = json!("sensitive");
        let err = serde_json::from_value::<Event>(value).unwrap_err();
        assert!(err.to_string().contains("sensitive"));
    }

    #[test]
    fn refuses_sensitive_when_built() {
        let event: Event = serde_json::from_value(example()).unwrap();
        let result = Event::new(
            event.id().clone(),
            event.topic().clone(),
            event.owner().clone(),
            event.source().clone(),
            DataClass::Sensitive,
            event.at(),
            json!({}),
        );
        assert_eq!(result.unwrap_err(), CoreError::SensitiveEvent);
    }

    #[test]
    fn refuses_time_without_offset() {
        let mut value = example();
        value["at"] = json!("2026-12-06T07:00:00");
        assert!(serde_json::from_value::<Event>(value).is_err());
    }

    #[test]
    fn refuses_missing_or_invalid_fields() {
        for field in [
            "id",
            "topic",
            "owner",
            "source",
            "data_class",
            "at",
            "payload",
        ] {
            let mut value = example();
            value.as_object_mut().unwrap().remove(field);
            assert!(
                serde_json::from_value::<Event>(value).is_err(),
                "missing {field} accepted"
            );
        }
        for (field, bad) in [
            ("id", "tsk_1"),
            ("owner", "evt_1"),
            ("source", "Event Planner"),
            ("topic", "birthday"),
        ] {
            let mut value = example();
            value[field] = json!(bad);
            assert!(
                serde_json::from_value::<Event>(value).is_err(),
                "{field}={bad} accepted"
            );
        }
    }

    #[test]
    fn ignores_unknown_fields() {
        let mut value = example();
        value["added_later"] = json!(true);
        assert!(serde_json::from_value::<Event>(value).is_ok());
    }

    #[test]
    fn topics() {
        for good in [
            "event.birthday.upcoming",
            "schedule.car-care.daily",
            "decide.result",
            "vehicle.service.due",
        ] {
            assert!(Topic::parse(good).is_ok(), "{good:?} rejected");
        }
        for bad in [
            "",
            "decide",
            "decide.",
            ".result",
            "a..b",
            "Decide.Result",
            "a.b_c",
            "a.b c",
        ] {
            assert!(Topic::parse(bad).is_err(), "{bad:?} accepted");
        }
        assert!(Topic::parse(format!("a.{}", "b".repeat(MAX_TOPIC_LEN))).is_err());
    }
}
