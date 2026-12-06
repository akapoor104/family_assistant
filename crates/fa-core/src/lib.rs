//! Shared types: ids, roles, consent, events and data classes.

/// Crate name, used by the placeholder test until real code lands.
pub const CRATE_NAME: &str = "fa-core";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_set() {
        assert_eq!(CRATE_NAME, "fa-core");
    }
}
