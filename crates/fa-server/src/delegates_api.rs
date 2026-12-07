//! Delegate grants (WP-2.1; DESIGN_SPEC section 2, "Acting for someone else").
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | `GET /api/delegates` | adult | Grants the viewer has given and received, and the other adults to choose from |
//! | `POST /api/delegates` | adult | Lets another adult act as the viewer for one plugin |
//! | `DELETE /api/delegates/{id}` | the owner | Withdraws a grant |
//!
//! Granting needs a recent Google sign-in (the grant lets someone else act as
//! you), so a PIN session cannot do it. Withdrawing does not: it only ever
//! takes access away.
//!
//! This package only records grants. What a delegate may then do, and the
//! audit entry for every such action, belong to WP-2.3: it asks
//! `fa_store::Relations::has_delegate_grant` and writes the log.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};
use fa_core::{MemberId, PluginId, Role};
use fa_store::{Delegation, NewDelegation, StoreError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::people::{JsonBody, conflict, invalid, new_id, require_recent_google};
use crate::{ApiError, AppState, CurrentSession};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/delegates", get(list).post(grant))
        .route("/delegates/{id}", delete(withdraw))
}

/// What happened to a grant.
#[derive(Debug, Clone, Copy)]
enum Change {
    Granted,
    Withdrawn,
}

/// Seam for WP-2.3's audit log. Delegate actions, and the grants and
/// withdrawals themselves, must be logged and shown to the owner; the log
/// does not exist yet, so this only writes a line without any plugin data.
// TODO(WP-2.3): write an audit entry (owner, delegate, plugin, change) here.
fn audit_delegation(grant: &Delegation, change: Change) {
    tracing::info!(
        delegation = %grant.id,
        owner = %grant.owner,
        delegate = %grant.delegate,
        plugin = %grant.plugin,
        change = ?change,
        "delegate grant changed"
    );
}

fn adults_only(current: &CurrentSession) -> Result<(), ApiError> {
    if current.member.role.is_adult() {
        Ok(())
    } else {
        Err(ApiError::Forbidden("adults_only"))
    }
}

async fn name_of(state: &AppState, id: &MemberId) -> Result<Value, ApiError> {
    let name = state
        .store()
        .members()
        .get(id)
        .await?
        .map(|m| m.name)
        .unwrap_or_default();
    Ok(json!({ "id": id, "name": name }))
}

async fn grant_json(
    state: &AppState,
    d: &Delegation,
    other: &MemberId,
    key: &str,
) -> Result<Value, ApiError> {
    Ok(json!({
        "id": d.id,
        "plugin": d.plugin,
        key: name_of(state, other).await?,
        "created_at": d.created_at.to_rfc3339(),
    }))
}

async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    adults_only(&current)?;
    let store = state.store();
    let me = &current.member.id;
    let mut given = Vec::new();
    for d in store.delegations().given_by(me).await? {
        given.push(grant_json(&state, &d, &d.delegate, "delegate").await?);
    }
    let mut received = Vec::new();
    for d in store.delegations().received_by(me).await? {
        received.push(grant_json(&state, &d, &d.owner, "owner").await?);
    }
    let adults: Vec<Value> = store
        .members()
        .list()
        .await?
        .into_iter()
        .filter(|m| m.role.is_adult() && m.id != *me)
        .map(|m| json!({ "id": m.id, "name": m.name }))
        .collect();
    Ok(Json(
        json!({ "given": given, "received": received, "adults": adults }),
    ))
}

#[derive(Debug, Deserialize)]
struct GrantBody {
    delegate_id: MemberId,
    plugin: PluginId,
}

async fn grant(
    State(state): State<AppState>,
    current: CurrentSession,
    JsonBody(body): JsonBody<GrantBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    adults_only(&current)?;
    require_recent_google(&state, &current)?;
    let delegate = state
        .store()
        .members()
        .get(&body.delegate_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    // Only an adult can act for an adult; a child's guardians already can.
    if delegate.role == Role::Child {
        return Err(invalid());
    }
    let d = state
        .store()
        .delegations()
        .grant(
            NewDelegation {
                id: new_id("dlg_")?,
                owner: current.member.id.clone(),
                delegate: delegate.id.clone(),
                plugin: body.plugin,
            },
            state.now(),
        )
        .await
        .map_err(|e| match e {
            StoreError::Conflict(_) => conflict("conflict"),
            StoreError::Invalid(_) => invalid(),
            StoreError::NotFound => ApiError::NotFound,
            other => other.into(),
        })?;
    audit_delegation(&d, Change::Granted);
    let json = grant_json(&state, &d, &d.delegate, "delegate").await?;
    Ok((StatusCode::CREATED, Json(json)))
}

async fn withdraw(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    adults_only(&current)?;
    let store = state.store();
    // Someone else's grant is answered as if it did not exist.
    let d = store
        .delegations()
        .get(&id)
        .await?
        .filter(|d| d.owner == current.member.id && d.revoked_at.is_none())
        .ok_or(ApiError::NotFound)?;
    if !store.delegations().revoke(&d.id, state.now()).await? {
        return Err(ApiError::NotFound);
    }
    audit_delegation(&d, Change::Withdrawn);
    Ok(StatusCode::NO_CONTENT)
}
