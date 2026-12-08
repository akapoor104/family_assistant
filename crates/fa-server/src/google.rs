//! Google Calendar and Tasks connection (WP-3.3).
//!
//! | Route | Does |
//! |---|---|
//! | `GET /api/google` | Whether sync is available, and for the signed-in member which of `calendar` and `tasks` are on, broken, and when they last synced. For admins also `drive`: the Drive backup connection and how the last copy went (WP-3.4) |
//! | `POST /api/google/connect` | `{features:["calendar","tasks"]}`: starts the incremental consent and answers `{url}` for the browser to open. `["drive"]` (alone, admins only, one admin at a time) connects Drive backup |
//! | `DELETE /api/google/{feature}` | Turns one feature off: removes what was mirrored, and revokes and deletes the token when it was the last. `drive` (admins) turns Drive backup off |
//!
//! Google sends the browser back to the same `/auth/google/callback` as
//! sign-in (so no second redirect URI is registered); `auth::callback` hands a
//! `state` it finds in [`PendingConnects`] to [`finish_connect`]. Connecting
//! and disconnecting need a session that began with Google sign-in (a PIN
//! session cannot), and nothing is asked of Google before the member presses
//! the button (ARCHITECTURE section 9).

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use fa_core::{MemberId, Role, Timestamp};
use fa_google::{AccessError, GoogleAccess, OAuthClient, Pkce};
use fa_notify::google_sync::{GoogleSync, HttpGoogleApi, SyncConfig};
use fa_notify::{Clock, Notifier};
use fa_store::{GoogleScope, GrantStatus, Store};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::cookies::LOGIN_TTL_SECS;
use crate::session::token_from;
use crate::{ApiError, AppState, CurrentSession, ServerConfig};

/// Consents in flight at once; more are refused until some finish or expire.
const MAX_PENDING: usize = 64;

/// The features a member can turn on from Settings. Drive is the admin's
/// backup (WP-3.4): [`scope_for`] allows it for admins only.
const FEATURES: [GoogleScope; 2] = [GoogleScope::Calendar, GoogleScope::Tasks];

/// What `main` attaches: token access, and the sync that uses it.
#[derive(Clone)]
pub struct GoogleSupport {
    access: Arc<GoogleAccess>,
    sync: GoogleSync,
}

impl std::fmt::Debug for GoogleSupport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleSupport").finish_non_exhaustive()
    }
}

impl GoogleSupport {
    /// The sync service, for `main` to start its worker.
    #[must_use]
    pub fn sync(&self) -> &GoogleSync {
        &self.sync
    }
}

/// Builds the Google support, or `None` when `FA_GOOGLE_CLIENT_ID` is not set
/// (the same client id and secret as sign-in).
pub fn build(
    store: Store,
    config: &ServerConfig,
    notifier: Notifier,
    clock: Clock,
) -> Result<Option<GoogleSupport>, String> {
    let Some(google) = &config.google else {
        return Ok(None);
    };
    let oauth = OAuthClient::new(
        google.client_id.clone(),
        google.client_secret.expose(),
        config.google_endpoints.clone(),
    )
    .map_err(|e| e.to_string())?;
    let access = Arc::new(GoogleAccess::new(oauth, store.clone()));
    let api = HttpGoogleApi::new(&config.google_endpoints).map_err(|e| e.to_string())?;
    let sync = GoogleSync::new(
        store,
        notifier,
        access.clone(),
        Arc::new(api),
        SyncConfig::new(
            config.timezone,
            config.public_url.as_str().trim_end_matches('/'),
        ),
        clock,
    );
    Ok(Some(GoogleSupport { access, sync }))
}

/// A consent waiting for its callback.
pub(crate) struct PendingConnect {
    member: MemberId,
    pkce: Pkce,
    scopes: BTreeSet<GoogleScope>,
    at: Timestamp,
}

/// Consents waiting for Google, by `state`. In memory: a restart means
/// pressing the button again.
#[derive(Default)]
pub(crate) struct PendingConnects {
    map: Mutex<HashMap<String, PendingConnect>>,
}

