//! Event bus, scheduler and tasks.

/// Crate name, used by the placeholder test until real code lands.
pub const CRATE_NAME: &str = "fa-bus";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_set() {
        assert_eq!(CRATE_NAME, "fa-bus");
    }
}
