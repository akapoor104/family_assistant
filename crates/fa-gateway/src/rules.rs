//! Step 1: decision tables the host evaluates (`decide.rules`).
//!
//! WP-4.4 fills this module. WP-4.1 ships `unavailable`, and the host's
//! `decide.rules` still answers `unavailable` without calling it.

/// A table that could not be evaluated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RulesError {
    /// There is no rules engine yet.
    #[error("decision tables are not available")]
    Unavailable,
}

/// Evaluates `table` (JSON from the plugin's `assets/`) on `input` (JSON);
/// returns JSON.
#[allow(clippy::needless_pass_by_value)]
pub fn evaluate(_table: &str, _input: &str) -> Result<String, RulesError> {
    Err(RulesError::Unavailable)
}

#[cfg(test)]
mod tests {
    #[test]
    fn unavailable_until_wp_4_4() {
        assert!(super::evaluate("{}", "{}").is_err());
    }
}
