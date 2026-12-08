//! The privacy guard (ARCHITECTURE section 7, "Privacy guard").
//!
//! WP-4.2 fills this module. WP-4.1 ships the strict stub below so every
//! hosted call already goes through the seam:
//!
//! - [`Guard::assess`] returns the class the plugin declared (no pattern
//!   rules yet); WP-4.2 returns the stricter of the declared class and its
//!   own pattern check.
//! - [`Guard::allows_hosted`] says whether text of that class may go to a
//!   hosted service (Jev, cloud LLM) at all. The stub allows only `public`;
//!   WP-4.2 also allows `personal` once it has been redacted.
//! - [`Guard::redact`] swaps names and identifiers for placeholders and
//!   returns a [`Restore`] that swaps them back in the answer. The stub is
//!   the identity.
//!
//! The ladder calls them in that order for every hosted step, and never
//! sends sensitive text to a hosted step whatever the guard says.

use fa_core::DataClass;

/// Swaps placeholders in a hosted answer back to the real names.
#[derive(Debug, Clone, Default)]
pub struct Restore {
    pairs: Vec<(String, String)>,
}

impl Restore {
    /// A restore that changes nothing.
    #[must_use]
    pub fn identity() -> Self {
        Self::default()
    }

    /// A restore for `(placeholder, original)` pairs (WP-4.2).
    #[must_use]
    pub fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        Self { pairs }
    }

    /// `text` with every placeholder replaced by its original.
    #[must_use]
    pub fn apply(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (placeholder, original) in &self.pairs {
            out = out.replace(placeholder, original);
        }
        out
    }
}

/// The privacy guard. Cheap to clone.
#[derive(Debug, Clone, Default)]
pub struct Guard;

impl Guard {
    /// A guard with the stub rules.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// The class `text` is treated as: the stricter of the plugin's
    /// `declared` label and the guard's own check.
    #[must_use]
    pub fn assess(&self, _text: &str, declared: DataClass) -> DataClass {
        declared
    }

    /// Whether text assessed as `class` may go to a hosted service, once
    /// redacted. Sensitive never may.
    #[must_use]
    pub fn allows_hosted(&self, class: DataClass) -> bool {
        class == DataClass::Public
    }

    /// `text` with names and identifiers swapped for placeholders, and the
    /// way back.
    #[must_use]
    pub fn redact(&self, text: &str) -> (String, Restore) {
        (text.to_owned(), Restore::identity())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stub_lets_only_public_text_go_hosted() {
        let g = Guard::new();
        assert!(g.allows_hosted(DataClass::Public));
        assert!(!g.allows_hosted(DataClass::Personal));
        assert!(!g.allows_hosted(DataClass::Sensitive));
        assert_eq!(g.assess("x", DataClass::Personal), DataClass::Personal);
        let (text, restore) = g.redact("hello");
        assert_eq!(restore.apply(&text), "hello");
    }

    #[test]
    fn restore_swaps_placeholders_back() {
        let r = Restore::from_pairs(vec![("[PERSON_1]".into(), "Sam".into())]);
        assert_eq!(r.apply("Ask [PERSON_1]."), "Ask Sam.");
    }
}
