//! Shared text and voice intake router.

/// Crate name, used by the placeholder test until real code lands.
pub const CRATE_NAME: &str = "fa-intake";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_set() {
        assert_eq!(CRATE_NAME, "fa-intake");
    }
}
