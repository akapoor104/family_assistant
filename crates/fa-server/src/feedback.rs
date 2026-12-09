//! Feedback: comments and cheers under a shared screen (WP-6.7; DESIGN_SPEC
//! section 7, ARCHITECTURE sections 5.3 and 6).
//!
//! A core service, not a plugin. Plugins never build the strip and never
//! check consent.
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | `GET /api/plugins/{plugin}/view/{view}/feedback?subject` | anyone shown the screen at Full | `{ "can_leave", "items" }`, newest first |
//! | `POST /api/plugins/{plugin}/view/{view}/feedback?subject` | the same, but not the owner | Leave `{ "kind": "comment", "text" }` or `{ "kind": "cheer" }` |
//!
//! The decision is `consent::level` at the time of each request (DECISIONS
//! 780): Full is needed to read and to leave, and the owner (the subject
//! member, or an adult of the subject household) reads but does not leave.
//! Guardians always hold a child's data at Full, so they may do both.
//! Anything less is `404`, like a plugin that does not exist; the owner
//! trying to post is `403`.
//!
//! After a post: the plugin gets `feedback.received` (delivered with the
//! bus's consent and enablement filter, and only if its manifest lists the
//! topic); the owner and, for a child, the guardians get a generic inbox
//! item; a cheer also goes to the owner's feed as a note. A money or health
//! plugin's event carries no comment text (DECISIONS 784).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use fa_contract::Manifest;
use fa_core::{
    ConsentLevel, DataClass, Event, EventId, FeedbackId, HouseholdId, MemberId, PluginId, Role,
    Subject, Topic,
};
use fa_notify::{Notification, Severity};
use fa_store::{FeedbackKind, FeedbackRow, MAX_FEEDBACK_TEXT, Member, StoreError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::consent::{Access, Basis, PluginKind};
use crate::feed::{NoteTarget, post_note};
use crate::people::{JsonBody, invalid};
use crate::plugin_api::{plugins, usable};
use crate::{ApiError, AppState, CurrentSession};

/// The topic delivered to the plugin whose screen it was.
pub const TOPIC: &str = "feedback.received";

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route(
        "/plugins/{plugin}/view/{view}/feedback",
        get(list).post(leave),
    )
}

#[derive(Debug, Deserialize)]
struct SubjectQuery {
    subject: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Leave {
    kind: String,
    #[serde(default)]
    text: Option<String>,
}

/// The feedback object of `schemas/feedback.schema.json`. `with_text` is
/// false for the event payload of a money or health plugin.
fn to_json(row: &FeedbackRow, with_text: bool) -> Value {
    let mut v = json!({
        "id": row.id,
        "plugin": row.plugin,
        "view": row.view,
        "subject": row.subject,
        "from": row.from,
        "kind": row.kind.as_str(),
        "at": row.at.to_rfc3339(),
    });
    if row.kind == FeedbackKind::Comment && with_text {
        v["text"] = Value::String(row.text.clone());
    }
    v
}

/// Does this viewer own the screen: the subject member, or an adult of the
/// subject household?
fn is_owner(access: &Access) -> bool {
    matches!(access.basis, Basis::Owner | Basis::HouseholdAdult)
}

/// The live plugin, the subject and the viewer's access to the screen; `404`
/// unless the viewer is at Full and the view exists.
async fn screen(
    state: &AppState,
    member: &Member,
    plugin: &str,
    view: &str,
    requested: Option<&str>,
) -> Result<(fa_host::Active, Subject, Access), ApiError> {
    let (active, subject, access) = usable(state, plugin, member, requested).await?;
    if access.level != ConsentLevel::Full || active.manifest().view(view).is_none() {
        return Err(ApiError::NotFound);
    }
    Ok((active, subject, access))
}

async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
    Path((plugin, view)): Path<(String, String)>,
    Query(q): Query<SubjectQuery>,
) -> Result<Json<Value>, ApiError> {
    let (active, subject, access) = screen(
        &state,
        &current.member,
        &plugin,
        &view,
        q.subject.as_deref(),
    )
    .await?;
    let rows = state
        .store()
        .feedback()
        .list(&active.manifest().id, &view, &subject)
        .await?;
    let items: Vec<Value> = rows.iter().map(|r| to_json(r, true)).collect();
    // Display names beside the items (the items themselves stay as the
    // schema has them).
    let mut names = serde_json::Map::new();
    for r in &rows {
        if !names.contains_key(r.from.as_str())
            && let Some(m) = state.store().members().get(&r.from).await?
        {
            names.insert(r.from.to_string(), Value::String(m.name));
        }
    }
    Ok(Json(json!({
        "names": names,
        "can_leave": !is_owner(&access),
        "owner": is_owner(&access),
        "items": items,
    })))
}

