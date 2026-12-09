//! Hub displays and the hub page (WP-6.2; DESIGN_SPEC sections 2 and 8).
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | `GET /api/hub/displays` | admin | Every hub display, with its household and state |
//! | `POST /api/hub/displays` | admin (Google sign-in) | Makes a display for a household; answers a one-time enrol code, valid ten minutes |
//! | `POST /api/hub/displays/{id}/revoke` | admin (Google sign-in) | Ends a display |
//! | `POST /api/hub/enrol` | anyone with a code | Trades the code for the display cookie (rate limited like PIN login) |
//! | `GET /api/hub` | display cookie | The household's date and time, today's tasks and summary cards |
//!
//! A display holds one cookie, `fa_hub`, which only `GET /api/hub` reads. It
//! is not a session: every other route looks for the session cookie, so a
//! display is `401` everywhere else. The page is read-only and summary level:
//! tasks carry the generic title for sensitive data, and a plugin appears
//! only as the summary card, never as a screen (`consent::hub_level`).

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use fa_bus::{Bucket, Scope, title_for};
use fa_core::{ConsentLevel, HouseholdId, MemberId, Mode, Role, Subject};
use fa_host::{CallContext, Viewer};
use fa_store::{HubDisplay, HubToken, NewHubDisplay, StoreError, Visibility};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::rate_limited_for;
use crate::consent;
use crate::people::{JsonBody, invalid, new_id, require_admin, require_admin_change};
use crate::plugin_api::{call_error, plugins};
use crate::{ApiError, AppState, CurrentSession, cookies};

/// An enrol code works for this long.
const CODE_TTL_MINUTES: i64 = 10;
/// Browsers cap cookie lifetimes at 400 days.
const HUB_COOKIE_MAX_AGE: i64 = 400 * 24 * 3600;
/// The page lists at most this many tasks and cards.
const MAX_TASKS: usize = 24;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/hub", get(page))
        .route("/hub/enrol", post(enrol))
        .route("/hub/displays", get(list).post(create))
        .route("/hub/displays/{id}/revoke", post(revoke))
}

/// The hub display behind the request's `fa_hub` cookie. Not a member.
struct HubViewer(HubDisplay);

impl axum::extract::FromRequestParts<AppState> for HubViewer {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let value = cookies::get(
            &parts.headers,
            cookies::hub_name(state.inner.secure_cookies),
        )
        .ok_or(ApiError::Unauthorized)?;
        let display = state
            .store()
            .hubs()
            .by_token(&HubToken::from_text(&value))
            .await?
            .ok_or(ApiError::Unauthorized)?;
        Ok(Self(display))
    }
}

fn state_text(d: &HubDisplay, now: fa_core::Timestamp) -> &'static str {
    if d.revoked_at.is_some() {
        "revoked"
    } else if d.enrolled {
        "enrolled"
    } else if d.code_expires_at.is_some_and(|e| e > now) {
        "waiting"
    } else {
        "expired"
    }
}

async fn display_json(
    state: &AppState,
    d: &HubDisplay,
    now: fa_core::Timestamp,
) -> Result<Value, ApiError> {
    let household = state.store().households().get(&d.household_id).await?;
    Ok(json!({
        "id": d.id,
        "name": d.name,
        "household": { "id": d.household_id, "name": household.map(|h| h.name) },
        "state": state_text(d, now),
        "created_at": d.created_at.to_rfc3339(),
        "last_seen_at": d.last_seen_at.as_ref().map(fa_core::Timestamp::to_rfc3339),
        "revoked_at": d.revoked_at.as_ref().map(fa_core::Timestamp::to_rfc3339),
    }))
}

async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    require_admin(&current)?;
    let now = state.now();
    let mut out = Vec::new();
    for d in state.store().hubs().list().await? {
        out.push(display_json(&state, &d, now).await?);
    }
    Ok(Json(json!({ "displays": out })))
}

#[derive(Debug, Deserialize)]
struct CreateBody {
    name: String,
    household_id: HouseholdId,
}

async fn create(
    State(state): State<AppState>,
    current: CurrentSession,
    JsonBody(body): JsonBody<CreateBody>,
) -> Result<Response, ApiError> {
    require_admin_change(&current)?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(invalid());
    }
    let now = state.now();
    let expires = now + chrono::Duration::minutes(CODE_TTL_MINUTES);
    let (code, display) = state
        .store()
        .hubs()
        .create(
            NewHubDisplay {
                id: new_id("hub_")?,
                name: name.to_owned(),
                household_id: body.household_id,
                enrolled_by: current.member.id.clone(),
            },
            expires,
            now,
        )
        .await
        .map_err(|e| match e {
            StoreError::NotFound => ApiError::NotFound,
            other => other.into(),
        })?;
    let display_id = &display.id;
    tracing::info!(display = %display_id, "hub display created");
    // The code is shown once, to the admin; it is in no log line.
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "display": display_json(&state, &display, now).await?,
            "enrol_code": code.as_str(),
            "enrol_path": format!("/hub/enrol#{}", code.as_str()),
            "expires_at": expires.to_rfc3339(),
        })),
    )
        .into_response())
}

