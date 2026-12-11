//! The signed-in member of a request.
//!
//! Handlers that need a member take [`CurrentSession`] as an argument; a
//! request without a valid session is answered `401`.

use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::request::Parts;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fa_core::Timestamp;
use fa_store::{Member, Session, SessionToken};
use sha2::{Digest, Sha256};

use crate::{ApiError, AppState, cookies};

/// A session is written back (sliding expiry) at most this often.
const TOUCH_EVERY_SECS: i64 = 300;

/// The member behind the request's session cookie.
#[derive(Debug)]
pub struct CurrentSession {
    /// Who is signed in.
    pub member: Member,
    /// The session row.
    pub session: Session,
}

impl CurrentSession {
    /// True if the member signed in with Google within `max_age`. Sensitive
    /// actions (changing sharing, approving plugins, restore) require this.
    #[must_use]
    pub fn google_auth_within(&self, now: Timestamp, max_age: chrono::Duration) -> bool {
        self.session
            .google_auth_at
            .is_some_and(|at| at <= now && now - at <= max_age)
    }
}

/// The session token from the request's cookie, if any.
pub(crate) fn token_from(headers: &HeaderMap, secure: bool) -> Option<SessionToken> {
    cookies::get(headers, cookies::session_name(secure)).map(|v| SessionToken::from_cookie(&v))
}

/// The cross-site request token for a session. Derived from the session
/// token, which the page cannot read (the cookie is `HttpOnly`), so only the
/// server can tell the page what it is (`GET /api/me`).
pub(crate) fn csrf_token(token: &SessionToken) -> String {
    let mut h = Sha256::new();
    h.update(b"fa-csrf-v1\0");
    h.update(token.as_str().as_bytes());
    URL_SAFE_NO_PAD.encode(h.finalize())
}

impl FromRequestParts<AppState> for CurrentSession {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token =
            token_from(&parts.headers, state.inner.secure_cookies).ok_or(ApiError::Unauthorized)?;
        let now = state.now();
        let store = state.store();
        let mut session = store
            .sessions()
            .find(&token, now)
            .await?
            .ok_or(ApiError::Unauthorized)?;
        if (now - session.last_seen_at).num_seconds() >= TOUCH_EVERY_SECS {
            // PIN sessions come from enrolled, possibly shared, devices and
            // idle out sooner.
            let ttl = if store.sessions().device_of(&token).await?.is_some() {
                state.config().pin_session_ttl
            } else {
                state.config().session_ttl
            };
            let expires_at = now + ttl;
            if store.sessions().touch(&token, now, expires_at).await? {
                session.last_seen_at = now;
                session.expires_at = expires_at;
            }
        }
        let member = store
            .members()
            .get(&session.member_id)
            .await?
            .ok_or(ApiError::Unauthorized)?;
        Ok(Self { member, session })
    }
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use fa_core::{MemberId, Mode, Role};

    use super::*;

    fn at(s: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    #[test]
    fn csrf_token_is_stable_and_per_session() {
        let a = SessionToken::from_cookie("token-a");
        let b = SessionToken::from_cookie("token-b");
        assert_eq!(
            csrf_token(&a),
            csrf_token(&SessionToken::from_cookie("token-a"))
        );
        assert_ne!(csrf_token(&a), csrf_token(&b));
        assert_eq!(csrf_token(&a).len(), 43);
        assert!(!csrf_token(&a).contains("token-a"));
    }

    #[test]
    fn recent_google_sign_in() {
        let now = at("2026-12-06T10:10:00Z");
        let mut cs = CurrentSession {
            member: Member {
                id: MemberId::parse("m_a").unwrap(),
                name: "A".into(),
                role: Role::Adult,
                mode: Mode::Standard,
                birth_year: None,
                generation: None,
                email: None,
                google_subject: None,
                pin_hash: None,
                created_at: now,
                updated_at: now,
            },
            session: Session {
                member_id: MemberId::parse("m_a").unwrap(),
                created_at: now,
                last_seen_at: now,
                expires_at: now,
                google_auth_at: Some(at("2026-12-06T10:00:00Z")),
            },
        };
        let ten = chrono::Duration::minutes(10);
        assert!(cs.google_auth_within(now, ten));
        assert!(!cs.google_auth_within(at("2026-12-06T10:10:01Z"), ten));
        cs.session.google_auth_at = None;
        assert!(!cs.google_auth_within(now, ten));
    }
}
