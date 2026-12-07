//! API errors and their JSON form: `{"error": "<code>"}`.
//!
//! Codes are short and stable; details go to the log, never to the client,
//! and never include tokens, emails or stored values.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use fa_store::StoreError;
use thiserror::Error;

/// An error answered to the client.
#[derive(Debug, Error)]
pub enum ApiError {
    /// No valid session.
    #[error("not signed in")]
    Unauthorized,
    /// Refused, with a short reason code.
    #[error("forbidden: {0}")]
    Forbidden(&'static str),
    /// No such route or thing.
    #[error("not found")]
    NotFound,
    /// Rate limit hit.
    #[error("too many requests")]
    TooManyRequests,
    /// A feature is not configured or a dependency is down.
    #[error("unavailable: {0}")]
    Unavailable(&'static str),
    /// Any other status with its code, e.g. `400 invalid`, `409 conflict`,
    /// `502 plugin_failed`.
    #[error("{1}")]
    Status(StatusCode, &'static str),
    /// Anything else; the cause has been logged.
    #[error("internal error")]
    Internal,
}

impl ApiError {
    fn status_and_code(&self) -> (StatusCode, &'static str) {
        match self {
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
            Self::Forbidden(code) => (StatusCode::FORBIDDEN, code),
            Self::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            Self::TooManyRequests => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
            Self::Unavailable(code) => (StatusCode::SERVICE_UNAVAILABLE, code),
            Self::Status(status, code) => (*status, code),
            Self::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code) = self.status_and_code();
        (status, Json(serde_json::json!({ "error": code }))).into_response()
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        tracing::error!(error = %e, "store error");
        Self::Internal
    }
}
