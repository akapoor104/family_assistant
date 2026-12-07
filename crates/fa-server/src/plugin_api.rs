//! Plugin routes (`schemas/api.openapi.yaml`, WP-1.7).
//!
//! | Route | Answer |
//! |---|---|
//! | `GET /api/plugins` | Live plugins the viewer may use |
//! | `GET /api/plugins/{plugin}/view/{view}?subject&params` | The rendered screen |
//! | `POST /api/plugins/{plugin}/action/{action}?subject` | The action's result |
//! | `GET /api/plugins/{plugin}/summary?subject` | The summary card |
//! | `GET /api/stream` | Server-sent `record` and `plugin` messages |
//! | `GET /api/admin/plugins` | Every installed plugin and its versions (admins) |
//! | `POST /api/admin/plugins/{plugin}/versions/{version}/approve` | Approve and switch (admins) |
//! | `GET`, `POST /api/admin/plugins/{plugin}/rollback` | Preview, then roll back (admins) |
//!
//! Who may see what is decided here and nowhere else (CLAUDE.md rule 4).
//! Until enablement (WP-2.2) and consent (WP-2.3) land, the rule is the
//! strictest one: a live plugin is available to the members its manifest's
//! `audience` allows, for their own data only. Anything else answers `404`.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use fa_contract::{Audience, Manifest, Scope};
use fa_core::{MemberId, PluginId, Subject};
use fa_host::{CallContext, CallError, PluginErrorKind, PluginStatus, RegistryError, Viewer};
use fa_store::{Member, Visibility};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use crate::plugins::{LiveEvent, Plugins};
use crate::{ApiError, AppState, CurrentSession};

/// Longest `params` query value accepted.
const MAX_PARAMS: usize = 4096;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/plugins", get(list))
        .route("/plugins/{plugin}/view/{view}", get(view))
        .route("/plugins/{plugin}/action/{action}", post(action))
        .route("/plugins/{plugin}/summary", get(summary))
        .route("/stream", get(stream))
        .route("/admin/plugins", get(admin_list))
        .route(
            "/admin/plugins/{plugin}/versions/{version}/approve",
            post(admin_approve),
        )
        .route(
            "/admin/plugins/{plugin}/rollback",
            get(admin_rollback_preview).post(admin_rollback),
        )
}

pub(crate) fn plugins(state: &AppState) -> Result<&Plugins, ApiError> {
    state
        .plugins()
        .ok_or(ApiError::Unavailable("plugins_unavailable"))
}

/// Whether the manifest's audience includes this member.
pub(crate) fn audience_allows(manifest: &Manifest, member: &Member) -> bool {
    match manifest.audience {
        Audience::Adults => member.role.is_adult(),
        Audience::Everyone | Audience::GuardianManaged => true,
    }
}

/// The subject of a call: the viewer, the only subject visible until
/// consent lands. Household-scoped plugins wait for households.
pub(crate) fn subject_for(
    requested: Option<&str>,
    member: &Member,
    manifest: &Manifest,
) -> Result<Subject, ApiError> {
    let own = member.id.as_str();
    match requested {
        Some(s) if s != own => return Err(ApiError::NotFound),
        _ => {}
    }
    if manifest.scope == Scope::Household {
        return Err(ApiError::NotFound);
    }
    Subject::parse(own).map_err(|_| ApiError::NotFound)
}

fn call_context(state: &AppState, member: &Member, subject: Subject) -> CallContext {
    let tz = state.config().timezone;
    CallContext {
        viewer: Viewer::Member {
            id: member.id.clone(),
            role: member.role,
            mode: member.mode,
        },
        subject,
        visibility: Visibility::Owner,
        now: state.now().with_timezone(&tz).fixed_offset(),
        timezone: tz.name().to_owned(),
    }
}

