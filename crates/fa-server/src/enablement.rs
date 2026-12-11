//! Enablement (WP-2.2; DESIGN_SPEC section 4, DECISIONS 145 to 154).
//!
//! Two steps, nothing on at install: an admin makes a plugin *available to
//! the family*, then the subject turns it *on* (a member for themselves, a
//! guardian for a child, one adult of a household for a household-scoped
//! plugin). A plugin that is off for a subject is invisible and inert for
//! that subject: its views, actions, summary and files answer `404`, it
//! receives no events and fires no schedules.
//!
//! # The check WP-2.3 builds on
//!
//! [`is_on`] is the one place that answers "is plugin P on for subject S".
//! Every route and the bus ask it, and nothing else decides it (CLAUDE.md
//! rule 4). It is true only when the switch is stored (which implies the
//! plugin is available) and the subject is still eligible ([`eligible`]:
//! scope, audience, children and money), so a role change or a new manifest
//! takes effect at once. WP-2.3 adds *who may look at S's data* on top of it
//! and does not change it.
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | `GET /api/admin/availability` | admin | Live plugins and whether each is available |
//! | `PUT /api/admin/availability/{plugin}` | admin, Google session | Make available or withdraw |
//! | `GET /api/enablement` | any member | Subjects the viewer may switch for, with each plugin's state |
//! | `PUT /api/enablement/{plugin}` | self, guardian, household adult | Turn on, or off with keep or delete |

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::routing::{get, put};
use fa_contract::{Audience, Category, Manifest, Scope};
use fa_core::{HouseholdId, MemberId, PluginId, Role, Subject};
use fa_store::{Member, Store, StoreError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::people::{JsonBody, invalid, require_admin, require_admin_change};
use crate::{ApiError, AppState, CurrentSession};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/availability", get(admin_list))
        .route("/admin/availability/{plugin}", put(admin_set))
        .route("/enablement", get(list))
        .route("/enablement/{plugin}", put(set))
}

/// Whether the manifest's audience admits this member.
pub(crate) fn audience_allows(manifest: &Manifest, member: &Member) -> bool {
    match manifest.audience {
        Audience::Everyone => true,
        Audience::Adults => member.role.is_adult(),
        Audience::GuardianManaged => member.role == Role::Child,
    }
}

/// Whether the manifest is a money plugin, which a child may never have on.
///
/// The contract has no explicit marker (DECISIONS 146), so this reads the
/// manifest: the `family` is `money` (the catalog's Money family), or the
/// plugin may store `sensitive` data and its `family` is not `health`. A
/// health plugin is sensitive too, but a guardian may turn it on for a child
/// (DECISIONS 462); an unknown sensitive plugin is still treated as money,
/// the stricter reading (CLAUDE.md rule 5).
pub(crate) fn is_money(manifest: &Manifest) -> bool {
    if let Some(category) = manifest.category {
        return category == Category::Money;
    }
    manifest.family == "money"
        || (manifest.permissions.data_class_max.is_sensitive() && manifest.family != "health")
}

/// Whether `manifest` may be on for `subject` at all: its scope fits the
/// subject, its audience admits the member, and a child never gets a money
/// plugin. A household subject must exist; a guardian-managed plugin is for
/// children, so it is never on for a household.
pub(crate) async fn eligible(
    store: &Store,
    manifest: &Manifest,
    subject: &Subject,
) -> Result<bool, StoreError> {
    match subject {
        Subject::Member(id) => {
            if manifest.scope == Scope::Household {
                return Ok(false);
            }
            Ok(match store.members().get(id).await? {
                Some(m) => {
                    audience_allows(manifest, &m) && !(m.role == Role::Child && is_money(manifest))
                }
                None => false,
            })
        }
        Subject::Household(id) => {
            if manifest.scope == Scope::Member || manifest.audience == Audience::GuardianManaged {
                return Ok(false);
            }
            Ok(store.households().get(id).await?.is_some())
        }
    }
}

/// Is plugin `manifest` on for `subject`? True only if it is available to the
/// family, switched on for the subject, and the subject is [`eligible`].
///
/// Errors must be treated as "off" by callers: never guess.
pub(crate) async fn is_on(
    store: &Store,
    manifest: &Manifest,
    subject: &Subject,
) -> Result<bool, StoreError> {
    // A stored switch implies availability: withdrawing deletes the switches
    // in the same transaction, and `enable` refuses an unavailable plugin.
    if !store.enablement().is_enabled(&manifest.id, subject).await? {
        return Ok(false);
    }
    eligible(store, manifest, subject).await
}