async fn leave(
    State(state): State<AppState>,
    current: CurrentSession,
    Path((plugin, view)): Path<(String, String)>,
    Query(q): Query<SubjectQuery>,
    JsonBody(body): JsonBody<Leave>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    // Checked again on every post: sharing may have been lowered.
    let (active, subject, access) = screen(
        &state,
        &current.member,
        &plugin,
        &view,
        q.subject.as_deref(),
    )
    .await?;
    if is_owner(&access) {
        return Err(ApiError::Forbidden("own_screen"));
    }
    let (kind, text) = match (body.kind.as_str(), body.text) {
        ("comment", Some(text)) => {
            let text = text.trim().to_owned();
            let n = text.chars().count();
            if n == 0 || n > MAX_FEEDBACK_TEXT || text.chars().any(|c| c.is_control() && c != '\n')
            {
                return Err(invalid());
            }
            (FeedbackKind::Comment, text)
        }
        ("cheer", None) => (FeedbackKind::Cheer, String::new()),
        _ => return Err(invalid()),
    };
    let manifest = active.manifest();
    let sensitive = PluginKind::of(manifest) != PluginKind::General;
    let row = FeedbackRow {
        id: new_id()?,
        plugin: manifest.id.clone(),
        view,
        subject,
        from: current.member.id.clone(),
        kind,
        text,
        data_class: if sensitive {
            DataClass::Sensitive
        } else {
            DataClass::Personal
        },
        at: state.now(),
    };
    state.store().feedback().insert(&row).await?;
    deliver(&state, manifest, &row, !sensitive).await;
    tell_owners(&state, manifest, &row, &current.member, sensitive).await;
    if kind == FeedbackKind::Cheer {
        cheer_to_feed(&state, manifest, &row, &current.member, sensitive).await;
    }
    Ok((StatusCode::CREATED, Json(to_json(&row, true))))
}

fn new_id() -> Result<String, ApiError> {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes).map_err(|_| ApiError::Internal)?;
    let body: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    FeedbackId::parse(format!("fb_{body}"))
        .map(|id| id.to_string())
        .map_err(|_| ApiError::Internal)
}

/// Puts `feedback.received` on the bus for the plugin whose screen it was
/// (and for no other), if its manifest lists the topic. The bus applies its
/// usual filter when delivering. The event is `personal`: an event cannot be
/// `sensitive`, so a money or health plugin's carries no text at all.
async fn deliver(state: &AppState, manifest: &Manifest, row: &FeedbackRow, with_text: bool) {
    if !manifest.events.subscribes.iter().any(|t| t == TOPIC) {
        return;
    }
    let Some(bus) = plugins(state).ok().and_then(|p| p.bus()) else {
        tracing::warn!("no bus: feedback.received not delivered");
        return;
    };
    let event = (|| {
        let body = row.id.trim_start_matches("fb_");
        Event::new(
            EventId::parse(format!("evt_{body}")).ok()?,
            Topic::parse(TOPIC).ok()?,
            row.subject.clone(),
            PluginId::parse(fa_bus::CORE_SOURCE).ok()?,
            DataClass::Personal,
            row.at,
            to_json(row, with_text),
        )
        .ok()
    })();
    let Some(event) = event else {
        tracing::error!("could not build feedback.received");
        return;
    };
    if let Err(e) = bus
        .publish_to(&event, std::slice::from_ref(&manifest.id))
        .await
    {
        tracing::warn!(error = %e, "feedback.received was not published");
    }
}