impl PendingConnects {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, PendingConnect>> {
        self.map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn insert(&self, pending: PendingConnect) -> bool {
        let mut map = self.lock();
        let now = pending.at;
        map.retain(|_, p| (now - p.at).num_seconds() < LOGIN_TTL_SECS);
        if map.len() >= MAX_PENDING {
            return false;
        }
        map.insert(pending.pkce.state.clone(), pending);
        true
    }

    /// Removes and returns the consent for `state` if it has not expired.
    pub(crate) fn take(&self, state: &str, now: Timestamp) -> Option<PendingConnect> {
        let p = self.lock().remove(state)?;
        ((now - p.at).num_seconds() < LOGIN_TTL_SECS).then_some(p)
    }
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/google", get(status))
        .route("/google/connect", post(connect))
        .route("/google/{feature}", delete(disconnect))
}

fn support(state: &AppState) -> Result<&GoogleSupport, ApiError> {
    state
        .google()
        .ok_or(ApiError::Unavailable("google_not_configured"))
}

/// Connecting needs a Google sign-in (a PIN session, and so a child, has none).
fn require_google_session(current: &CurrentSession) -> Result<(), ApiError> {
    if current.session.google_auth_at.is_none() {
        return Err(ApiError::Forbidden("google_sign_in_required"));
    }
    Ok(())
}

/// The scope named `name`. Drive exists only for admins: for anyone else it
/// is as unknown as any other name.
fn scope_for(name: &str, current: &CurrentSession) -> Result<GoogleScope, ApiError> {
    GoogleScope::parse(name)
        .filter(|s| {
            FEATURES.contains(s) || (*s == GoogleScope::Drive && current.member.role == Role::Admin)
        })
        .ok_or(ApiError::Status(StatusCode::BAD_REQUEST, "invalid"))
}

/// What the admin sees of Drive backup: whether Drive is connected (by them
/// or by another admin), whether the connection works, and how the last copy
/// went. Failure is a code, never Google's message.
async fn drive_status(state: &AppState, me: &MemberId) -> Result<Value, ApiError> {
    let holders = state
        .store()
        .google()
        .with_scope(GoogleScope::Drive)
        .await?;
    let mine = holders.iter().find(|g| &g.member == me);
    let holder = mine.or(holders.first());
    let copy = state.store().drive_backup().state().await?;
    Ok(json!({
        "connected": holder.is_some(),
        "mine": mine.is_some(),
        "broken": holder.is_some_and(|g| g.status == GrantStatus::Broken),
        "last_ok_at": copy.last_ok_at.map(|t| t.to_rfc3339()),
        "last_failure_at": copy.last_failure_at.map(|t| t.to_rfc3339()),
        "failure": copy.failure.filter(|_| copy.failing()).map(fa_store::DriveFailure::name),
    }))
}

async fn status(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let available = state.google().is_some();
    let grant = state.store().google().get(&current.member.id).await?;
    let sync = state
        .store()
        .google()
        .sync_state(&current.member.id)
        .await?;
    let features: Vec<Value> = FEATURES
        .iter()
        .map(|f| {
            let on = grant.as_ref().is_some_and(|g| g.scopes.contains(f));
            json!({
                "name": f.name(),
                "connected": on,
                "broken": on && grant.as_ref().is_some_and(|g| g.status == GrantStatus::Broken),
            })
        })
        .collect();
    let mut body = json!({
        "available": available,
        "can_connect": available && current.session.google_auth_at.is_some(),
        "features": features,
        "last_synced_at": sync.last_synced_at.map(|t| t.to_rfc3339()),
        "retrying": sync.failures > 0,
    });
    if available && current.member.role == Role::Admin {
        body["drive"] = drive_status(&state, &current.member.id).await?;
    }
    Ok(Json(body))
}

#[derive(Debug, Deserialize)]
struct ConnectBody {
    features: Vec<String>,
}

async fn connect(
    State(state): State<AppState>,
    current: CurrentSession,
    Json(body): Json<ConnectBody>,
) -> Result<Json<Value>, ApiError> {
    let support = support(&state)?;
    require_google_session(&current)?;
    let scopes: BTreeSet<GoogleScope> = body
        .features
        .iter()
        .map(|f| scope_for(f, &current))
        .collect::<Result<_, _>>()?;
    if scopes.is_empty() {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST, "invalid"));
    }
    if scopes.contains(&GoogleScope::Drive) {
        // Drive backup is its own consent, with its own wording on Google's page.
        if scopes.len() > 1 {
            return Err(ApiError::Status(StatusCode::BAD_REQUEST, "invalid"));
        }
        // One Drive connection for the whole family's backup.
        let holders = state
            .store()
            .google()
            .with_scope(GoogleScope::Drive)
            .await?;
        if holders.iter().any(|g| g.member != current.member.id) {
            return Err(ApiError::Status(
                StatusCode::CONFLICT,
                "drive_connected_by_another_admin",
            ));
        }
    }
    let pkce = Pkce::generate().map_err(|e| {
        tracing::error!(error = %e, "cannot start Google connection");
        ApiError::Internal
    })?;
    let url = support.access.oauth().authorization_url(
        &scopes,
        &state.config().callback_url(),
        &pkce,
        current.member.email.as_deref(),
    );
    let pending = PendingConnect {
        member: current.member.id.clone(),
        pkce,
        scopes,
        at: state.now(),
    };
    if !state.inner.connects.insert(pending) {
        return Err(ApiError::TooManyRequests);
    }
    Ok(Json(json!({ "url": url.as_str() })))
}