fn call_error(e: CallError) -> ApiError {
    match e {
        CallError::Plugin { kind, message } => {
            tracing::info!(kind = kind.as_str(), message, "plugin refused a call");
            match kind {
                PluginErrorKind::Invalid => ApiError::Status(StatusCode::BAD_REQUEST, "invalid"),
                PluginErrorKind::Denied => ApiError::Forbidden("forbidden"),
                PluginErrorKind::Unavailable | PluginErrorKind::Failed => {
                    ApiError::Status(StatusCode::BAD_GATEWAY, "plugin_failed")
                }
            }
        }
        CallError::Undeclared(what) => {
            tracing::info!(what, "call to something the plugin does not declare");
            ApiError::NotFound
        }
        CallError::Timeout => ApiError::Status(StatusCode::BAD_GATEWAY, "plugin_timeout"),
        CallError::Suspended => ApiError::Unavailable("plugin_suspended"),
        other => {
            tracing::warn!(error = %other, "plugin call failed");
            ApiError::Status(StatusCode::BAD_GATEWAY, "plugin_failed")
        }
    }
}

/// The live version of `plugin` if the member may use it.
pub(crate) async fn usable(
    state: &AppState,
    plugin: &str,
    member: &Member,
) -> Result<fa_host::Active, ApiError> {
    let id = PluginId::parse(plugin).map_err(|_| ApiError::NotFound)?;
    let active = plugins(state)?
        .registry()
        .active(&id)
        .await
        .ok_or(ApiError::NotFound)?;
    if !audience_allows(active.manifest(), member) {
        return Err(ApiError::NotFound);
    }
    Ok(active)
}

#[derive(Debug, Serialize)]
struct ViewInfo {
    id: String,
    title: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hide_in: Vec<fa_core::Mode>,
}

#[derive(Debug, Serialize)]
struct PluginInfo {
    id: String,
    name: String,
    version: String,
    family: String,
    scope: Scope,
    description: String,
    views: Vec<ViewInfo>,
}

async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let plugins = plugins(&state)?;
    let mut out = Vec::new();
    for id in plugins.registry().live_ids() {
        let Some(active) = plugins.registry().active(&id).await else {
            continue;
        };
        let m = active.manifest();
        if !audience_allows(m, &current.member) || m.scope == Scope::Household {
            continue;
        }
        // A suspended plugin is not listed (api.openapi.yaml); its open
        // screens answer 503 `plugin_suspended` and show the paused state.
        if plugins.health().is_suspended(&id) {
            continue;
        }
        out.push(PluginInfo {
            id: m.id.to_string(),
            name: m.name.clone(),
            version: m.version.to_string(),
            family: m.family.clone(),
            scope: m.scope,
            description: m.description.clone(),
            views: m
                .views
                .iter()
                .map(|v| ViewInfo {
                    id: v.id.clone(),
                    title: v.title.clone(),
                    hide_in: v.hide_in.clone(),
                })
                .collect(),
        });
    }
    Ok(Json(json!({ "plugins": out })))
}

#[derive(Debug, Deserialize)]
struct ViewQuery {
    subject: Option<String>,
    params: Option<String>,
}

async fn view(
    State(state): State<AppState>,
    current: CurrentSession,
    Path((plugin, view)): Path<(String, String)>,
    Query(q): Query<ViewQuery>,
) -> Result<Json<Value>, ApiError> {
    let active = usable(&state, &plugin, &current.member).await?;
    let subject = subject_for(q.subject.as_deref(), &current.member, active.manifest())?;
    let params = match q.params.as_deref() {
        None | Some("") => json!({}),
        Some(text) if text.len() > MAX_PARAMS => {
            return Err(ApiError::Status(StatusCode::BAD_REQUEST, "invalid"));
        }
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(v @ Value::Object(_)) => v,
            _ => return Err(ApiError::Status(StatusCode::BAD_REQUEST, "invalid")),
        },
    };
    let ctx = call_context(&state, &current.member, subject.clone());
    let screen = plugins(&state)?
        .registry()
        .runtime()
        .render(&active, &ctx, &view, &params)
        .await
        .map_err(call_error)?;
    Ok(Json(json!({
        "plugin": active.manifest().id,
        "version": active.manifest().version.to_string(),
        "subject": subject,
        "level": "full",
        "screen": screen,
    })))
}