/// May `actor` turn plugins on and off for `subject`?
/// `404` when the actor has no relation to the subject (DECISIONS 75), `403`
/// when they belong to it but may not decide (a child, for themselves).
async fn may_change(store: &Store, actor: &Member, subject: &Subject) -> Result<(), ApiError> {
    match subject {
        Subject::Member(id) if *id == actor.id => {
            if actor.role.is_adult() {
                Ok(())
            } else {
                Err(ApiError::Forbidden("guardian_only"))
            }
        }
        Subject::Member(id) => {
            if actor.role.is_adult() && store.relations().is_guardian_of(&actor.id, id).await? {
                Ok(())
            } else {
                Err(ApiError::NotFound)
            }
        }
        Subject::Household(id) => {
            if store
                .relations()
                .is_adult_of_household(&actor.id, id)
                .await?
            {
                Ok(())
            } else if store
                .relations()
                .households_of(&actor.id)
                .await?
                .contains(id)
            {
                Err(ApiError::Forbidden("adults_only"))
            } else {
                Err(ApiError::NotFound)
            }
        }
    }
}

fn plugin_json(manifest: &Manifest) -> Value {
    json!({
        "id": manifest.id,
        "name": manifest.name,
        "family": manifest.family,
        "scope": manifest.scope,
        "audience": manifest.audience,
        "description": manifest.description,
    })
}

async fn live_manifests(state: &AppState) -> Result<Vec<Manifest>, ApiError> {
    let plugins = crate::plugin_api::plugins(state)?;
    let mut out = Vec::new();
    for id in plugins.registry().live_ids() {
        if let Some(active) = plugins.registry().active(&id).await {
            out.push(active.manifest().clone());
        }
    }
    Ok(out)
}

