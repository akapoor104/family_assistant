//! The System screen's routes (WP-2.8). Admins only; anyone else gets `404`
//! as if the routes did not exist (DECISIONS 75, 190).
//!
//! | Route | Answer |
//! |---|---|
//! | `GET /api/admin/system` | Health summary: plugins, bus, backup, disk, database |
//! | `GET /api/admin/dead-letters` | Events that could not be delivered, without payloads |
//! | `POST /api/admin/dead-letters/{event}/{plugin}/retry` | Queue one again |
//! | `POST /api/admin/dead-letters/{event}/{plugin}/discard` | Give up on one |
//! | `POST /api/admin/plugins/{plugin}/resume` | Lift a suspension |

use std::path::Path;

use axum::extract::{Path as UrlPath, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use fa_core::{PluginId, Role};
use fa_store::DeliveryState;
use serde_json::{Value, json};

use crate::health::{THRESHOLD, WINDOW};
use crate::plugin_api::plugins;
use crate::{ApiError, AppState, CurrentSession};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/system", get(system))
        .route("/admin/dead-letters", get(dead_letters))
        .route(
            "/admin/dead-letters/{event}/{plugin}/retry",
            post(dead_retry),
        )
        .route(
            "/admin/dead-letters/{event}/{plugin}/discard",
            post(dead_discard),
        )
        .route("/admin/plugins/{plugin}/resume", post(resume))
}

/// Changes also need a session that began with Google sign-in (DECISIONS 116):
/// an admin's PIN session may look but not change. Non-admins still get `404`.
fn admin_change(current: &CurrentSession) -> Result<(), ApiError> {
    admin_only(current)?;
    crate::people::require_admin_change(current)
}

/// Non-admins see nothing here, not even that the route exists.
fn admin_only(current: &CurrentSession) -> Result<(), ApiError> {
    if current.member.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::NotFound)
    }
}

async fn system(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    admin_only(&current)?;
    let host = plugins(&state)?;
    let health = host.health();
    let store = state.store();

    // Plugins.
    let since =
        state.now() - chrono::Duration::from_std(WINDOW).unwrap_or(chrono::Duration::minutes(10));
    let failures = store.health().failure_counts(since).await?;
    let suspensions = store.health().suspended().await?;
    let status = host.registry().status().await.map_err(|e| {
        tracing::error!(error = %e, "plugin status");
        ApiError::Internal
    })?;
    let mut plugin_rows = Vec::new();
    for p in &status {
        let suspension = suspensions.iter().find(|s| s.plugin == p.id);
        let suspended = PluginId::parse(&p.id).is_ok_and(|id| health.is_suspended(&id));
        let pending = p.versions.iter().any(|v| v.state == "pending");
        let state_name = if suspended {
            "suspended"
        } else if p.active.is_some() {
            "active"
        } else if pending {
            "pending_approval"
        } else {
            "none"
        };
        let mut row = json!({
            "id": p.id,
            "name": p.name,
            "state": state_name,
            "live_version": p.active,
            "failures_recent": failures
                .iter()
                .find(|(id, _)| *id == p.id)
                .map_or(0, |(_, n)| *n),
            "can_roll_back": p.previous.is_some(),
        });
        if let (true, Some(s)) = (suspended, suspension) {
            row["suspended_at"] = json!(s.suspended_at.to_rfc3339());
            row["last_error"] = json!(s.last_error);
        }
        plugin_rows.push(row);
    }

    // Bus.
    let counts = store.bus().counts().await?;
    let count = |s: DeliveryState| counts.iter().find(|(k, _)| *k == s).map_or(0, |(_, n)| *n);

    // The decision ladder's steps.
    let gateway = host.gateway().map(fa_gateway::Gateway::status);

    // Disk and database.
    let data_dir = state.config().data_dir.clone();
    let (disk, database) =
        tokio::task::spawn_blocking(move || (disk_space(&data_dir), database_size(&data_dir)))
            .await
            .map_err(|_| ApiError::Internal)?;
    let backup_dir = state.config().backup_dir.clone();
    let backup = tokio::task::spawn_blocking(move || last_backup(backup_dir.as_deref()))
        .await
        .map_err(|_| ApiError::Internal)?;

    Ok(Json(json!({
        "now": state.now().to_rfc3339(),
        "suspension_rule": {
            "failures": THRESHOLD,
            "window_minutes": WINDOW.as_secs() / 60,
        },
        "plugins": plugin_rows,
        "bus": {
            "queued": count(DeliveryState::Pending),
            "dead_letters": count(DeliveryState::Dead),
        },
        "backup": backup,
        "drive_backup": drive_backup(store).await?,
        "disk": disk,
        "database": database,
        // `speech` is the speech server (WP-4.6). The local model is the gateway's
        // step 2 (WP-4.1); Jev and the cloud model are its steps 3 and 4 (an
        // addition, see DECISIONS). `ai_spend` is the budget (WP-4.3).
        "ai_spend": crate::budget_api::ai_spend(host.gateway()).await?,
        "local_model": gateway.as_ref().map_or(json!({ "state": "not_configured" }), |s| crate::decide::step_json(&s.local)),
        "jev": gateway.as_ref().map_or(json!({ "state": "not_configured" }), |s| crate::decide::step_json(&s.jev)),
        "cloud_model": gateway.as_ref().map_or(json!({ "state": "not_configured" }), |s| crate::decide::step_json(&s.cloud)),
        "speech": crate::speech::status_json(&state).await,
    })))
}

