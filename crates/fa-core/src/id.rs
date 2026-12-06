//! Prefixed string ids.
//!
//! An id is its prefix (`m_`, `h_`, `evt_`, ...) followed by 1 to 64 ASCII
//! letters, digits, `-` or `_`. Members and households often have readable
//! bodies (`m_parent1`); generated ids use a ULID body (`evt_01J...`). This
//! crate only validates; generating new ids is left to the caller.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::CoreError;

const MAX_BODY_LEN: usize = 64;

fn check_prefixed(value: &str, prefix: &str, kind: &'static str) -> Result<(), CoreError> {
    let invalid = |reason| CoreError::InvalidId { kind, reason };
    let body = value
        .strip_prefix(prefix)
        .ok_or_else(|| invalid("wrong prefix"))?;
    if body.is_empty() {
        return Err(invalid("empty after prefix"));
    }
    if body.len() > MAX_BODY_LEN {
        return Err(invalid("too long"));
    }
    if !body
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(invalid(
            "only ASCII letters, digits, '-' and '_' are allowed",
        ));
    }
    Ok(())
}

macro_rules! prefixed_id {
    ($(#[$doc:meta])* $name:ident, $prefix:literal, $kind:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// The prefix every id of this kind starts with.
            pub const PREFIX: &'static str = $prefix;

            /// Validates and wraps an id string.
            pub fn parse(value: impl Into<String>) -> Result<Self, CoreError> {
                let value = value.into();
                check_prefixed(&value, $prefix, $kind)?;
                Ok(Self(value))
            }

            /// The full id, prefix included.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = CoreError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::parse(value)
            }
        }

        impl FromStr for $name {
            type Err = CoreError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::parse(value)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

prefixed_id!(
    /// A family member, for example `m_parent1`.
    MemberId,
    "m_",
    "member id"
);
prefixed_id!(
    /// A household, for example `h_home1`.
    HouseholdId,
    "h_",
    "household id"
);
prefixed_id!(
    /// A published event.
    EventId,
    "evt_",
    "event id"
);
prefixed_id!(
    /// A task.
    TaskId,
    "tsk_",
    "task id"
);
prefixed_id!(
    /// An uploaded file (attachment).
    FileId,
    "fil_",
    "file id"
);
prefixed_id!(
    /// An asynchronous `generate` or `research` request.
    RequestId,
    "req_",
    "request id"
);
prefixed_id!(
    /// A family feed item.
    FeedId,
    "fd_",
    "feed id"
);
prefixed_id!(
    /// A comment or cheer left on a shared screen.
    FeedbackId,
    "fb_",
    "feedback id"
);

/// A plugin id, for example `car-care`: lowercase ASCII letters, digits and
/// single hyphens, starting with a letter, at most 64 characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PluginId(String);

impl PluginId {
    /// Validates and wraps a plugin id.
    pub fn parse(value: impl Into<String>) -> Result<Self, CoreError> {
        let value = value.into();
        let invalid = |reason| CoreError::InvalidId {
            kind: "plugin id",
            reason,
        };
        if value.is_empty() {
            return Err(invalid("empty"));
        }
        if value.len() > MAX_BODY_LEN {
            return Err(invalid("too long"));
        }
        if !value.starts_with(|c: char| c.is_ascii_lowercase()) {
            return Err(invalid("must start with a lowercase letter"));
        }
        if value.ends_with('-') || value.contains("--") {
            return Err(invalid("hyphens must separate words"));
        }
        if !value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(invalid(
                "only lowercase ASCII letters, digits and '-' are allowed",
            ));
        }
        Ok(Self(value))
    }

    /// The id as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PluginId {
    type Error = CoreError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl FromStr for PluginId {
    type Err = CoreError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl From<PluginId> for String {
    fn from(id: PluginId) -> Self {
        id.0
    }
}

impl AsRef<str> for PluginId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PluginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whose data something is: a member or a household. Serialised as the bare
/// id; the prefix tells which.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Subject {
    /// Data owned by one member.
    Member(MemberId),
    /// Data owned jointly by a household's adults.
    Household(HouseholdId),
}

impl Subject {
    /// Parses a member (`m_`) or household (`h_`) id.
    pub fn parse(value: impl Into<String>) -> Result<Self, CoreError> {
        let value = value.into();
        if value.starts_with(MemberId::PREFIX) {
            MemberId::parse(value).map(Self::Member)
        } else if value.starts_with(HouseholdId::PREFIX) {
            HouseholdId::parse(value).map(Self::Household)
        } else {
            Err(CoreError::InvalidId {
                kind: "subject",
                reason: "must be a member (m_) or household (h_) id",
            })
        }
    }

    /// The id as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Member(id) => id.as_str(),
            Self::Household(id) => id.as_str(),
        }
    }
}

