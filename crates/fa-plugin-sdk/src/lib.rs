//! What plugin authors import.

/// Crate name, used by the placeholder test until real code lands.
pub const CRATE_NAME: &str = "fa-plugin-sdk";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_set() {
        assert_eq!(CRATE_NAME, "fa-plugin-sdk");
    }
}