#[derive(Debug, Deserialize)]
struct SubjectQuery {
    subject: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionRequest {
    #[serde(default)]
    payload: Option<Value>,
}

async fn action(
    State(state): State<AppState>,
    current: CurrentSession,
    Path((plugin, action)): Path<(String, String)>,
    Query(q): Query<SubjectQuery>,
    body: Result<Json<ActionRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let active = usable(&state, &plugin, &current.member).await?;
    let subject = subject_for(q.subject.as_deref(), &current.member, active.manifest())?;
    let Json(body) = body.map_err(|_| ApiError::Status(StatusCode::BAD_REQUEST, "invalid"))?;
    let payload = match body.payload {
        None => json!({}),
        Some(v @ Value::Object(_)) => v,
        Some(_) => return Err(ApiError::Status(StatusCode::BAD_REQUEST, "invalid")),
    };
    let ctx = call_context(&state, &current.member, subject.clone());
    let result = plugins(&state)?
        .registry()
        .runtime()
        .action(&active, &ctx, &action, &payload)
        .await
        .map_err(call_error)?;
    Ok(Json(json!({
        "plugin": active.manifest().id,
        "version": active.manifest().version.to_string(),
        "subject": subject,
        "result": result,
    })))
}

async fn summary(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(plugin): Path<String>,
    Query(q): Query<SubjectQuery>,
) -> Result<Json<Value>, ApiError> {
    let active = usable(&state, &plugin, &current.member).await?;
    let subject = subject_for(q.subject.as_deref(), &current.member, active.manifest())?;
    let ctx = call_context(&state, &current.member, subject.clone());
    let card = plugins(&state)?
        .registry()
        .runtime()
        .summary(&active, &ctx)
        .await
        .map_err(call_error)?;
    Ok(Json(json!({
        "plugin": active.manifest().id,
        "subject": subject,
        "summary": card,
    })))
}

async fn stream(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Sse<impl tokio_stream::Stream<Item = Result<SseEvent, Infallible>>>, ApiError> {
    let rx = plugins(&state)?.subscribe();
    let own = current.member.id.to_string();
    // New inbox items: id and severity only, no text (DECISIONS 175).
    let own_member = current.member.id.clone();
    let notice_events: std::pin::Pin<
        Box<dyn tokio_stream::Stream<Item = Result<SseEvent, Infallible>> + Send>,
    > = match state.notifier() {
        Some(n) => Box::pin(BroadcastStream::new(n.subscribe()).filter_map(move |msg| {
            let live = msg.ok()?;
            if live.member != own_member {
                return None;
            }
            let event = SseEvent::default()
                .event("notification")
                .json_data(json!({ "id": live.id, "severity": live.severity.as_str() }))
                .ok()?;
            Some(Ok(event))
        })),
        None => Box::pin(tokio_stream::empty()),
    };
    let events = BroadcastStream::new(rx).filter_map(move |msg| {
        // A lagging receiver skips what it missed; screens reload on the next message.
        let msg = msg.ok()?;
        let event = match msg {
            LiveEvent::Record { plugin, subject } if subject == own => SseEvent::default()
                .event("record")
                .json_data(json!({ "plugin": plugin, "subject": subject }))
                .ok()?,
            LiveEvent::Record { .. } => return None,
            LiveEvent::Plugin { plugin, version } => SseEvent::default()
                .event("plugin")
                .json_data(json!({ "plugin": plugin, "version": version }))
                .ok()?,
            LiveEvent::PluginState { plugin, state } => SseEvent::default()
                .event("plugin_state")
                .json_data(json!({ "plugin": plugin, "state": state }))
                .ok()?,
        };
        Some(Ok(event))
    });
    Ok(Sse::new(events.merge(notice_events))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(30))))
}

fn require_admin(current: &CurrentSession) -> Result<(), ApiError> {
    if current.member.role == fa_core::Role::Admin {
        Ok(())
    } else {
        Err(ApiError::Forbidden("not_admin"))
    }
}

