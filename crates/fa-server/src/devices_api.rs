//! Enrolled devices and PIN login (WP-2.1; DESIGN_SPEC section 3).
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | `GET /api/devices` | admin | Every enrolled device |
//! | `POST /api/devices` | admin | Enrols the browser making the request and sets its device cookie |
//! | `POST /api/devices/{id}/revoke` | admin | Revokes a device and ends its PIN sessions |
//! | `GET /api/devices/current` | any member | The device this browser is enrolled as, if any |
//! | `GET /api/pin/profiles` | enrolled device | The profiles that may sign in with a PIN here |
//! | `POST /api/pin/login` | enrolled device | Signs in with `{member_id, pin}` |
//!
//! PIN login works only in a browser holding a valid device cookie. A shared
//! device offers every profile with a PIN that may use one (children, and
//! adults an admin allowed); a personal device offers only its owner's. A
//! wrong PIN is counted before anything else can happen: the fifth locks the
//! profile (`423 locked`) until a guardian, or an admin for an adult, unlocks
//! it. Attempts are rate limited with the Google sign-in routes (DECISIONS
//! 55) and are handled one at a time, so parallel guesses cannot get past the
//! lock.
//!
//! A PIN session has no Google sign-in time, so it never counts as a recent
//! one: sensitive actions still ask for Google.

use axum::extract::{Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use fa_core::{MemberId, Timestamp};
use fa_store::{Device, DeviceKind, DeviceToken, Member, NewDevice, NewSession, StoreError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::rate_limited_for;
use crate::people::{
    JsonBody, MAX_PIN_ATTEMPTS, invalid, new_id, require_admin, require_admin_change,
};
use crate::session::token_from;
use crate::{ApiError, AppState, CurrentSession, cookies, pin};

/// Browsers cap cookie lifetimes at 400 days; the device cookie asks for that.
const DEVICE_COOKIE_MAX_AGE: i64 = 400 * 24 * 3600;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/devices", get(list).post(enrol))
        .route("/devices/current", get(current_device))
        .route("/devices/{id}/revoke", post(revoke))
        .route("/pin/profiles", get(profiles))
        .route("/pin/login", post(login))
}

fn device_json(d: &Device, current: Option<&str>) -> Value {
    json!({
        "id": d.id,
        "name": d.name,
        "kind": kind_text(d.kind),
        "member_id": d.member_id,
        "created_at": d.created_at.to_rfc3339(),
        "last_seen_at": d.last_seen_at.to_rfc3339(),
        "revoked_at": d.revoked_at.as_ref().map(Timestamp::to_rfc3339),
        "current": current == Some(d.id.as_str()),
    })
}

fn kind_text(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Personal => "personal",
        DeviceKind::Shared => "shared",
    }
}

/// The enrolled, non-revoked device this browser holds a cookie for.
pub(crate) async fn device_from(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<Device>, ApiError> {
    let Some(value) = cookies::get(headers, cookies::device_name(state.inner.secure_cookies))
    else {
        return Ok(None);
    };
    Ok(state
        .store()
        .devices()
        .by_token(&DeviceToken::from_cookie(&value))
        .await?)
}

async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_admin(&current)?;
    let here = device_from(&state, &headers).await?.map(|d| d.id);
    let devices = state.store().devices().list().await?;
    let out: Vec<Value> = devices
        .iter()
        .map(|d| device_json(d, here.as_deref()))
        .collect();
    Ok(Json(json!({ "devices": out })))
}

