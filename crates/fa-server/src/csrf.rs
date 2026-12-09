//! Cross-site request forgery protection (ARCHITECTURE section 9).
//!
//! Every request other than `GET`, `HEAD` and `OPTIONS` must:
//!
//! 1. come from the server's own origin: the `Origin` header equals the public
//!    origin, or, when a browser omits `Origin`, `Sec-Fetch-Site` is
//!    `same-origin`. A request with neither is refused;
//! 2. if it carries a session cookie, also carry the session's token in the
//!    `X-CSRF-Token` header (the page gets it from `GET /api/me`).
//!
//! The exception is `POST /api/pin/login`, which starts a session and may be
//! sent with a stale cookie; it still needs the origin check.
//!
//! Same-site cookies are the third layer, set in [`crate::cookies`].

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use subtle::ConstantTimeEq;

use crate::session::{csrf_token, token_from};
use crate::{ApiError, AppState};

/// Header carrying the token.
pub const CSRF_HEADER: &str = "x-csrf-token";

/// The one state-changing route that needs no token (see [`protect`]).
const PIN_LOGIN_PATH: &str = "/api/pin/login";
/// A display redeeming its enrol code holds no session either (WP-6.2).
const HUB_ENROL_PATH: &str = "/api/hub/enrol";

pub(crate) async fn protect(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    if matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        return next.run(request).await;
    }
    let headers = request.headers();
    if !same_origin(headers, &state.inner.origin) {
        return ApiError::Forbidden("cross_origin").into_response();
    }
    // PIN login starts a session, so a stale session cookie in the browser
    // must not block it. The origin check above still applies.
    if matches!(request.uri().path(), PIN_LOGIN_PATH | HUB_ENROL_PATH) {
        return next.run(request).await;
    }
    if let Some(token) = token_from(headers, state.inner.secure_cookies) {
        let expected = csrf_token(&token);
        let sent = headers
            .get(CSRF_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !bool::from(sent.as_bytes().ct_eq(expected.as_bytes())) {
            return ApiError::Forbidden("csrf").into_response();
        }
    }
    next.run(request).await
}

fn same_origin(headers: &HeaderMap, origin: &str) -> bool {
    match headers.get("origin") {
        Some(sent) => sent.as_bytes() == origin.as_bytes(),
        None => headers
            .get("sec-fetch-site")
            .is_some_and(|v| v.as_bytes() == b"same-origin"),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn origin_rules() {
        let origin = "https://family.example.org";
        let mut h = HeaderMap::new();
        assert!(!same_origin(&h, origin), "no origin information");
        h.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(same_origin(&h, origin));
        h.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!same_origin(&h, origin));
        h.insert(
            "origin",
            HeaderValue::from_static("https://family.example.org"),
        );
        assert!(same_origin(&h, origin), "Origin wins over Sec-Fetch-Site");
        h.insert("origin", HeaderValue::from_static("https://evil.example"));
        assert!(!same_origin(&h, origin));
        h.insert("origin", HeaderValue::from_static("null"));
        assert!(!same_origin(&h, origin));
    }
}
