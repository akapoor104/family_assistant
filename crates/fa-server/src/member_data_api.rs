//! Export and deletion of one member's data (WP-6.4, DESIGN_SPEC section 10).
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | `POST /api/members/{id}/export` | admin, Google sign-in within 15 minutes | Answers a tar archive of everything that belongs to the member (not encrypted) |
//! | `POST /api/members/{id}/delete` | admin, Google sign-in within 15 minutes | Deletes the member and their data; the body must carry their display name |
//!
//! Both are audit-logged by the store. Consent is not involved: an admin
//! asking for the whole export is the member's data going to the person who
//! runs the family's server, never into a plugin (DECISIONS 821).

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::post;
use fa_core::MemberId;
use fa_store::{LAST_ADMIN, StoreError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::people::{JsonBody, conflict, require_admin_change, require_recent_google};
use crate::{ApiError, AppState, CurrentSession};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/members/{id}/export", post(export))
        .route("/members/{id}/delete", post(delete))
}

async fn load(state: &AppState, id: &str) -> Result<fa_store::Member, ApiError> {
    let id = MemberId::parse(id).map_err(|_| ApiError::NotFound)?;
    state
        .store()
        .members()
        .get(&id)
        .await?
        .ok_or(ApiError::NotFound)
}

fn file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let stem = stem.trim_matches('-');
    if stem.is_empty() {
        "member".to_owned()
    } else {
        stem.to_owned()
    }
}

async fn export(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_admin_change(&current)?;
    require_recent_google(&state, &current)?;
    let target = load(&state, &id).await?;
    let now = state.now();
    let mut bytes = Vec::new();
    let summary = state
        .store()
        .export_member(&target.id, Some(&current.member.id), now, &mut bytes)
        .await?;
    tracing::info!(member = %target.id, by = %current.member.id, attachments = summary.attachments, "member data exported");
    let name = format!(
        "family-assistant-{}-{}.tar",
        file_stem(&target.name),
        now.format("%Y-%m-%d")
    );
    let mut resp = Response::new(Body::from(bytes));
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-tar"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

#[derive(Debug, Deserialize)]
struct DeleteBody {
    /// The member's display name, typed by the admin.
    name: String,
}

async fn delete(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<DeleteBody>,
) -> Result<axum::Json<Value>, ApiError> {
    require_admin_change(&current)?;
    require_recent_google(&state, &current)?;
    let target = load(&state, &id).await?;
    if body.name.trim() != target.name {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST, "name_mismatch"));
    }
    let summary = state
        .store()
        .delete_member(&target.id, Some(&current.member.id), state.now())
        .await
        .map_err(|e| match e {
            StoreError::Invalid(LAST_ADMIN) => conflict("last_admin"),
            StoreError::NotFound => ApiError::NotFound,
            other => other.into(),
        })?;
    tracing::info!(member = %target.id, by = %current.member.id, "member deleted");
    let rows: u64 = summary.counts.iter().map(|(_, n)| n).sum();
    Ok(axum::Json(json!({
        "deleted": target.id,
        "rows": rows,
        "backups": "backups made before now keep this data until they expire",
    })))
}