async fn revoke(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    if !state.store().hubs().revoke(&id, state.now()).await? {
        return Err(ApiError::NotFound);
    }
    tracing::info!(display = %id, "hub display revoked");
    let display = state
        .store()
        .hubs()
        .get(&id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(display_json(&state, &display, state.now()).await?))
}

#[derive(Debug, Deserialize)]
struct EnrolBody {
    code: String,
}

async fn enrol(
    State(state): State<AppState>,
    parts: Parts,
    JsonBody(body): JsonBody<EnrolBody>,
) -> Result<Response, ApiError> {
    rate_limited_for(&state, &parts.headers, &parts.extensions)?;
    // Unknown, used, expired and revoked codes are all the same answer.
    let (token, display) = state
        .store()
        .hubs()
        .redeem(&HubToken::from_text(body.code.trim()), state.now())
        .await?
        .ok_or(ApiError::NotFound)?;
    let display_id = &display.id;
    tracing::info!(display = %display_id, "hub display enrolled");
    let cookie = cookies::set_hub(
        token.as_str(),
        HUB_COOKIE_MAX_AGE,
        state.inner.secure_cookies,
    );
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

/// The stand-in viewer plugins see for a display: no member exists, so the
/// id is fixed and the role is the strictest one. The mode is `hub`.
fn hub_viewer() -> Result<Viewer, ApiError> {
    Ok(Viewer::Member {
        id: MemberId::parse("m_hub-display").map_err(|_| ApiError::Internal)?,
        role: Role::Child,
        mode: Mode::Hub,
    })
}

async fn page(
    State(state): State<AppState>,
    HubViewer(display): HubViewer,
) -> Result<Response, ApiError> {
    let store = state.store();
    let now = state.now();
    store.hubs().touch(&display.id, now).await?;
    let tz = state.config().timezone;
    let local = now.with_timezone(&tz).fixed_offset();
    let household = store
        .households()
        .get(&display.household_id)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    let names: HashMap<MemberId, String> = store
        .members()
        .list()
        .await?
        .into_iter()
        .map(|m| (m.id, m.name))
        .collect();

    // Today's tasks of the household's members. A sensitive task shows the
    // generic title only, as for anyone who is not its owner.
    let tasks_service = state.tasks();
    let mut tasks = Vec::new();
    for member in store.households().members(&display.household_id).await? {
        let list = tasks_service
            .list(&member, Scope::Mine, Bucket::Today, now)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "hub tasks");
                ApiError::Internal
            })?;
        for t in list {
            tasks.push(json!({
                "title": title_for(&t, false),
                "due": t.due,
                "severity": t.severity,
                "assignee": names.get(&member).cloned().unwrap_or_default(),
            }));
        }
    }
    tasks.sort_by_key(|t| {
        t["due"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| "~".into())
    });
    tasks.truncate(MAX_TASKS);

    let cards = cards(&state, &display, &names, local).await?;
    let mut response = Json(json!({
        "display": { "id": display.id, "name": display.name },
        "household": { "id": household.id, "name": household.name },
        "now": local.to_rfc3339(),
        "timezone": tz.name(),
        "tasks": tasks,
        "cards": cards,
    }))
    .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    Ok(response)
}

/// The summary cards the display may show: for every live plugin and every
/// subject, what `consent::hub_level` allows, called as `summary` in hub mode.
async fn cards(
    state: &AppState,
    display: &HubDisplay,
    names: &HashMap<MemberId, String>,
    local: fa_core::Timestamp,
) -> Result<Vec<Value>, ApiError> {
    let store = state.store();
    let plugins = plugins(state)?;
    let mut subjects: Vec<(Subject, String)> = Vec::new();
    for h in store.households().list().await? {
        subjects.push((Subject::Household(h.id), h.name));
    }
    for (id, name) in names {
        subjects.push((Subject::Member(id.clone()), name.clone()));
    }
    subjects.sort_by(|a, b| a.0.to_string().cmp(&b.0.to_string()));
    let mut ids = plugins.registry().live_ids();
    ids.sort();
    let mut out = Vec::new();
    for id in ids {
        let Some(active) = plugins.registry().active(&id).await else {
            continue;
        };
        for (subject, subject_name) in &subjects {
            let access =
                consent::hub_level(store, &display.household_id, subject, active.manifest())
                    .await?;
            if access.level == ConsentLevel::Private {
                continue;
            }
            let ctx = CallContext {
                viewer: hub_viewer()?,
                subject: subject.clone(),
                // Never the owner's private records.
                visibility: Visibility::OthersView,
                now: local,
                timezone: state.config().timezone.name().to_owned(),
            };
            let card = match plugins.registry().runtime().summary(&active, &ctx).await {
                Ok(card) => consent::shape_summary(&access, card),
                Err(e) => {
                    // One broken plugin must not blank the wall.
                    let _ = call_error(e);
                    continue;
                }
            };
            out.push(json!({
                "plugin": active.manifest().id,
                "name": active.manifest().name,
                "subject": subject,
                "subject_name": subject_name,
                "card": card,
            }));
        }
    }
    Ok(out)
}
