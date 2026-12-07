//! The server's clock. Injected so tests can move time.

use std::sync::Arc;

use fa_core::Timestamp;

/// Returns the current time.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// The real clock, in UTC.
#[must_use]
pub fn system_clock() -> Clock {
    Arc::new(|| chrono::Utc::now().fixed_offset())
}