async fn disconnect(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let support = support(&state)?;
    require_google_session(&current)?;
    let scope = scope_for(&name, &current)?;
    let scopes = BTreeSet::from([scope]);
    if scope == GoogleScope::Drive {
        return disconnect_drive(&state, support, &current, &scopes).await;
    }
    match support.sync.disconnect(&current.member.id, &scopes).await {
        Ok(cleaned) => Ok(Json(json!({ "cleaned": cleaned }))),
        Err(AccessError::Transient(e)) => {
            // Nothing was deleted: the revoke did not reach Google.
            tracing::warn!(reason = %e, "Google disconnect could not revoke; try again");
            Err(ApiError::Status(
                StatusCode::BAD_GATEWAY,
                "google_unavailable",
            ))
        }
        Err(e) => {
            tracing::error!(error = %e, "Google disconnect failed");
            Err(ApiError::Internal)
        }
    }
}

/// Turns Drive backup off for this admin: revokes the token at Google (when
/// Drive was its last scope) and forgets how the last copy went. Files already
/// on Drive stay there; the admin can delete the folder in Drive.
async fn disconnect_drive(
    state: &AppState,
    support: &GoogleSupport,
    current: &CurrentSession,
    scopes: &BTreeSet<GoogleScope>,
) -> Result<Json<Value>, ApiError> {
    let held = state
        .store()
        .google()
        .get(&current.member.id)
        .await?
        .is_some_and(|g| g.scopes.contains(&GoogleScope::Drive));
    match support
        .access
        .disconnect(&current.member.id, scopes, state.now())
        .await
    {
        Ok(()) => {
            // Another admin's connection is not this admin's to reset.
            if held {
                state.store().drive_backup().clear().await?;
            }
            Ok(Json(json!({ "cleaned": true })))
        }
        Err(AccessError::Transient(e)) => {
            tracing::warn!(reason = %e, "Drive disconnect could not revoke; try again");
            Err(ApiError::Status(
                StatusCode::BAD_GATEWAY,
                "google_unavailable",
            ))
        }
        Err(e) => {
            tracing::error!(error = %e, "Drive disconnect failed");
            Err(ApiError::Internal)
        }
    }
}

fn settings_redirect(outcome: &str) -> Response {
    Redirect::to(&format!("/settings?{outcome}")).into_response()
}