async fn admin_list(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    require_admin(&current)?;
    let enablement = state.store().enablement();
    let available = enablement.available().await?;
    let mut out = Vec::new();
    for m in live_manifests(&state).await? {
        let mut item = plugin_json(&m);
        let is_available = available.contains(&m.id);
        item["available"] = json!(is_available);
        item["enabled_count"] = json!(enablement.subjects_of(&m.id).await?.len());
        out.push(item);
    }
    Ok(Json(json!({ "plugins": out })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AvailabilityBody {
    available: bool,
}

async fn admin_set(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(plugin): Path<String>,
    JsonBody(body): JsonBody<AvailabilityBody>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    let id = PluginId::parse(&plugin).map_err(|_| ApiError::NotFound)?;
    let enablement = state.store().enablement();
    let mut turned_off = 0;
    if body.available {
        let live = crate::plugin_api::plugins(&state)?
            .registry()
            .active(&id)
            .await
            .is_some();
        if !live {
            return Err(ApiError::NotFound);
        }
        enablement
            .make_available(&id, &current.member.id, state.now())
            .await?;
    } else {
        turned_off = enablement.make_unavailable(&id).await?.len();
    }
    tracing::info!(plugin, available = body.available, turned_off, admin = %current.member.id, "plugin availability changed");
    Ok(Json(json!({
        "plugin": id,
        "available": body.available,
        "turned_off": turned_off,
    })))
}

async fn subject_entry(
    state: &AppState,
    manifests: &[Manifest],
    available: &[PluginId],
    subject: Subject,
    name: String,
    relation: &str,
    can_change: bool,
) -> Result<Value, ApiError> {
    let mut plugins = Vec::new();
    for m in manifests.iter().filter(|m| available.contains(&m.id)) {
        if !eligible(state.store(), m, &subject).await? {
            continue;
        }
        let mut item = plugin_json(m);
        item["on"] = json!(
            state
                .store()
                .enablement()
                .is_enabled(&m.id, &subject)
                .await?
        );
        plugins.push(item);
    }
    Ok(json!({
        "id": subject,
        "kind": match subject { Subject::Member(_) => "member", Subject::Household(_) => "household" },
        "name": name,
        "relation": relation,
        "can_change": can_change,
        "plugins": plugins,
    }))
}

async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let me = &current.member;
    let manifests = live_manifests(&state).await?;
    let available = store.enablement().available().await?;
    let mut subjects = vec![
        subject_entry(
            &state,
            &manifests,
            &available,
            Subject::Member(me.id.clone()),
            me.name.clone(),
            "self",
            me.role.is_adult(),
        )
        .await?,
    ];
    if me.role.is_adult() {
        for child in store.relations().children_of(&me.id).await? {
            if let Some(c) = store.members().get(&child).await? {
                subjects.push(
                    subject_entry(
                        &state,
                        &manifests,
                        &available,
                        Subject::Member(c.id),
                        c.name,
                        "child",
                        true,
                    )
                    .await?,
                );
            }
        }
        for h in store.relations().households_of(&me.id).await? {
            if let Some(h) = store.households().get(&h).await? {
                subjects.push(
                    subject_entry(
                        &state,
                        &manifests,
                        &available,
                        Subject::Household(h.id),
                        h.name,
                        "household",
                        true,
                    )
                    .await?,
                );
            }
        }
    }
    Ok(Json(json!({ "subjects": subjects })))
}

/// What happens to the data when a plugin is turned off.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum DataChoice {
    Keep,
    Delete,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetBody {
    subject: String,
    on: bool,
    #[serde(default)]
    data: Option<DataChoice>,
}

async fn set(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(plugin): Path<String>,
    JsonBody(body): JsonBody<SetBody>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let id = PluginId::parse(&plugin).map_err(|_| ApiError::NotFound)?;
    let subject = parse_subject(&body.subject)?;
    may_change(store, &current.member, &subject).await?;
    if body.on {
        if body.data.is_some() {
            return Err(invalid());
        }
        let active = crate::plugin_api::plugins(&state)?
            .registry()
            .active(&id)
            .await
            .ok_or(ApiError::NotFound)?;
        if !store.enablement().is_available(&id).await? {
            return Err(ApiError::NotFound);
        }
        if !eligible(store, active.manifest(), &subject).await? {
            return Err(ApiError::Status(
                axum::http::StatusCode::CONFLICT,
                "not_eligible",
            ));
        }
        let newly = store
            .enablement()
            .enable(&id, &subject, &current.member.id, state.now())
            .await?;
        // Only "on" is announced: an off plugin cannot receive an event.
        if newly
            && let Some(bus) = crate::plugin_api::plugins(&state)?.bus()
            && let Err(e) = bus
                .publish_core(
                    "member.plugin.enabled",
                    subject.clone(),
                    fa_core::DataClass::Public,
                    json!({ "plugin": id }),
                )
                .await
        {
            tracing::warn!(plugin, error = %e, "member.plugin.enabled was not published");
        }
        tracing::info!(plugin, subject = %subject, by = %current.member.id, "plugin turned on");
        return Ok(Json(
            json!({ "plugin": id, "subject": subject, "on": true }),
        ));
    }
    // Turning off must say what happens to the data.
    let choice = body.data.ok_or_else(invalid)?;
    store.enablement().disable(&id, &subject).await?;
    // A member who stops using a plugin is no longer listed as using it in
    // the feed's discovery list (DECISIONS 743).
    if let Subject::Member(member) = &subject {
        store
            .feed()
            .set_discoverable(member, &id, false, state.now())
            .await?;
    }
    let mut out =
        json!({ "plugin": id, "subject": subject, "on": false, "data": choice_name(choice) });
    if choice == DataChoice::Delete {
        let gone = store.enablement().erase(&id, &subject).await?;
        out["deleted"] = json!({ "records": gone.records, "files": gone.files });
    }
    tracing::info!(plugin, subject = %subject, by = %current.member.id, delete = (choice == DataChoice::Delete), "plugin turned off");
    Ok(Json(out))
}

fn choice_name(c: DataChoice) -> &'static str {
    match c {
        DataChoice::Keep => "keep",
        DataChoice::Delete => "delete",
    }
}

fn parse_subject(text: &str) -> Result<Subject, ApiError> {
    if text.starts_with("m_") {
        MemberId::parse(text)
            .map(Subject::Member)
            .map_err(|_| invalid())
    } else {
        HouseholdId::parse(text)
            .map(Subject::Household)
            .map_err(|_| invalid())
    }
}
