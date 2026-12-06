//! Decision ladder: rules, local model, Jev, cloud LLMs, budget and privacy guard.

/// Crate name, used by the placeholder test until real code lands.
pub const CRATE_NAME: &str = "fa-gateway";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_set() {
        assert_eq!(CRATE_NAME, "fa-gateway");
    }
}
