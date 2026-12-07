//! Fixed-window rate limit for the login routes.
//!
//! Counts are kept per client address and in total. The window is aligned to
//! the clock (`now / window`), and all counts reset when it moves on, so
//! memory is bounded by the global limit.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;

use axum::extract::ConnectInfo;
use axum::http::{Extensions, HeaderMap, HeaderName};
use fa_core::Timestamp;

use crate::config::LoginLimits;

pub(crate) struct RateLimiter {
    limits: LoginLimits,
    state: Mutex<Window>,
}

#[derive(Default)]
struct Window {
    index: i64,
    total: u32,
    per_client: HashMap<String, u32>,
}

impl RateLimiter {
    pub(crate) fn new(limits: LoginLimits) -> Self {
        Self {
            limits,
            state: Mutex::new(Window::default()),
        }
    }

    /// Counts one request from `client`; false if it is over a limit.
    pub(crate) fn allow(&self, client: &str, now: Timestamp) -> bool {
        let window_secs = i64::try_from(self.limits.window.as_secs().max(1)).unwrap_or(i64::MAX);
        let index = now.timestamp().div_euclid(window_secs);
        let mut w = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if w.index != index {
            *w = Window {
                index,
                ..Window::default()
            };
        }
        if w.total >= self.limits.global {
            return false;
        }
        let count = w.per_client.entry(client.to_owned()).or_insert(0);
        if *count >= self.limits.per_client {
            return false;
        }
        *count += 1;
        w.total += 1;
        true
    }
}

/// The client address: the configured tunnel header if set and present,
/// otherwise the TCP peer.
pub(crate) fn client_key(
    headers: &HeaderMap,
    extensions: &Extensions,
    header: Option<&HeaderName>,
) -> String {
    if let Some(name) = header
        && let Some(value) = headers.get(name).and_then(|v| v.to_str().ok())
        && let Some(first) = value.split(',').next()
        && !first.trim().is_empty()
    {
        return first.trim().to_owned();
    }
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map_or_else(|| "unknown".to_owned(), |c| c.0.ip().to_string())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use chrono::DateTime;

    use super::*;

    fn at(s: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    #[test]
    fn per_client_and_global_limits_reset_each_window() {
        let limiter = RateLimiter::new(LoginLimits {
            per_client: 2,
            global: 3,
            window: Duration::from_secs(60),
        });
        let t = at("2026-12-06T10:00:05Z");
        assert!(limiter.allow("a", t));
        assert!(limiter.allow("a", t));
        assert!(!limiter.allow("a", t), "per-client limit");
        assert!(limiter.allow("b", t));
        assert!(!limiter.allow("c", t), "global limit");
        let next = at("2026-12-06T10:01:00Z");
        assert!(limiter.allow("a", next));
        assert!(limiter.allow("c", next));
    }

    #[test]
    fn client_key_prefers_configured_header() {
        let mut headers = HeaderMap::new();
        let mut ext = Extensions::new();
        assert_eq!(client_key(&headers, &ext, None), "unknown");
        ext.insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 7], 4000))));
        let header = HeaderName::from_static("cf-connecting-ip");
        assert_eq!(client_key(&headers, &ext, Some(&header)), "10.0.0.7");
        headers.insert("cf-connecting-ip", "203.0.113.9".parse().unwrap());
        assert_eq!(client_key(&headers, &ext, Some(&header)), "203.0.113.9");
        assert_eq!(
            client_key(&headers, &ext, None),
            "10.0.0.7",
            "header ignored unless configured"
        );
    }
}
