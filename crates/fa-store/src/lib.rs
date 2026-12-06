//! SQLite storage: migrations, record store, encryption and audit log.

/// Crate name, used by the placeholder test until real code lands.
pub const CRATE_NAME: &str = "fa-store";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_set() {
        assert_eq!(CRATE_NAME, "fa-store");
    }
}
