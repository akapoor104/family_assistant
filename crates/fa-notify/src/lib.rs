//! Notifications: in-app inbox, email, web push, Google Calendar and Tasks.

/// Crate name, used by the placeholder test until real code lands.
pub const CRATE_NAME: &str = "fa-notify";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_set() {
        assert_eq!(CRATE_NAME, "fa-notify");
    }
}
