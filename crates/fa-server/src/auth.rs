//! `/auth/*`: Google sign-in and sign-out.
//!
//! | Route | Does |
//! |---|---|
//! | `GET /auth/google/start` | Sends the browser to Google, remembering state, nonce and PKCE verifier |
//! | `GET /auth/google/callback` | Verifies the answer, checks the allow-list, starts a session, sends the browser to `/` |
//! | `POST /auth/logout` | Ends the session and asks the browser to clear its caches |
//!
//! A failed sign-in lands on `/?login_error=<reason>`, where reason is one of
//! `cancelled`, `expired`, `not_allowed` or `failed`. The reason never says
//! whether an email exists on the allow-list beyond "not allowed".
//!
//! Allow-list rule: the verified Google email must equal a member's email.
//! The Google subject is recorded at first sign-in; afterwards a different
//! Google account presenting the same email (a recycled address) is refused.

use std::collections::HashMap;
use std::sync::Mutex;

use axum::Router;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use fa_core::Timestamp;
use fa_store::{NewSession, SessionToken, StoreError};
use serde::Deserialize;
use subtle::ConstantTimeEq;

use crate::cookies::{self, LOGIN_TTL_SECS};
use crate::oidc::LoginRequest;
use crate::rate_limit::client_key;
use crate::session::token_from;
use crate::{ApiError, AppState};

/// Sign-ins in flight at once; more are refused until some finish or expire.
const MAX_PENDING: usize = 256;
/// Browsers cap cookie lifetimes at 400 days. The server's own expiry
/// (sliding, [`crate::ServerConfig::session_ttl`]) is what really ends a session.
const SESSION_COOKIE_MAX_AGE: i64 = 400 * 24 * 3600;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/google/start", get(start))
        .route("/google/callback", get(callback))
        .route("/logout", post(logout))
}

/// Sign-ins waiting for their callback, by `state`. Held in memory: a restart
/// simply means starting the sign-in again.
#[derive(Default)]
pub(crate) struct PendingLogins {
    map: Mutex<HashMap<String, (LoginRequest, Timestamp)>>,
}

impl PendingLogins {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (LoginRequest, Timestamp)>> {
        self.map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn insert(&self, req: LoginRequest, now: Timestamp) -> bool {
        let mut map = self.lock();
        map.retain(|_, (_, at)| (now - *at).num_seconds() < LOGIN_TTL_SECS);
        if map.len() >= MAX_PENDING {
            return false;
        }
        map.insert(req.state.clone(), (req, now));
        true
    }

    /// Removes and returns the sign-in for `state` if it has not expired.
    fn take(&self, state: &str, now: Timestamp) -> Option<LoginRequest> {
        let (req, at) = self.lock().remove(state)?;
        ((now - at).num_seconds() < LOGIN_TTL_SECS).then_some(req)
    }
}

pub(crate) fn rate_limited(state: &AppState, request: &Request) -> Result<(), ApiError> {
    rate_limited_for(state, request.headers(), request.extensions())
}

/// Counts one login-route request (Google or PIN) against the limits.
pub(crate) fn rate_limited_for(
    state: &AppState,
    headers: &HeaderMap,
    extensions: &axum::http::Extensions,
) -> Result<(), ApiError> {
    let key = client_key(
        headers,
        extensions,
        state.config().client_ip_header.as_ref(),
    );
    if state.inner.login_limiter.allow(&key, state.now()) {
        Ok(())
    } else {
        tracing::warn!("login rate limit reached");
        Err(ApiError::TooManyRequests)
    }
}

async fn start(State(state): State<AppState>, request: Request) -> Result<Response, ApiError> {
    rate_limited(&state, &request)?;
    let oidc = state
        .inner
        .oidc
        .as_ref()
        .ok_or(ApiError::Unavailable("sign_in_not_configured"))?;
    let req = LoginRequest::generate().map_err(|e| {
        tracing::error!(error = %e, "cannot start sign-in");
        ApiError::Internal
    })?;
    let url = oidc.authorization_url(&req).await.map_err(|e| {
        tracing::warn!(error = %e, "identity provider unavailable");
        ApiError::Unavailable("identity_provider")
    })?;
    if !state.inner.pending.insert(req.clone(), state.now()) {
        tracing::warn!("too many sign-ins in flight");
        return Err(ApiError::TooManyRequests);
    }
    let cookie = cookies::set_login(&req.state, state.inner.secure_cookies);
    Ok(([(header::SET_COOKIE, cookie)], Redirect::to(url.as_str())).into_response())
}

#[derive(Debug, Deserialize)]
struct CallbackParams {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn callback(
    State(state): State<AppState>,
    Query(params): Query<CallbackParams>,
    request: Request,
) -> Response {
    if let Err(e) = rate_limited(&state, &request) {
        return e.into_response();
    }
    // A consent for Calendar or Tasks (WP-3.3) comes back to the same address;
    // its `state` was remembered by `POST /api/google/connect`.
    if let Some(pending) = params
        .state
        .as_deref()
        .and_then(|s| state.inner.connects.take(s, state.now()))
    {
        return crate::google::finish_connect(
            &state,
            pending,
            params.code,
            params.error.is_some(),
            request.headers(),
        )
        .await;
    }
    let secure = state.inner.secure_cookies;
    let clear_login = (header::SET_COOKIE, cookies::clear_login(secure));
    match complete(&state, params, request.headers()).await {
        Ok(token) => {
            let session = cookies::set_session(token.as_str(), SESSION_COOKIE_MAX_AGE, secure);
            // AppendHeaders: a plain header array would keep only one Set-Cookie.
            (
                AppendHeaders([clear_login, (header::SET_COOKIE, session)]),
                Redirect::to("/"),
            )
                .into_response()
        }
        Err(reason) => (
            [clear_login],
            Redirect::to(&format!("/?login_error={reason}")),
        )
            .into_response(),
    }
}

/// Runs the callback checks. The error is the reason code shown to the user.
async fn complete(
    state: &AppState,
    params: CallbackParams,
    headers: &HeaderMap,
) -> Result<SessionToken, &'static str> {
    let now = state.now();
    let secure = state.inner.secure_cookies;
    if params.error.is_some() {
        return Err("cancelled");
    }
    let (Some(code), Some(returned_state)) = (params.code, params.state) else {
        return Err("failed");
    };
    // The cookie ties the callback to the browser that started the sign-in.
    let cookie_state = cookies::get(headers, cookies::login_name(secure)).ok_or("expired")?;
    if !bool::from(cookie_state.as_bytes().ct_eq(returned_state.as_bytes())) {
        tracing::warn!("sign-in refused: state does not match this browser");
        return Err("failed");
    }
    let req = state
        .inner
        .pending
        .take(&returned_state, now)
        .ok_or("expired")?;
    let oidc = state.inner.oidc.as_ref().ok_or("failed")?;
    let identity = oidc.exchange(&code, &req, now).await.map_err(|e| {
        tracing::warn!(error = %e, "sign-in failed");
        "failed"
    })?;