async fn current_device(
    State(state): State<AppState>,
    _current: CurrentSession,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let device = device_from(&state, &headers).await?;
    Ok(Json(json!({
        "device": device.map(|d| json!({ "id": d.id, "name": d.name, "kind": kind_text(d.kind) })),
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum KindBody {
    Personal,
    Shared,
}

#[derive(Debug, Deserialize)]
struct EnrolBody {
    name: String,
    kind: KindBody,
    /// The owner of a personal device.
    member_id: Option<MemberId>,
}

async fn enrol(
    State(state): State<AppState>,
    current: CurrentSession,
    JsonBody(body): JsonBody<EnrolBody>,
) -> Result<Response, ApiError> {
    require_admin_change(&current)?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(invalid());
    }
    let kind = match body.kind {
        KindBody::Personal => DeviceKind::Personal,
        KindBody::Shared => DeviceKind::Shared,
    };
    let (token, device) = state
        .store()
        .devices()
        .enrol(
            NewDevice {
                id: new_id("dev_")?,
                name: name.to_owned(),
                kind,
                member_id: body.member_id,
                enrolled_by: current.member.id.clone(),
            },
            state.now(),
        )
        .await
        .map_err(|e| match e {
            StoreError::Invalid(_) => invalid(),
            StoreError::NotFound => ApiError::NotFound,
            other => other.into(),
        })?;
    tracing::info!(device = %device.id, kind = kind_text(kind), "device enrolled");
    let cookie = cookies::set_device(
        token.as_str(),
        DEVICE_COOKIE_MAX_AGE,
        state.inner.secure_cookies,
    );
    Ok((
        StatusCode::CREATED,
        [(header::SET_COOKIE, cookie)],
        Json(device_json(&device, Some(&device.id))),
    )
        .into_response())
}

async fn revoke(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    if !state.store().devices().revoke(&id, state.now()).await? {
        return Err(ApiError::NotFound);
    }
    tracing::info!(device = %id, "device revoked");
    let device = state
        .store()
        .devices()
        .get(&id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(device_json(&device, None)))
}

/// May this member sign in with a PIN at all? A PIN is set, and the member is
/// a child or an adult an admin allowed.
async fn may_use_pin(state: &AppState, m: &Member) -> Result<bool, ApiError> {
    if m.pin_hash.is_none() {
        return Ok(false);
    }
    Ok(m.role == fa_core::Role::Child || state.store().pins().get(&m.id).await?.allowed)
}

/// Is the member's profile offered on this device?
async fn offered_here(state: &AppState, device: &Device, m: &Member) -> Result<bool, ApiError> {
    let theirs = match device.kind {
        DeviceKind::Shared => true,
        DeviceKind::Personal => device.member_id.as_ref() == Some(&m.id),
    };
    Ok(theirs && may_use_pin(state, m).await?)
}

async fn profiles(State(state): State<AppState>, parts: Parts) -> Result<Json<Value>, ApiError> {
    rate_limited_for(&state, &parts.headers, &parts.extensions)?;
    let device = device_from(&state, &parts.headers)
        .await?
        .ok_or(ApiError::NotFound)?;
    state
        .store()
        .devices()
        .touch(&device.id, state.now())
        .await?;
    let mut out = Vec::new();
    for m in state.store().members().list().await? {
        if offered_here(&state, &device, &m).await? {
            let locked = state.store().pins().get(&m.id).await?.locked;
            out.push(json!({ "id": m.id, "name": m.name, "locked": locked }));
        }
    }
    Ok(Json(json!({
        "device": { "name": device.name, "kind": kind_text(device.kind) },
        "profiles": out,
    })))
}

#[derive(Debug, Deserialize)]
struct LoginBody {
    member_id: MemberId,
    pin: String,
}

fn wrong_pin() -> ApiError {
    ApiError::Status(StatusCode::UNAUTHORIZED, "invalid_pin")
}

fn locked() -> ApiError {
    ApiError::Status(StatusCode::LOCKED, "locked")
}

async fn login(
    State(state): State<AppState>,
    parts: Parts,
    JsonBody(body): JsonBody<LoginBody>,
) -> Result<Response, ApiError> {
    rate_limited_for(&state, &parts.headers, &parts.extensions)?;
    let device = device_from(&state, &parts.headers)
        .await?
        .ok_or(ApiError::NotFound)?;
    let store = state.store();
    let now = state.now();
    store.devices().touch(&device.id, now).await?;

    // One attempt at a time: check, verify and count happen together, so a
    // burst of parallel guesses cannot all pass the lock check.
    let _one_at_a_time = state.inner.pin_attempts.lock().await;

    let member = store.members().get(&body.member_id).await?;
    let member = match member {
        Some(m) if offered_here(&state, &device, &m).await? => m,
        _ => {
            // Unknown, no PIN, not allowed, or not offered here: refuse in
            // the same time and the same words as a wrong PIN.
            pin::verify(body.pin, None).await;
            return Err(wrong_pin());
        }
    };
    if store.pins().get(&member.id).await?.locked {
        return Err(locked());
    }
    if !pin::verify(body.pin, member.pin_hash.clone()).await {
        let after = store
            .pins()
            .record_failure(&member.id, MAX_PIN_ATTEMPTS)
            .await?;
        tracing::warn!(member = %member.id, device = %device.id, "wrong PIN");
        if after.locked {
            tracing::warn!(member = %member.id, "PIN profile locked after too many wrong attempts");
            return Err(locked());
        }
        return Err(wrong_pin());
    }
    store.pins().record_success(&member.id).await?;

    let secure = state.inner.secure_cookies;
    // A new token on every sign-in; any session this browser held ends.
    if let Some(old) = token_from(&parts.headers, secure) {
        store.sessions().revoke(&old).await?;
    }
    let (token, _) = store
        .sessions()
        .create_for_device(
            NewSession {
                member_id: member.id.clone(),
                expires_at: now + state.config().pin_session_ttl,
                // A PIN is not a Google sign-in: sensitive actions still ask for one.
                google_auth_at: None,
            },
            &device.id,
            now,
        )
        .await?;
    tracing::info!(member = %member.id, device = %device.id, "signed in with a PIN");
    let session = cookies::set_session(token.as_str(), DEVICE_COOKIE_MAX_AGE, secure);
    Ok((
        StatusCode::NO_CONTENT,
        AppendHeaders([(header::SET_COOKIE, session)]),
    )
        .into_response())
}
