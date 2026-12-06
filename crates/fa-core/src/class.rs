use serde::{Deserialize, Serialize};

/// How sensitive a piece of data is. Every stored record, published event and
/// `decide` call carries one.
///
/// Ordered from least to most strict, so `max` picks the stricter label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataClass {
    /// May go anywhere, including hosted AI unchanged.
    Public,
    /// About a person; names and identifiers are redacted before any hosted service.
    Personal,
    /// Financial or health data: encrypted at rest, never leaves the home server.
    Sensitive,
}

impl DataClass {
    /// The stricter of two labels. Used when the plugin's label and the
    /// privacy guard's own check disagree.
    #[must_use]
    pub fn stricter(self, other: Self) -> Self {
        self.max(other)
    }

    /// Whether this is the `sensitive` class.
    #[must_use]
    pub fn is_sensitive(self) -> bool {
        self == Self::Sensitive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialises_as_lowercase_words() {
        for (class, text) in [
            (DataClass::Public, "\"public\""),
            (DataClass::Personal, "\"personal\""),
            (DataClass::Sensitive, "\"sensitive\""),
        ] {
            assert_eq!(serde_json::to_string(&class).unwrap(), text);
            assert_eq!(serde_json::from_str::<DataClass>(text).unwrap(), class);
        }
    }

    #[test]
    fn rejects_unknown_class() {
        assert!(serde_json::from_str::<DataClass>("\"secret\"").is_err());
        assert!(serde_json::from_str::<DataClass>("\"Public\"").is_err());
    }

    #[test]
    fn stricter_wins() {
        use DataClass::*;
        assert_eq!(Public.stricter(Personal), Personal);
        assert_eq!(Sensitive.stricter(Public), Sensitive);
        assert_eq!(Personal.stricter(Personal), Personal);
        assert!(Public < Personal && Personal < Sensitive);
        assert!(Sensitive.is_sensitive() && !Personal.is_sensitive());
    }
}