    let store = state.store();
    let internal = |e: StoreError| {
        tracing::error!(error = %e, "store error during sign-in");
        "failed"
    };
    let member = store
        .members()
        .by_email(&identity.email)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            tracing::info!("sign-in refused: email is not on the allow-list");
            "not_allowed"
        })?;
    match member.google_subject.as_deref() {
        Some(subject) if subject == identity.subject => {}
        Some(_) => {
            tracing::warn!(member = %member.id, "sign-in refused: a different Google account uses this member's email");
            return Err("not_allowed");
        }
        None => {
            let bound = store
                .members()
                .set_google_subject(&member.id, &identity.subject, now)
                .await
                .map_err(|e| match e {
                    StoreError::Conflict(_) => {
                        tracing::warn!(member = %member.id, "sign-in refused: Google account already belongs to another member");
                        "not_allowed"
                    }
                    other => internal(other),
                })?;
            if !bound {
                return Err("failed");
            }
        }
    }

    // A new token on every sign-in; any session this browser held ends.
    if let Some(old) = token_from(headers, secure) {
        store.sessions().revoke(&old).await.map_err(internal)?;
    }
    let (token, _) = store
        .sessions()
        .create(
            NewSession {
                member_id: member.id.clone(),
                expires_at: now + state.config().session_ttl,
                google_auth_at: Some(now),
            },
            now,
        )
        .await
        .map_err(internal)?;
    tracing::info!(member = %member.id, "signed in with Google");
    Ok(token)
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    let secure = state.inner.secure_cookies;
    if let Some(token) = token_from(&headers, secure) {
        state.store().sessions().revoke(&token).await?;
    }
    Ok((
        StatusCode::NO_CONTENT,
        [
            (header::SET_COOKIE, cookies::clear_session(secure)),
            (
                HeaderName::from_static("clear-site-data"),
                HeaderValue::from_static("\"cache\", \"storage\""),
            ),
        ],
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;

    use super::*;

    fn at(s: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    #[test]
    fn pending_logins_are_single_use_and_expire() {
        let pending = PendingLogins::default();
        let t = at("2026-12-06T10:00:00Z");
        let a = LoginRequest::generate().unwrap();
        let b = LoginRequest::generate().unwrap();
        assert!(pending.insert(a.clone(), t));
        assert!(pending.insert(b.clone(), t));
        assert!(pending.take(&a.state, t).is_some());
        assert!(pending.take(&a.state, t).is_none(), "single use");
        assert!(
            pending.take(&b.state, at("2026-12-06T10:10:00Z")).is_none(),
            "expired"
        );
        assert!(pending.take("unknown", t).is_none());
    }

    #[test]
    fn pending_logins_are_capped() {
        let pending = PendingLogins::default();
        let t = at("2026-12-06T10:00:00Z");
        for _ in 0..MAX_PENDING {
            assert!(pending.insert(LoginRequest::generate().unwrap(), t));
        }
        assert!(!pending.insert(LoginRequest::generate().unwrap(), t));
        // Expired entries make room again.
        let later = at("2026-12-06T10:10:00Z");
        assert!(pending.insert(LoginRequest::generate().unwrap(), later));
    }
}