/// Drive backup (WP-3.4): `not_connected` until an admin connects Drive,
/// `waiting` until the first copy, then `ok` or `failed` (a code, never
/// Google's message).
async fn drive_backup(store: &fa_store::Store) -> Result<Value, ApiError> {
    let connected = !store
        .google()
        .with_scope(fa_store::GoogleScope::Drive)
        .await?
        .is_empty();
    let copy = store.drive_backup().state().await?;
    let state = if !connected {
        "not_connected"
    } else if copy.failing() {
        "failed"
    } else if copy.last_ok_at.is_some() {
        "ok"
    } else {
        "waiting"
    };
    Ok(json!({
        "state": state,
        "last_ok_at": copy.last_ok_at.map(|t| t.to_rfc3339()),
        "last_failure_at": copy.last_failure_at.map(|t| t.to_rfc3339()),
        "failure": copy.failure.filter(|_| copy.failing()).map(fa_store::DriveFailure::name),
    }))
}

/// The newest backup in `dir` by modification time, and its size. Names
/// follow `fa-cli backup` (`fa-backup-<time>.tar.gz.age`). Nothing is written.
pub(crate) fn newest_backup(dir: &Path) -> std::io::Result<Option<(std::time::SystemTime, u64)>> {
    Ok(std::fs::read_dir(dir)?
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("fa-backup-") && name.ends_with(".tar.gz.age")
        })
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len()))
        })
        .max_by_key(|(t, _)| *t))
}

/// `{"state":"unknown"}` unless a backup folder is known and holds a backup.
fn last_backup(dir: Option<&Path>) -> Value {
    let Some(Ok(newest)) = dir.map(newest_backup) else {
        return json!({ "state": "unknown" });
    };
    match newest {
        Some((time, size)) => json!({
            "state": "ok",
            "last_at": chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339(),
            "size_bytes": size,
        }),
        None => json!({ "state": "none_found" }),
    }
}

/// The database file and its write-ahead log.
fn database_size(data_dir: &Path) -> Value {
    let size = |name: &str| std::fs::metadata(data_dir.join(name)).map(|m| m.len()).ok();
    match size("fa.db") {
        Some(db) => json!({ "size_bytes": db + size("fa.db-wal").unwrap_or(0) }),
        None => json!({ "size_bytes": null }),
    }
}

#[cfg(unix)]
fn disk_space(dir: &Path) -> Value {
    match rustix::fs::statvfs(dir) {
        Ok(s) => json!({
            "free_bytes": s.f_bavail.saturating_mul(s.f_frsize),
            "total_bytes": s.f_blocks.saturating_mul(s.f_frsize),
        }),
        Err(_) => json!({ "free_bytes": null, "total_bytes": null }),
    }
}

#[cfg(not(unix))]
fn disk_space(_dir: &Path) -> Value {
    json!({ "free_bytes": null, "total_bytes": null })
}

async fn dead_letters(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    admin_only(&current)?;
    let store = state.store();
    let mut out = Vec::new();
    for d in store.bus().dead_letters().await? {
        // The owner kind only; never the payload (rule 6).
        let owner_kind = match store.bus().event(&d.event_id).await? {
            Some(e) => match e.owner() {
                fa_core::Subject::Member(_) => "member",
                fa_core::Subject::Household(_) => "household",
            },
            None => "unknown",
        };
        out.push(json!({
            "event": d.event_id,
            "topic": d.topic,
            "plugin": d.subscriber,
            "owner_kind": owner_kind,
            "died_at": d.died_at.to_rfc3339(),
            "attempts": d.attempts,
            "error": d.error,
        }));
    }
    Ok(Json(json!({ "dead_letters": out })))
}

async fn dead_retry(
    State(state): State<AppState>,
    current: CurrentSession,
    UrlPath((event, plugin)): UrlPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    admin_change(&current)?;
    let id = PluginId::parse(&plugin).map_err(|_| ApiError::NotFound)?;
    let bus = plugins(&state)?
        .bus()
        .ok_or(ApiError::Unavailable("bus_unavailable"))?;
    match bus.retry_dead(&event, &id).await {
        Ok(true) => {
            tracing::info!(event, plugin, admin = %current.member.id, "dead letter retried");
            Ok(Json(json!({ "ok": true })))
        }
        Ok(false) => Err(ApiError::NotFound),
        Err(e) => {
            tracing::error!(error = %e, "retrying a dead letter");
            Err(ApiError::Internal)
        }
    }
}

async fn dead_discard(
    State(state): State<AppState>,
    current: CurrentSession,
    UrlPath((event, plugin)): UrlPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    admin_change(&current)?;
    let id = PluginId::parse(&plugin).map_err(|_| ApiError::NotFound)?;
    let bus = plugins(&state)?
        .bus()
        .ok_or(ApiError::Unavailable("bus_unavailable"))?;
    match bus.discard_dead(&event, &id).await {
        Ok(true) => {
            tracing::info!(event, plugin, admin = %current.member.id, "dead letter discarded");
            Ok(Json(json!({ "ok": true })))
        }
        Ok(false) => Err(ApiError::NotFound),
        Err(e) => {
            tracing::error!(error = %e, "discarding a dead letter");
            Err(ApiError::Internal)
        }
    }
}

async fn resume(
    State(state): State<AppState>,
    current: CurrentSession,
    UrlPath(plugin): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    admin_change(&current)?;
    let id = PluginId::parse(&plugin).map_err(|_| ApiError::NotFound)?;
    let was = plugins(&state)?.health().resume(&id).await?;
    if !was {
        return Err(ApiError::NotFound);
    }
    tracing::info!(plugin, admin = %current.member.id, "plugin resumed by an admin");
    Ok(Json(json!({ "plugin": id, "state": "active" })))
}
