//! Sharing, the Family view and the audit log (WP-2.3; DESIGN_SPEC sections
//! 5 and 7). The screens are WP-2.7's; these routes give them everything.
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | `GET /api/sharing` | any member | Subjects the viewer may manage, with each plugin's explicit levels and what every other member gets |
//! | `PUT /api/sharing/{plugin}` | owner, guardian, household adult; recent Google sign-in | Sets or clears one audience's level |
//! | `GET /api/family` | any member | The summary cards others share with the viewer |
//! | `GET /api/audit?subject` | owner, guardian, household adult | Who viewed or changed what |
//!
//! Levels are decided by `consent::level` only; these routes show and store
//! them. Anything the viewer may not see is `404` (DECISIONS 75).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use fa_contract::Manifest;
use fa_core::{Audience, ConsentLevel, PluginId, Subject};
use fa_notify::{Notification, Severity};
use fa_store::{AuditAction, AuditVia, Member, NewAuditEntry, level_str, parse_level};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::consent::{self, PluginKind};
use crate::enablement::{eligible, is_on};
use crate::people::{JsonBody, invalid, require_recent_google};
use crate::plugin_api::{plugins, summary_card};
use crate::{ApiError, AppState, CurrentSession};

/// Audit entries per page by default.
const AUDIT_PAGE: u32 = 50;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/sharing", get(list))
        .route("/sharing/{plugin}", put(set))
        .route("/family", get(family))
        .route("/audit", get(audit_log))
}

/// Live manifests, in registry order.
async fn live_manifests(state: &AppState) -> Result<Vec<Manifest>, ApiError> {
    let plugins = plugins(state)?;
    let mut out = Vec::new();
    for id in plugins.registry().live_ids() {
        if let Some(active) = plugins.registry().active(&id).await {
            out.push(active.manifest().clone());
        }
    }
    Ok(out)
}

/// The subjects `viewer` may manage, with their relation: themselves (an
/// adult), their children, the households they are an adult of.
async fn managed(
    state: &AppState,
    viewer: &Member,
) -> Result<Vec<(Subject, String, &'static str)>, ApiError> {
    let store = state.store();
    let mut out = Vec::new();
    if viewer.role.is_adult() {
        out.push((
            Subject::Member(viewer.id.clone()),
            viewer.name.clone(),
            "self",
        ));
        for child in store.relations().children_of(&viewer.id).await? {
            if let Some(m) = store.members().get(&child).await? {
                out.push((Subject::Member(m.id), m.name, "child"));
            }
        }
        for h in store.relations().households_of(&viewer.id).await? {
            if store
                .relations()
                .is_adult_of_household(&viewer.id, &h)
                .await?
                && let Some(household) = store.households().get(&h).await?
            {
                out.push((Subject::Household(h), household.name, "household"));
            }
        }
    }
    Ok(out)
}

/// One plugin's sharing for one subject: the explicit levels and, when it
/// is on, the level every other member gets and why.
async fn plugin_entry(
    state: &AppState,
    subject: &Subject,
    manifest: &Manifest,
    members: &[Member],
) -> Result<Value, ApiError> {
    let store = state.store();
    let on = is_on(store, manifest, subject).await?;
    let mut grants = Vec::new();
    for g in store.consent().for_plugin(subject, &manifest.id).await? {
        grants.push(json!({
            "audience": g.audience,
            "level": level_str(g.level),
            "set_by": g.set_by,
            "set_at": g.set_at.to_rfc3339(),
        }));
    }
    let mut people = Vec::new();
    if on {
        for m in members {
            if let Subject::Member(id) = subject
                && *id == m.id
            {
                continue;
            }
            let access = consent::level(store, m, subject, manifest).await?;
            people.push(json!({
                "id": m.id,
                "name": m.name,
                "level": level_str(access.level),
                "why": access.basis.as_str(),
                "status_words_only": access.status_words_only,
            }));
        }
    }
    Ok(json!({
        "id": manifest.id,
        "name": manifest.name,
        "family": manifest.family,
        "kind": PluginKind::of(manifest).as_str(),
        "on": on,
        "grants": grants,
        "people": people,
    }))
}

/// Every audience a level can be given to, with names.
async fn audiences(state: &AppState, members: &[Member]) -> Result<Vec<Value>, ApiError> {
    let mut out = Vec::new();
    for m in members {
        out.push(json!({ "audience": m.id, "name": m.name, "kind": "member" }));
    }
    for h in state.store().households().list().await? {
        out.push(json!({ "audience": h.id, "name": h.name, "kind": "household" }));
    }
    for (audience, name) in [
        ("parents", "Parents"),
        ("grandparents", "Grandparents"),
        ("adults", "Adults"),
        ("everyone", "Everyone"),
    ] {
        out.push(json!({ "audience": audience, "name": name, "kind": "group" }));
    }
    Ok(out)
}

