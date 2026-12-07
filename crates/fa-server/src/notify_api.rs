//! `/api/notifications/*`: the inbox, preferences and web push registration.
//! Everything is about the signed-in member's own notifications; another
//! member's item answers `404`.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use fa_notify::{InboxPage, Notifier, NotifyError, Prefs, PushSubscription};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, AppState, CurrentSession};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/notifications", get(list))
        .route("/notifications/unread-count", get(unread_count))
        .route("/notifications/read-all", post(read_all))
        .route("/notifications/preferences", get(get_prefs).put(put_prefs))
        .route("/notifications/push", get(push_info))
        .route("/notifications/push/subscriptions", post(subscribe))
        .route("/notifications/push/unsubscribe", post(unsubscribe))
        .route("/notifications/{id}/read", post(set_read))
        .route("/notifications/{id}/archive", post(set_archived))
}

fn notifier(state: &AppState) -> Result<&Notifier, ApiError> {
    state
        .notifier()
        .ok_or(ApiError::Unavailable("notifications_unavailable"))
}

fn map(e: NotifyError) -> ApiError {
    match e {
        NotifyError::NotFound => ApiError::NotFound,
        NotifyError::Invalid(_) => ApiError::Status(StatusCode::BAD_REQUEST, "invalid"),
        NotifyError::Store(e) => {
            tracing::error!(error = %e, "notification store error");
            ApiError::Internal
        }
    }
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    before: Option<String>,
    limit: Option<u32>,
    #[serde(default)]
    archived: bool,
}

async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
    Query(q): Query<ListQuery>,
) -> Result<Json<InboxPage>, ApiError> {
    let page = notifier(&state)?
        .list(
            &current.member.id,
            q.archived,
            q.before.as_deref(),
            q.limit.unwrap_or(30),
        )
        .await
        .map_err(map)?;
    Ok(Json(page))
}

async fn unread_count(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let count = notifier(&state)?
        .unread_count(&current.member.id)
        .await
        .map_err(map)?;
    Ok(Json(json!({ "count": count })))
}

async fn read_all(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let n = notifier(&state)?
        .mark_all_read(&current.member.id)
        .await
        .map_err(map)?;
    Ok(Json(json!({ "marked": n })))
}

#[derive(Debug, Deserialize)]
struct ReadBody {
    #[serde(default = "yes")]
    read: bool,
}

#[derive(Debug, Deserialize)]
struct ArchiveBody {
    #[serde(default = "yes")]
    archived: bool,
}

fn yes() -> bool {
    true
}

async fn set_read(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    body: Option<Json<ReadBody>>,
) -> Result<StatusCode, ApiError> {
    let read = body.is_none_or(|Json(b)| b.read);
    notifier(&state)?
        .set_read(&current.member.id, &id, read)
        .await
        .map_err(map)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_archived(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    body: Option<Json<ArchiveBody>>,
) -> Result<StatusCode, ApiError> {
    let archived = body.is_none_or(|Json(b)| b.archived);
    notifier(&state)?
        .set_archived(&current.member.id, &id, archived)
        .await
        .map_err(map)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_prefs(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let n = notifier(&state)?;
    let prefs = n.prefs(&current.member.id).await.map_err(map)?;
    Ok(Json(json!({
        "preferences": prefs,
        "channels": n.channels(),
        "has_email_address": current.member.email.is_some(),
    })))
}

async fn put_prefs(
    State(state): State<AppState>,
    current: CurrentSession,
    Json(prefs): Json<Prefs>,
) -> Result<Json<Prefs>, ApiError> {
    let n = notifier(&state)?;
    n.set_prefs(&current.member.id, &prefs).await.map_err(map)?;
    Ok(Json(prefs))
}

async fn push_info(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let n = notifier(&state)?;
    let devices = n.devices(&current.member.id).await.map_err(map)?;
    Ok(Json(json!({
        "public_key": n.vapid_public_key(),
        "devices": devices
            .into_iter()
            .map(|(id, label, created_at)| json!({ "id": id, "label": label, "created_at": created_at }))
            .collect::<Vec<_>>(),
    })))
}

/// The shape `PushSubscription.toJSON()` gives, plus a device label.
#[derive(Debug, Deserialize)]
struct SubscribeBody {
    endpoint: String,
    keys: Keys,
    #[serde(default)]
    label: String,
}

#[derive(Debug, Deserialize)]
struct Keys {
    p256dh: String,
    auth: String,
}

async fn subscribe(
    State(state): State<AppState>,
    current: CurrentSession,
    headers: HeaderMap,
    Json(body): Json<SubscribeBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    // A shared tablet or a PIN session must not leave push registered for the
    // next person to pick the device up (DESIGN_SPEC section 3).
    let shared = crate::devices_api::device_from(&state, &headers)
        .await?
        .is_some_and(|d| d.kind == fa_store::DeviceKind::Shared);
    if shared || current.session.google_auth_at.is_none() {
        return Err(ApiError::Forbidden("shared_device"));
    }
    let sub = PushSubscription {
        endpoint: body.endpoint,
        p256dh: body.keys.p256dh,
        auth: body.keys.auth,
    };
    let label = if body.label.trim().is_empty() {
        "This device"
    } else {
        body.label.trim()
    };
    let id = notifier(&state)?
        .subscribe_push(&current.member.id, &sub, label)
        .await
        .map_err(map)?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Debug, Deserialize)]
struct UnsubscribeBody {
    endpoint: String,
}

async fn unsubscribe(
    State(state): State<AppState>,
    current: CurrentSession,
    Json(body): Json<UnsubscribeBody>,
) -> Result<StatusCode, ApiError> {
    notifier(&state)?
        .unsubscribe_push(&current.member.id, &body.endpoint)
        .await
        .map_err(map)?;
    Ok(StatusCode::NO_CONTENT)
}
