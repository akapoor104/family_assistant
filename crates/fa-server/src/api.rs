//! `/api/*` routes. The full web-to-server API is specified in
//! `schemas/api.openapi.yaml`; plugin routes are in `plugin_api`.
//!
//! | Route | Answer |
//! |---|---|
//! | `GET /api/health` | `200 {"status":"ok"}` when the database answers, else `503` |
//! | `GET /api/me` | The signed-in member, their households and children, whether this is a PIN session on a shared device, and the session's cross-site request token, or `401` |
//!
//! Members, households, devices, PIN login and delegates are in `people`,
//! `devices_api` and `delegates_api`.
//!
//! Any other `/api/*` path is `404 {"error":"not_found"}`, never the web app.

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use fa_core::{MemberId, Mode, Role};
use serde::Serialize;

use crate::session::{csrf_token, token_from};
use crate::{ApiError, AppState, CurrentSession};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/me", get(me))
        .merge(crate::plugin_api::routes())
        .merge(crate::files_api::routes())
        .merge(crate::google::routes())
        .merge(crate::system_api::routes())
        .merge(crate::budget_api::routes())
        .merge(crate::notify_api::routes())
        .merge(crate::people::routes())
        .merge(crate::member_data_api::routes())
        .merge(crate::devices_api::routes())
        .merge(crate::hub_api::routes())
        .merge(crate::delegates_api::routes())
        .merge(crate::enablement::routes())
        .merge(crate::tasks_api::routes())
        .merge(crate::intake_api::routes())
        .merge(crate::speech::routes())
        .merge(crate::sharing_api::routes())
        .merge(crate::reviews_api::routes())
        .merge(crate::feed::routes())
        .merge(crate::feedback::routes())
        .fallback(|| async { ApiError::NotFound })
}

async fn health(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    match db_ping(&state).await {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "status": "ok" }))),
        Err(e) => {
            tracing::error!(error = %e, "health check: database unavailable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({ "status": "unavailable" })),
            )
        }
    }
}

/// A primary-key lookup: the cheapest query through the store's API.
async fn db_ping(state: &AppState) -> Result<(), fa_store::StoreError> {
    let id = MemberId::parse("m_health-check").map_err(|_| fa_store::StoreError::Corrupt("id"))?;
    state.store().members().get(&id).await.map(|_| ())
}

#[derive(Debug, Serialize)]
struct MeMember {
    id: MemberId,
    name: String,
    role: Role,
    mode: Mode,
}

#[derive(Debug, Serialize)]
struct NameRef {
    id: String,
    name: String,
}

#[derive(Debug, Serialize)]
struct Me {
    member: MeMember,
    /// The households the member belongs to.
    households: Vec<NameRef>,
    /// The children the member is a guardian of.
    children: Vec<NameRef>,
    /// The session came from a PIN on an enrolled device.
    pin_session: bool,
    /// ...and that device is shared: keep no offline copy, clear caches on sign-out.
    shared_device: bool,
    /// Send back in `X-CSRF-Token` on every state-changing request.
    csrf_token: String,
}

async fn me(
    State(state): State<AppState>,
    current: CurrentSession,
    headers: axum::http::HeaderMap,
) -> Result<Json<Me>, ApiError> {
    let token = token_from(&headers, state.inner.secure_cookies).ok_or(ApiError::Unauthorized)?;
    let store = state.store();
    let m = current.member;
    let mut households = Vec::new();
    for id in store.relations().households_of(&m.id).await? {
        if let Some(h) = store.households().get(&id).await? {
            households.push(NameRef {
                id: h.id.to_string(),
                name: h.name,
            });
        }
    }
    let mut children = Vec::new();
    for id in store.relations().children_of(&m.id).await? {
        if let Some(c) = store.members().get(&id).await? {
            children.push(NameRef {
                id: c.id.to_string(),
                name: c.name,
            });
        }
    }
    let device = match store.sessions().device_of(&token).await? {
        Some(id) => store.devices().get(&id).await?,
        None => None,
    };
    Ok(Json(Me {
        households,
        children,
        pin_session: device.is_some(),
        shared_device: device
            .as_ref()
            .is_some_and(|d| d.kind == fa_store::DeviceKind::Shared),
        member: MeMember {
            id: m.id,
            name: m.name,
            role: m.role,
            mode: m.mode,
        },
        csrf_token: csrf_token(&token),
    }))
}