async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let members = store.members().list().await?;
    let manifests = live_manifests(&state).await?;
    let available = store.enablement().available().await?;
    let mut subjects = Vec::new();
    for (subject, name, relation) in managed(&state, &current.member).await? {
        let mut entries = Vec::new();
        for m in &manifests {
            if available.contains(&m.id) && eligible(store, m, &subject).await? {
                entries.push(plugin_entry(&state, &subject, m, &members).await?);
            }
        }
        subjects.push(json!({
            "id": subject,
            "kind": if matches!(subject, Subject::Member(_)) { "member" } else { "household" },
            "name": name,
            "relation": relation,
            "plugins": entries,
        }));
    }
    Ok(Json(json!({
        "subjects": subjects,
        "audiences": audiences(&state, &members).await?,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetBody {
    subject: String,
    audience: String,
    /// `private`, `summary`, `full`, or `default` to remove the explicit level.
    level: String,
}

fn fixed_rule() -> ApiError {
    ApiError::Status(StatusCode::CONFLICT, "fixed_rule")
}

async fn set(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(plugin): Path<String>,
    JsonBody(body): JsonBody<SetBody>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let viewer = &current.member;
    let subject = Subject::parse(&body.subject).map_err(|_| ApiError::NotFound)?;
    consent::may_manage(store, viewer, &subject).await?;
    // Changing sharing is a sensitive action (DESIGN_SPEC section 3).
    require_recent_google(&state, &current)?;
    let plugin_id = PluginId::parse(&plugin).map_err(|_| ApiError::NotFound)?;
    let active = plugins(&state)?
        .registry()
        .active(&plugin_id)
        .await
        .ok_or(ApiError::NotFound)?;
    let manifest = active.manifest().clone();
    drop(active);
    if !store.enablement().is_available(&manifest.id).await? {
        return Err(ApiError::NotFound);
    }
    if !eligible(store, &manifest, &subject).await? {
        return Err(ApiError::Status(StatusCode::CONFLICT, "not_eligible"));
    }
    let audience = Audience::parse(&body.audience).map_err(|_| invalid())?;
    let level = match body.level.as_str() {
        "default" => None,
        other => Some(parse_level(other).ok_or_else(invalid)?),
    };
    // The audience must exist and may not be the owner.
    match &audience {
        Audience::Member(id) => {
            let Some(member) = store.members().get(id).await? else {
                return Err(invalid());
            };
            if subject == Subject::Member(id.clone()) {
                return Err(invalid());
            }
            // Fixed rules a single-member level cannot contradict.
            if let (Subject::Member(child), Some(l)) = (&subject, level)
                && l < ConsentLevel::Full
                && store.relations().is_guardian_of(id, child).await?
            {
                return Err(fixed_rule());
            }
            if member.role == fa_core::Role::Child
                && crate::enablement::is_money(&manifest)
                && level == Some(ConsentLevel::Full)
            {
                return Err(fixed_rule());
            }
        }
        Audience::Household(h) => {
            if store.households().get(h).await?.is_none()
                || subject == Subject::Household(h.clone())
            {
                return Err(invalid());
            }
        }
        Audience::Group(_) | Audience::Everyone => {}
    }
    let now = state.now();
    match level {
        Some(l) => {
            store
                .consent()
                .set(&subject, &manifest.id, &audience, l, &viewer.id, now)
                .await?;
        }
        None => {
            store
                .consent()
                .clear(&subject, &manifest.id, &audience)
                .await?;
        }
    }
    let shown = level.map_or("default", level_str);
    store
        .audit()
        .record(
            &NewAuditEntry {
                actor: Some(viewer.id.clone()),
                action: AuditAction::SharingChanged,
                via: Some(AuditVia::Owner),
                subject: subject.clone(),
                plugin: Some(manifest.id.clone()),
                detail: format!("{audience}={shown}"),
            },
            now,
        )
        .await?;
    if let Subject::Household(h) = &subject {
        tell_other_adults(&state, viewer, h, &manifest).await;
    }
    let members = store.members().list().await?;
    Ok(Json(
        plugin_entry(&state, &subject, &manifest, &members).await?,
    ))
}

/// Household data is owned jointly: when one adult changes its sharing the
/// others are told (DESIGN_SPEC section 5). Names only, no levels.
async fn tell_other_adults(
    state: &AppState,
    actor: &Member,
    household: &fa_core::HouseholdId,
    manifest: &Manifest,
) {
    let Some(notifier) = state.notifier() else {
        tracing::info!("no notifier: household sharing change not announced");
        return;
    };
    let store = state.store();
    let name = match store.households().get(household).await {
        Ok(Some(h)) => h.name,
        _ => return,
    };
    let adults = match store.relations().adults_of_household(household).await {
        Ok(a) => a,
        Err(e) => {
            tracing::error!(error = %e, "could not list household adults");
            return;
        }
    };
    let n = Notification::core(
        Severity::Info,
        "Sharing changed",
        format!(
            "{} changed who can see {} for {}.",
            actor.name, manifest.name, name
        ),
        fa_core::DataClass::Personal,
    );
    for adult in adults.iter().filter(|a| **a != actor.id) {
        if let Err(e) = notifier.notify(adult, &n).await {
            tracing::error!(error = %e, "could not tell a household adult about a sharing change");
        }
    }
}

async fn family(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let viewer = &current.member;
    let plugins = plugins(&state)?;
    // Others: every other member, and every household the viewer is not an
    // adult of (their own households are their own data, on Home).
    let mut subjects = Vec::new();
    for m in store.members().list().await? {
        if m.id != viewer.id {
            subjects.push((Subject::Member(m.id), m.name));
        }
    }
    for h in store.households().list().await? {
        if !store
            .relations()
            .is_adult_of_household(&viewer.id, &h.id)
            .await?
        {
            subjects.push((Subject::Household(h.id), h.name));
        }
    }
    let mut cards = Vec::new();
    for id in plugins.registry().live_ids() {
        if plugins.health().is_suspended(&id) {
            continue;
        }
        let Some(active) = plugins.registry().active(&id).await else {
            continue;
        };
        for (subject, name) in &subjects {
            let access = consent::level(store, viewer, subject, active.manifest()).await?;
            if access.level == ConsentLevel::Private {
                continue;
            }
            let card = match summary_card(&state, &active, viewer, subject, &access).await {
                Ok(card) => card,
                Err(e) => {
                    // One failing plugin does not hide the others' cards.
                    tracing::info!(plugin = %id, error = %e, "summary for the Family view failed");
                    continue;
                }
            };
            let m = active.manifest();
            cards.push(json!({
                "subject": subject,
                "subject_kind": if matches!(subject, Subject::Member(_)) { "member" } else { "household" },
                "subject_name": name,
                "plugin": m.id,
                "plugin_name": m.name,
                "family": m.family,
                "level": level_str(access.level),
                "summary": card,
            }));
        }
    }
    cards.sort_by(|a, b| {
        (a["subject"].as_str(), a["plugin"].as_str())
            .cmp(&(b["subject"].as_str(), b["plugin"].as_str()))
    });
    Ok(Json(json!({ "cards": cards })))
}

#[derive(Debug, Deserialize)]
struct AuditQuery {
    subject: Option<String>,
    before: Option<i64>,
    limit: Option<u32>,
}

async fn audit_log(
    State(state): State<AppState>,
    current: CurrentSession,
    Query(q): Query<AuditQuery>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let viewer = &current.member;
    let subject = match q.subject.as_deref() {
        None => Subject::Member(viewer.id.clone()),
        Some(text) => Subject::parse(text).map_err(|_| ApiError::NotFound)?,
    };
    if !consent::may_read_audit(store, viewer, &subject).await? {
        return Err(ApiError::NotFound);
    }
    let limit = q
        .limit
        .unwrap_or(AUDIT_PAGE)
        .clamp(1, fa_store::MAX_AUDIT_PAGE);
    let rows = store.audit().for_subject(&subject, q.before, limit).await?;
    let mut entries = Vec::new();
    for e in &rows {
        let actor = match &e.actor {
            Some(id) => {
                let name = store
                    .members()
                    .get(id)
                    .await?
                    .map(|m| m.name)
                    .unwrap_or_default();
                json!({ "id": id, "name": name })
            }
            None => Value::Null,
        };
        entries.push(json!({
            "id": e.id,
            "at": e.at.to_rfc3339(),
            "actor": actor,
            "action": e.action,
            "via": e.via,
            "plugin": e.plugin,
            "detail": e.detail,
        }));
    }
    let next_before = (rows.len() == limit as usize)
        .then(|| rows.last().map(|e| e.id))
        .flatten();
    Ok(Json(json!({
        "subject": subject,
        "entries": entries,
        "next_before": next_before,
    })))
}
