//! `/api/*` routes. The full web-to-server API is specified in
//! `schemas/api.openapi.yaml`; plugin routes are in `plugin_api`.
//!
//! | Route | Answer |
//! |---|---|
//! | `GET /api/health` | `200 {"status":"ok"}` when the database answers, else `503` |
//! | `GET /api/me` | The signed-in member and the session's cross-site request token, or `401` |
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
struct Me {
    member: MeMember,
    /// Send back in `X-CSRF-Token` on every state-changing request.
    csrf_token: String,
}

async fn me(
    State(state): State<AppState>,
    current: CurrentSession,
    headers: axum::http::HeaderMap,
) -> Result<Json<Me>, ApiError> {
    let token = token_from(&headers, state.inner.secure_cookies).ok_or(ApiError::Unauthorized)?;
    let m = current.member;
    Ok(Json(Me {
        member: MeMember {
            id: m.id,
            name: m.name,
            role: m.role,
            mode: m.mode,
        },
        csrf_token: csrf_token(&token),
    }))
}