/// Who is told about feedback on this subject's screen: the member, or a
/// household's adults; for a child, also its guardians. Not the sender.
async fn owners_of(
    state: &AppState,
    subject: &Subject,
    from: &MemberId,
) -> Result<Vec<MemberId>, StoreError> {
    let store = state.store();
    let mut out = match subject {
        Subject::Member(m) => {
            let mut v = vec![m.clone()];
            if store
                .members()
                .get(m)
                .await?
                .is_some_and(|c| c.role == Role::Child)
            {
                v.extend(store.relations().guardians_of(m).await?);
            }
            v
        }
        Subject::Household(h) => store.relations().adults_of_household(h).await?,
    };
    out.retain(|m| m != from);
    out.dedup();
    Ok(out)
}

/// A generic inbox item: the plugin's name, never the comment (rule 6).
async fn tell_owners(
    state: &AppState,
    manifest: &Manifest,
    row: &FeedbackRow,
    from: &Member,
    sensitive: bool,
) {
    // A cheer is announced by its feed note.
    if row.kind == FeedbackKind::Cheer {
        return;
    }
    let Some(notifier) = state.notifier() else {
        tracing::info!("no notifier: feedback notification not sent");
        return;
    };
    let to = match owners_of(state, &row.subject, &from.id).await {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(error = %e, "could not find who to tell about feedback");
            return;
        }
    };
    let class = if sensitive {
        DataClass::Sensitive
    } else {
        DataClass::Personal
    };
    for m in to {
        let n = Notification::core(
            Severity::Info,
            format!("New comment on your {}", manifest.name),
            "Open the screen to read it.",
            class,
        );
        if let Err(e) = notifier.notify(&m, &n).await {
            tracing::error!(error = %e, "could not send a feedback notification");
        }
    }
}

/// Scenario 12: a cheer also shows in the owner's feed, as a note from the
/// cheerer with no data in it. A money or health plugin is not named.
async fn cheer_to_feed(
    state: &AppState,
    manifest: &Manifest,
    row: &FeedbackRow,
    from: &Member,
    sensitive: bool,
) {
    let target = match &row.subject {
        Subject::Member(m) => NoteTarget::Member(m.clone()),
        Subject::Household(h) => NoteTarget::Household(HouseholdId::clone(h)),
    };
    let text = if sensitive {
        format!("{} cheered you on", from.name)
    } else {
        format!("{} cheered your progress in {}", from.name, manifest.name)
    };
    if let Err(e) = post_note(state, &from.id, &target, &text).await {
        tracing::warn!(error = %e, "a cheer could not be put in the feed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: FeedbackKind) -> FeedbackRow {
        FeedbackRow {
            id: "fb_abc".into(),
            plugin: PluginId::parse("career").unwrap(),
            view: "plan".into(),
            subject: Subject::parse("m_kid").unwrap(),
            from: MemberId::parse("m_mom").unwrap(),
            kind,
            text: "Great".into(),
            data_class: DataClass::Personal,
            at: chrono::DateTime::parse_from_rfc3339("2027-01-04T05:00:00Z").unwrap(),
        }
    }

    #[test]
    fn a_cheer_has_no_text_and_a_hidden_comment_has_none() {
        assert!(
            to_json(&row(FeedbackKind::Cheer), true)
                .get("text")
                .is_none()
        );
        assert!(
            to_json(&row(FeedbackKind::Comment), false)
                .get("text")
                .is_none()
        );
        assert_eq!(to_json(&row(FeedbackKind::Comment), true)["text"], "Great");
    }
}