impl From<MemberId> for Subject {
    fn from(id: MemberId) -> Self {
        Self::Member(id)
    }
}

impl From<HouseholdId> for Subject {
    fn from(id: HouseholdId) -> Self {
        Self::Household(id)
    }
}

impl TryFrom<String> for Subject {
    type Error = CoreError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl FromStr for Subject {
    type Err = CoreError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl From<Subject> for String {
    fn from(subject: Subject) -> Self {
        match subject {
            Subject::Member(id) => id.into(),
            Subject::Household(id) => id.into(),
        }
    }
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ids_from_the_documents() {
        assert!(MemberId::parse("m_parent1").is_ok());
        assert!(HouseholdId::parse("h_home1").is_ok());
        assert!(EventId::parse("evt_01JEXAMPLE0000000000000000").is_ok());
        assert!(TaskId::parse("tsk_01JEXAMPLE").is_ok());
        assert!(FileId::parse("fil_01JEXAMPLE").is_ok());
        assert!(RequestId::parse("req_01JEXAMPLE").is_ok());
        assert!(FeedId::parse("fd_01JEXAMPLE").is_ok());
        assert!(FeedbackId::parse("fb_01JEXAMPLE").is_ok());
    }

    #[test]
    fn rejects_bad_ids() {
        for bad in [
            "",
            "m_",
            "parent1",
            "h_home1",
            "M_parent1",
            "m_par ent",
            "m_é",
        ] {
            assert!(MemberId::parse(bad).is_err(), "{bad:?} accepted");
        }
        let long = format!("m_{}", "a".repeat(MAX_BODY_LEN + 1));
        assert!(MemberId::parse(long).is_err());
        let max = format!("m_{}", "a".repeat(MAX_BODY_LEN));
        assert!(MemberId::parse(max).is_ok());
    }

    #[test]
    fn error_does_not_echo_input() {
        let err = MemberId::parse("secret-diagnosis").unwrap_err();
        assert!(!err.to_string().contains("secret"));
    }

    #[test]
    fn id_serde_round_trip() {
        let id = MemberId::parse("m_kid1").unwrap();
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"m_kid1\"");
        assert_eq!(serde_json::from_str::<MemberId>(&json).unwrap(), id);
        assert!(serde_json::from_str::<MemberId>("\"h_home1\"").is_err());
        assert!(serde_json::from_str::<TaskId>("\"evt_1\"").is_err());
    }

    #[test]
    fn plugin_ids() {
        for good in ["car-care", "retirement-tax-planner", "shopper", "a1"] {
            assert!(PluginId::parse(good).is_ok(), "{good:?} rejected");
        }
        for bad in [
            "",
            "Car-Care",
            "car_care",
            "-car",
            "car-",
            "car--care",
            "1car",
            "_template",
            "car care",
        ] {
            assert!(PluginId::parse(bad).is_err(), "{bad:?} accepted");
        }
        let id: PluginId = serde_json::from_str("\"car-care\"").unwrap();
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"car-care\"");
    }

    #[test]
    fn subject_by_prefix() {
        let m: Subject = serde_json::from_str("\"m_parent1\"").unwrap();
        assert!(matches!(m, Subject::Member(_)));
        let h: Subject = serde_json::from_str("\"h_home1\"").unwrap();
        assert!(matches!(h, Subject::Household(_)));
        assert_eq!(serde_json::to_string(&h).unwrap(), "\"h_home1\"");
        assert!(serde_json::from_str::<Subject>("\"evt_1\"").is_err());
        assert!(serde_json::from_str::<Subject>("\"m_\"").is_err());
    }
}
