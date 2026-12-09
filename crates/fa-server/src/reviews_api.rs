//! The Reviewer (WP-6.1; PLUGIN_CATALOG "Reviewer (core)", DESIGN_SPEC
//! section 7). It assembles a monthly, quarterly or annual review from the
//! plugins' `report` exports, for one member or for the whole family.
//!
//! | Route | Does |
//! |---|---|
//! | `GET /api/reviews/periods` | The periods on offer and the subjects the viewer may pick |
//! | `GET /api/reviews?period=2026-11&subject=m_x\|family` | The review, assembled now |
//!
//! Consent is decided by `consent::level` for every plugin and subject, as
//! for the Family view: Full gives the plugin's report section (and an audit
//! entry when it is someone else's data), Summary only the summary card,
//! Private nothing at all, not even the plugin's name. Reviews are never
//! stored (DECISIONS 700), so nothing derived from a sensitive plugin
//! outlives the request, and nothing here is logged beyond plugin ids.

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use chrono::NaiveDate;
use fa_core::{ConsentLevel, Mode, Subject};
use fa_store::{AuditAction, Member, level_str};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::consent::{self, Access};
use crate::enablement::is_money;
use crate::people::invalid;
use crate::plugin_api::{call_context, call_error, plugins, summary_card};
use crate::reviews::{self, Period};
use crate::{ApiError, AppState, CurrentSession};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/reviews", get(review))
        .route("/reviews/periods", get(periods))
}

fn today(state: &AppState) -> NaiveDate {
    state
        .now()
        .with_timezone(&state.config().timezone)
        .date_naive()
}

async fn periods(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let mut by_kind = serde_json::Map::new();
    for (kind, list) in reviews::available(today(&state)) {
        let items: Vec<Value> = list
            .iter()
            .map(|p| json!({ "id": p.to_string(), "label": p.label() }))
            .collect();
        by_kind.insert(kind.kind().to_owned(), Value::Array(items));
    }
    let viewer = &current.member;
    let mut subjects = vec![json!({
        "id": viewer.id, "name": viewer.name, "kind": "self",
    })];
    for m in state.store().members().list().await? {
        if m.id != viewer.id {
            subjects.push(json!({ "id": m.id, "name": m.name, "kind": "member" }));
        }
    }
    subjects.push(json!({ "id": "family", "name": "Family", "kind": "family" }));
    Ok(Json(json!({ "periods": by_kind, "subjects": subjects })))
}

#[derive(Debug, Deserialize)]
struct ReviewQuery {
    period: String,
    subject: Option<String>,
}

/// What the viewer is shown for one plugin and subject.
fn shaped(viewer: &Member, manifest: &fa_contract::Manifest, mut access: Access) -> Access {
    // A Kid-mode viewer gets no money figures: Summary at most, status
    // words only (DESIGN_SPEC section 4; the child rule in `consent::level`
    // already does this for children, this covers the mode itself).
    if viewer.mode == Mode::Kid && is_money(manifest) {
        access.level = access.level.min(ConsentLevel::Summary);
        access.status_words_only = true;
    }
    access
}

/// A section with something in it, or `None`.
fn tidy(section: &Value) -> Option<Value> {
    let list = |key: &str| -> Vec<Value> {
        section
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let (highlights, numbers, next_steps) =
        (list("highlights"), list("numbers"), list("next_steps"));
    if highlights.is_empty() && numbers.is_empty() && next_steps.is_empty() {
        return None;
    }
    Some(json!({
        "title": section.get("title").cloned().unwrap_or(Value::Null),
        "highlights": highlights,
        "numbers": numbers,
        "next_steps": next_steps,
    }))
}

async fn review(
    State(state): State<AppState>,
    current: CurrentSession,
    Query(q): Query<ReviewQuery>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let viewer = &current.member;
    let period = Period::parse(&q.period).ok_or_else(invalid)?;
    if period.start() > today(&state) {
        return Err(invalid());
    }
    let period_text = period.to_string();

    // The subjects of the review, with names.
    let mut subjects: Vec<(Subject, String)> = Vec::new();
    let (subject_id, subject_name) = match q.subject.as_deref() {
        Some("family") => {
            for m in store.members().list().await? {
                subjects.push((Subject::Member(m.id), m.name));
            }
            for h in store.households().list().await? {
                subjects.push((Subject::Household(h.id), h.name));
            }
            ("family".to_owned(), "Family".to_owned())
        }
        other => {
            let id = match other {
                None => viewer.id.clone(),
                Some(text) => fa_core::MemberId::parse(text).map_err(|_| ApiError::NotFound)?,
            };
            let member = store
                .members()
                .get(&id)
                .await?
                .ok_or(ApiError::NotFound)?;
            subjects.push((Subject::Member(member.id.clone()), member.name.clone()));
            for h in store.relations().households_of(&member.id).await? {
                if let Some(household) = store.households().get(&h).await? {
                    subjects.push((Subject::Household(h), household.name));
                }
            }
            (member.id.to_string(), member.name)
        }
    };

    let plugins = plugins(&state)?;
    let mut entries = Vec::new();
    for id in plugins.registry().live_ids() {
        if plugins.health().is_suspended(&id) {
            continue;
        }
        let Some(active) = plugins.registry().active(&id).await else {
            continue;
        };
        let manifest = active.manifest();
        for (subject, name) in &subjects {
            let access = shaped(
                viewer,
                manifest,
                consent::level(store, viewer, subject, manifest).await?,
            );
            let mut entry = json!({
                "subject": subject,
                "subject_kind": if matches!(subject, Subject::Member(_)) { "member" } else { "household" },
                "subject_name": name,
                "plugin": manifest.id,
                "plugin_name": manifest.name,
                "family": manifest.family,
                "level": level_str(access.level),
            });
            match access.level {
                ConsentLevel::Private => continue,
                ConsentLevel::Summary => match summary_card(&state, &active, viewer, subject, &access).await
                {
                    Ok(card) => entry["summary"] = card,
                    Err(e) => {
                        tracing::info!(plugin = %id, error = %e, "summary for a review failed");
                        continue;
                    }
                },
                ConsentLevel::Full => {
                    let ctx = call_context(&state, viewer, subject.clone(), &access);
                    let section = match plugins
                        .registry()
                        .runtime()
                        .report(&active, &ctx, &period_text)
                        .await
                    {
                        Ok(s) => s,
                        Err(e) => {
                            // One failing plugin does not spoil the review.
                            tracing::info!(plugin = %id, error = %call_error(e), "report for a review failed");
                            continue;
                        }
                    };
                    let Some(section) = tidy(&section) else {
                        continue;
                    };
                    consent::audit(
                        &state,
                        viewer,
                        &access,
                        AuditAction::View,
                        subject,
                        manifest,
                        &format!("review {period_text}"),
                    )
                    .await?;
                    entry["section"] = section;
                }
            }
            entries.push(entry);
        }
    }
    entries.sort_by(|a, b| {
        (a["subject"].as_str(), a["plugin"].as_str())
            .cmp(&(b["subject"].as_str(), b["plugin"].as_str()))
    });
    Ok(Json(json!({
        "period": period_text,
        "label": period.label(),
        "subject": subject_id,
        "subject_name": subject_name,
        "entries": entries,
    })))
}
