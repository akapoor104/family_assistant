use serde::{Deserialize, Serialize};

/// What a member may do. Independent of [`Mode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// An adult who also manages members, plugins, budgets, backups and devices.
    Admin,
    /// A parent or grandparent.
    Adult,
    /// Under 13; uses a guardian-created profile.
    Child,
}

impl Role {
    /// Admins are adults too.
    #[must_use]
    pub fn is_adult(self) -> bool {
        matches!(self, Self::Admin | Self::Adult)
    }
}

/// How the interface looks. Independent of [`Role`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Full density.
    #[default]
    Standard,
    /// Fewer choices, friendly language, no money figures.
    Kid,
    /// Larger text and targets, high contrast, one main action per screen.
    Senior,
    /// Read-only, glanceable, summary-level content only.
    Hub,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_round_trip() {
        for (role, text) in [
            (Role::Admin, "\"admin\""),
            (Role::Adult, "\"adult\""),
            (Role::Child, "\"child\""),
        ] {
            assert_eq!(serde_json::to_string(&role).unwrap(), text);
            assert_eq!(serde_json::from_str::<Role>(text).unwrap(), role);
        }
        assert!(serde_json::from_str::<Role>("\"guardian\"").is_err());
    }

    #[test]
    fn admins_are_adults_children_are_not() {
        assert!(Role::Admin.is_adult());
        assert!(Role::Adult.is_adult());
        assert!(!Role::Child.is_adult());
    }

    #[test]
    fn mode_round_trip() {
        for (mode, text) in [
            (Mode::Standard, "\"standard\""),
            (Mode::Kid, "\"kid\""),
            (Mode::Senior, "\"senior\""),
            (Mode::Hub, "\"hub\""),
        ] {
            assert_eq!(serde_json::to_string(&mode).unwrap(), text);
            assert_eq!(serde_json::from_str::<Mode>(text).unwrap(), mode);
        }
        assert!(serde_json::from_str::<Mode>("\"dark\"").is_err());
        assert_eq!(Mode::default(), Mode::Standard);
    }
}