fn admin_plugin(p: &PluginStatus) -> Value {
    let state = if p.active.is_some() {
        "active"
    } else if p.versions.iter().any(|v| v.state == "pending") {
        "pending_approval"
    } else {
        "none"
    };
    let versions: Vec<Value> = p
        .versions
        .iter()
        .map(|v| {
            let mut out = json!({
                "version": v.version,
                "state": match v.state {
                    "pending" => "pending_approval",
                    "rolled_back" => "retired",
                    other => other,
                },
                "contract": v.contract,
                "installed_at": v.installed_at,
            });
            if !v.new_permissions.is_empty() {
                out["new_permissions"] = json!(v.new_permissions);
            }
            let error = match (v.state, &v.error) {
                (_, Some(e)) => Some(e.clone()),
                ("rolled_back", None) => Some("rolled back".to_owned()),
                _ => None,
            };
            if let Some(e) = error {
                out["error"] = json!(e);
            }
            out
        })
        .collect();
    json!({
        "id": p.id,
        "name": p.name,
        "live_version": p.active,
        "state": state,
        "versions": versions,
    })
}

async fn admin_status(state: &AppState, id: &str) -> Result<Value, ApiError> {
    let status = plugins(state)?
        .registry()
        .status()
        .await
        .map_err(registry_error)?;
    status
        .iter()
        .find(|p| p.id == id)
        .map(admin_plugin)
        .ok_or(ApiError::NotFound)
}

fn registry_error(e: RegistryError) -> ApiError {
    match e {
        RegistryError::NotFound => ApiError::NotFound,
        RegistryError::Conflict(reason) => {
            tracing::info!(reason, "plugin admin request refused");
            ApiError::Status(StatusCode::CONFLICT, "conflict")
        }
        other => {
            tracing::error!(error = %other, "plugin registry error");
            ApiError::Internal
        }
    }
}

async fn admin_list(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    require_admin(&current)?;
    let status = plugins(&state)?
        .registry()
        .status()
        .await
        .map_err(registry_error)?;
    Ok(Json(
        json!({ "plugins": status.iter().map(admin_plugin).collect::<Vec<_>>() }),
    ))
}

async fn admin_approve(
    State(state): State<AppState>,
    current: CurrentSession,
    Path((plugin, version)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&current)?;
    let id = PluginId::parse(&plugin).map_err(|_| ApiError::NotFound)?;
    let admin: &MemberId = &current.member.id;
    let outcome = plugins(&state)?
        .registry()
        .approve(&id, &version, admin, state.now())
        .await
        .map_err(registry_error)?;
    match outcome {
        fa_host::InstallOutcome::Activated { plugin, version } => {
            tracing::info!(plugin, version, admin = %admin, "plugin version approved and live");
            plugins(&state)?.switched(&plugin, &version).await;
        }
        fa_host::InstallOutcome::Failed { error, .. } => {
            tracing::warn!(
                plugin,
                version,
                error,
                "approved version failed to switch in"
            );
            return Err(ApiError::Status(StatusCode::CONFLICT, "conflict"));
        }
        _ => {}
    }
    Ok(Json(admin_status(&state, &plugin).await?))
}

async fn admin_rollback_preview(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(plugin): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&current)?;
    let id = PluginId::parse(&plugin).map_err(|_| ApiError::NotFound)?;
    let p = plugins(&state)?
        .registry()
        .rollback_preview(&id)
        .await
        .map_err(registry_error)?;
    Ok(Json(json!({
        "plugin": id,
        "from": p.from,
        "to": p.to,
        "records_lost": p.records_lost,
    })))
}

async fn admin_rollback(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(plugin): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&current)?;
    let id = PluginId::parse(&plugin).map_err(|_| ApiError::NotFound)?;
    let done = plugins(&state)?
        .registry()
        .rollback(&id, state.now())
        .await
        .map_err(registry_error)?;
    tracing::info!(plugin, from = done.from, to = done.to, records_lost = done.records_lost, admin = %current.member.id, "plugin rolled back");
    plugins(&state)?.switched(&plugin, &done.to).await;
    Ok(Json(admin_status(&state, &plugin).await?))
}
