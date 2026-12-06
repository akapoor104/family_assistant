use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::{CoreError, HouseholdId, MemberId};

/// How much of a plugin's data an audience may see.
///
/// Ordered from least to most, so `min` picks the more restrictive level.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ConsentLevel {
    /// Nothing; not even that the plugin is in use.
    #[default]
    Private,
    /// A status line and the headline numbers the plugin marks as safe.
    Summary,
    /// Everything in that plugin, except records marked private.
    Full,
}

/// A named group of members that can be given a consent level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    /// The parents.
    Parents,
    /// The grandparents.
    Grandparents,
    /// Every member whose role is adult or admin.
    Adults,
}

impl Group {
    fn as_str(self) -> &'static str {
        match self {
            Self::Parents => "parents",
            Self::Grandparents => "grandparents",
            Self::Adults => "adults",
        }
    }
}

/// Who a consent level is granted to.
///
/// Serialised as one string: a member id (`m_...`), a household id
/// (`h_...`), a group name (`parents`, `grandparents`, `adults`) or
/// `everyone`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Audience {
    /// One member.
    Member(MemberId),
    /// Every member of one household.
    Household(HouseholdId),
    /// A named group.
    Group(Group),
    /// Every member of the family.
    Everyone,
}

impl Audience {
    /// Parses the string form described on [`Audience`].
    pub fn parse(value: impl Into<String>) -> Result<Self, CoreError> {
        let value = value.into();
        match value.as_str() {
            "everyone" => Ok(Self::Everyone),
            "parents" => Ok(Self::Group(Group::Parents)),
            "grandparents" => Ok(Self::Group(Group::Grandparents)),
            "adults" => Ok(Self::Group(Group::Adults)),
            s if s.starts_with(MemberId::PREFIX) => MemberId::parse(value).map(Self::Member),
            s if s.starts_with(HouseholdId::PREFIX) => {
                HouseholdId::parse(value).map(Self::Household)
            }
            _ => Err(CoreError::UnknownValue { kind: "audience" }),
        }
    }
}

impl From<MemberId> for Audience {
    fn from(id: MemberId) -> Self {
        Self::Member(id)
    }
}

impl From<HouseholdId> for Audience {
    fn from(id: HouseholdId) -> Self {
        Self::Household(id)
    }
}

impl From<Group> for Audience {
    fn from(group: Group) -> Self {
        Self::Group(group)
    }
}

impl TryFrom<String> for Audience {
    type Error = CoreError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl FromStr for Audience {
    type Err = CoreError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl From<Audience> for String {
    fn from(audience: Audience) -> Self {
        match audience {
            Audience::Member(id) => id.into(),
            Audience::Household(id) => id.into(),
            Audience::Group(group) => group.as_str().to_owned(),
            Audience::Everyone => "everyone".to_owned(),
        }
    }
}

impl fmt::Display for Audience {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Member(id) => f.write_str(id.as_str()),
            Self::Household(id) => f.write_str(id.as_str()),
            Self::Group(group) => f.write_str(group.as_str()),
            Self::Everyone => f.write_str("everyone"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_round_trip_and_order() {
        for (level, text) in [
            (ConsentLevel::Private, "\"private\""),
            (ConsentLevel::Summary, "\"summary\""),
            (ConsentLevel::Full, "\"full\""),
        ] {
            assert_eq!(serde_json::to_string(&level).unwrap(), text);
            assert_eq!(serde_json::from_str::<ConsentLevel>(text).unwrap(), level);
        }
        assert!(ConsentLevel::Private < ConsentLevel::Summary);
        assert!(ConsentLevel::Summary < ConsentLevel::Full);
        assert_eq!(
            ConsentLevel::Full.min(ConsentLevel::Summary),
            ConsentLevel::Summary
        );
        assert_eq!(ConsentLevel::default(), ConsentLevel::Private);
        assert!(serde_json::from_str::<ConsentLevel>("\"partial\"").is_err());
    }

    #[test]
    fn audience_round_trip() {
        let cases = [
            (
                Audience::Member(MemberId::parse("m_parent2").unwrap()),
                "\"m_parent2\"",
            ),
            (
                Audience::Household(HouseholdId::parse("h_home2").unwrap()),
                "\"h_home2\"",
            ),
            (Audience::Group(Group::Parents), "\"parents\""),
            (Audience::Group(Group::Grandparents), "\"grandparents\""),
            (Audience::Group(Group::Adults), "\"adults\""),
            (Audience::Everyone, "\"everyone\""),
        ];
        for (audience, text) in cases {
            assert_eq!(serde_json::to_string(&audience).unwrap(), text);
            assert_eq!(serde_json::from_str::<Audience>(text).unwrap(), audience);
            assert_eq!(format!("\"{audience}\""), text);
        }
    }

    #[test]
    fn audience_rejects_unknown() {
        for bad in ["\"family\"", "\"Everyone\"", "\"m_\"", "\"evt_1\"", "\"\""] {
            assert!(
                serde_json::from_str::<Audience>(bad).is_err(),
                "{bad} accepted"
            );
        }
    }
}