/// Where the browser lands: Settings, or for the Drive backup consent the
/// System screen, where its control is (`?drive=connected` or `?drive_error=...`).
fn back(drive: bool, outcome: &str) -> Response {
    if drive {
        let outcome = outcome
            .replace("google_error=", "drive_error=")
            .replace("google=", "drive=");
        Redirect::to(&format!("/settings/system?{outcome}")).into_response()
    } else {
        settings_redirect(outcome)
    }
}

/// Google's callback for a consent started by [`connect`]. Always redirects
/// to Settings with `google=connected` or `google_error=<reason>`.
pub(crate) async fn finish_connect(
    state: &AppState,
    pending: PendingConnect,
    code: Option<String>,
    cancelled: bool,
    headers: &HeaderMap,
) -> Response {
    let now = state.now();
    let drive = pending.scopes.contains(&GoogleScope::Drive);
    if cancelled {
        return back(drive, "google_error=cancelled");
    }
    let (Some(support), Some(code)) = (state.google(), code) else {
        return back(drive, "google_error=failed");
    };
    // The browser must still be signed in as the member who asked.
    let signed_in = match token_from(headers, state.inner.secure_cookies) {
        Some(token) => state
            .store()
            .sessions()
            .find(&token, now)
            .await
            .ok()
            .flatten(),
        None => None,
    };
    if signed_in.is_none_or(|s| s.member_id != pending.member) {
        tracing::warn!("Google connection refused: session does not match");
        return back(drive, "google_error=expired");
    }
    let redirect = state.config().callback_url();
    let grant = match support
        .access
        .oauth()
        .exchange_code(&code, &pending.pkce, &redirect)
        .await
    {
        Ok(g) => g,
        Err(e) => {
            tracing::warn!(error = %e, "Google connection failed");
            return back(drive, "google_error=failed");
        }
    };
    // The member can untick scopes on Google's page: keep what was allowed.
    let allowed: BTreeSet<GoogleScope> = grant
        .scopes
        .intersection(&pending.scopes)
        .copied()
        .collect();
    if allowed.is_empty() {
        return back(drive, "google_error=cancelled");
    }
    if let Err(e) = state
        .store()
        .google()
        .connect(
            &pending.member,
            &allowed,
            grant.refresh_token.as_deref(),
            now,
        )
        .await
    {
        tracing::error!(error = %e, "could not store the Google grant");
        return back(drive, "google_error=failed");
    }
    tracing::info!(member = %pending.member, "Google connected");
    if allowed.contains(&GoogleScope::Drive)
        && let Err(e) = state.store().drive_backup().clear().await
    {
        tracing::warn!(error = %e, "could not reset the Drive backup status");
    }
    if !allowed.iter().any(|s| FEATURES.contains(s)) {
        return back(drive, "google=connected");
    }
    let sync = support.sync.clone();
    let member = pending.member;
    tokio::spawn(async move {
        if let Err(e) = sync.sync_member(&member).await {
            tracing::error!(error = %e, "first Google sync failed");
        }
    });
    back(drive, "google=connected")
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;

    use super::*;

    fn at(s: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    fn pending(t: Timestamp) -> PendingConnect {
        PendingConnect {
            member: MemberId::parse("m_a").unwrap(),
            pkce: Pkce::generate().unwrap(),
            scopes: BTreeSet::from([GoogleScope::Calendar]),
            at: t,
        }
    }

    #[test]
    fn pending_connects_are_single_use_expire_and_are_capped() {
        let p = PendingConnects::default();
        let t = at("2026-12-07T10:00:00Z");
        let a = pending(t);
        let state = a.pkce.state.clone();
        assert!(p.insert(a));
        assert!(p.take(&state, t).is_some());
        assert!(p.take(&state, t).is_none(), "single use");

        let b = pending(t);
        let state = b.pkce.state.clone();
        assert!(p.insert(b));
        assert!(
            p.take(&state, at("2026-12-07T10:11:00Z")).is_none(),
            "expired"
        );

        for _ in 0..MAX_PENDING {
            assert!(p.insert(pending(t)));
        }
        assert!(!p.insert(pending(t)));
        assert!(
            p.insert(pending(at("2026-12-07T10:20:00Z"))),
            "old ones make room"
        );
    }
}
