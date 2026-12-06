//! WebAssembly runtime, plugin registry, hot-swap and host services.

/// Crate name, used by the placeholder test until real code lands.
pub const CRATE_NAME: &str = "fa-host";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_set() {
        assert_eq!(CRATE_NAME, "fa-host");
    }
}
