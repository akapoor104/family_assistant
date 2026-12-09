//! The intake box (WP-4.5; ARCHITECTURE 5.4).
//!
//! | Route | Does |
//! |---|---|
//! | `POST /api/intake` | Routes the member's text to a plugin, or offers a plain task |
//!
//! Request: `{ "text": "...", "followup"?: { "plugin": "car-care", "answer": "Civic", "round": 1 } }`.
//! `text` is always the original text; with `followup` the answer is sent
//! back to the plugin that asked as `original\nanswer` (DECISIONS 390), at
//! most two rounds. Answers:
//!
//! - `{ "kind": "confirm", "plugin", "subject", "card" }`: the plugin's
//!   `confirm` card. Confirming runs `POST /api/plugins/{plugin}/action/{card.action}?subject=`
//!   with `card.payload`, which is where consent and enablement are checked.
//! - `{ "kind": "ask", "plugin", "ask", "options", "round" }`: one question;
//!   the answer goes back with `followup.round` set to `round`.
//! - `{ "kind": "task", "task": { "title", "data_class", "public_title"? } }`:
//!   nobody claimed the text; the offered body is for `POST /api/tasks`.
//!
//! Nothing is saved here. The text is never stored or logged. Only plugins
//! that are on for the member are asked (CLAUDE.md rule 8), as the member,
//! for the member or, for a household plugin, their household; whether the
//! member may use them is decided by `consent::level` (rule 4). The privacy
//! guard labels the text (starting from `personal`), and the class goes to
//! the gateway so sensitive text stays on the server (rules 6 and 7).

use std::collections::HashMap;

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use fa_contract::Scope;
use fa_core::{ConsentLevel, DataClass, PluginId, Subject};
use fa_intake::{Candidate, Claimer, Classifier, Outcome, Reply};
use fa_store::Member;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::consent::Access;
use crate::people::{JsonBody, invalid};
use crate::plugin_api::{call_context, check_access, plugins};
use crate::{ApiError, AppState, CurrentSession};

/// Longest follow-up answer, in characters.
const MAX_ANSWER_CHARS: usize = 200;

/// The plugin id that classify calls are booked under.
const ROUTER_ID: &str = "intake";

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/intake", post(intake))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    text: String,
    followup: Option<Followup>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Followup {
    plugin: String,
    /// What was asked; informational, the server does not use it.
    #[serde(default)]
    #[allow(dead_code)]
    question: Option<String>,
    answer: String,
    round: u8,
}

/// A plugin that is on for the member, with who it runs for.
struct Usable {
    active: fa_host::Active,
    subject: Subject,
    access: Access,
}

/// The plugins the member may use now: on for them (or their household, for
/// a household plugin they are an adult of), not suspended, Full access.
async fn usable_plugins(
    state: &AppState,
    member: &Member,
) -> Result<HashMap<PluginId, Usable>, ApiError> {
    let plugins = plugins(state)?;
    let households = state.store().relations().households_of(&member.id).await?;
    let mut out = HashMap::new();
    for id in plugins.registry().live_ids() {
        let Some(active) = plugins.registry().active(&id).await else {
            continue;
        };
        if plugins.health().is_suspended(&id) {
            continue;
        }
        let manifest = active.manifest();
        let mut subjects = Vec::new();
        if manifest.scope == Scope::Household {
            for h in &households {
                if state
                    .store()
                    .relations()
                    .is_adult_of_household(&member.id, h)
                    .await?
                {
                    subjects.push(Subject::Household(h.clone()));
                }
            }
        } else {
            subjects.push(Subject::Member(member.id.clone()));
        }
        let mut chosen = None;
        for subject in subjects {
            if !crate::enablement::is_on(state.store(), manifest, &subject).await? {
                continue;
            }
            let Ok(access) = check_access(state, member, manifest, &subject).await else {
                continue;
            };
            if access.level == ConsentLevel::Full {
                chosen = Some((subject, access));
                break;
            }
        }
        if let Some((subject, access)) = chosen {
            out.insert(
                id.clone(),
                Usable {
                    active,
                    subject,
                    access,
                },
            );
        }
    }
    Ok(out)
}

struct Gate<'a> {
    state: &'a AppState,
    member: &'a Member,
    usable: &'a HashMap<PluginId, Usable>,
    class: DataClass,
}

impl Classifier for Gate<'_> {
    async fn classify(&self, question: &str, options: &[String], text: &str) -> Option<String> {
        let gateway = self.state.plugins()?.gateway()?;
        let id = PluginId::parse(ROUTER_ID).ok()?;
        gateway
            .classify(&id, question, options, text, self.class)
            .await
            .ok()
    }
}

impl Claimer for Gate<'_> {
    async fn intake(&self, plugin: &PluginId, text: &str) -> Option<Reply> {
        let u = self.usable.get(plugin)?;
        let ctx = call_context(self.state, self.member, u.subject.clone(), &u.access);
        let registry = self.state.plugins()?.registry();
        match registry.runtime().intake(&u.active, &ctx, text).await {
            Ok(value) => Some(Reply::parse(value)),
            Err(e) => {
                // The error names no text; the plugin is skipped.
                tracing::info!(plugin = plugin.as_str(), error = %e, "intake call failed");
                None
            }
        }
    }
}

async fn intake(
    State(state): State<AppState>,
    current: CurrentSession,
    JsonBody(body): JsonBody<Body>,
) -> Result<Json<Value>, ApiError> {
    // Each call can cost a local classify call, so each member has a limit.
    if !state
        .inner
        .intake_limiter
        .allow(current.member.id.as_str(), state.now())
    {
        return Err(ApiError::TooManyRequests);
    }
    let text = body.text.trim();
    if text.is_empty() || text.chars().count() > fa_intake::MAX_TEXT_CHARS {
        return Err(invalid());
    }
    let member = &current.member;
    let usable = usable_plugins(&state, member).await?;

    // The guard labels the text; without a gateway its pattern rules alone.
    let guard = match state.plugins().and_then(|p| p.gateway()) {
        Some(g) => g.ladder().guard().clone(),
        None => fa_gateway::Guard::new(),
    };
    guard.refresh().await;
    let class = guard.assess(text, DataClass::Personal);

    let gate = Gate {
        state: &state,
        member,
        usable: &usable,
        class,
    };
    let (outcome, next_round) = match &body.followup {
        None => {
            let candidates: Vec<Candidate> = usable
                .iter()
                .map(|(id, u)| {
                    let m = u.active.manifest();
                    Candidate {
                        id: id.clone(),
                        describe: format!("{}: {}", m.name, m.description),
                        intents: m.intents.clone(),
                    }
                })
                .collect();
            // A stable order keeps ties reproducible.
            let mut candidates = candidates;
            candidates.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
            (
                fa_intake::route(text, class, &candidates, &gate, &gate).await,
                1,
            )
        }
        Some(f) => {
            if !(1..=fa_intake::MAX_ROUNDS).contains(&f.round) {
                return Err(invalid());
            }
            let answer = f.answer.trim();
            if answer.is_empty() || answer.chars().count() > MAX_ANSWER_CHARS {
                return Err(invalid());
            }
            let plugin = PluginId::parse(&f.plugin).map_err(|_| ApiError::NotFound)?;
            if !usable.contains_key(&plugin) {
                return Err(ApiError::NotFound);
            }
            let outcome = if f.round >= fa_intake::MAX_ROUNDS {
                // The last answer: one more question is not allowed.
                match fa_intake::follow_up(text, answer, class, &plugin, &gate).await {
                    o @ (Outcome::Card { .. } | Outcome::Task(_)) => o,
                    Outcome::Ask { .. } => Outcome::Task(fa_intake::task_offer(text, class)),
                }
            } else {
                // A plugin may ask a second question after the first answer.
                let combined = fa_intake::with_answer(text, answer);
                match gate.intake(&plugin, &combined).await {
                    Some(Reply::Card(card)) => Outcome::Card { plugin, card },
                    Some(Reply::Ask { ask, options }) => Outcome::Ask {
                        plugin,
                        ask,
                        options,
                    },
                    _ => Outcome::Task(fa_intake::task_offer(text, class)),
                }
            };
            (outcome, f.round + 1)
        }
    };

    Ok(Json(match outcome {
        Outcome::Card { plugin, card } => {
            let subject = usable.get(&plugin).map(|u| u.subject.to_string());
            json!({ "kind": "confirm", "plugin": plugin, "subject": subject, "card": card })
        }
        Outcome::Ask {
            plugin,
            ask,
            options,
        } => {
            let subject = usable.get(&plugin).map(|u| u.subject.to_string());
            json!({
                "kind": "ask", "plugin": plugin, "subject": subject,
                "ask": ask, "options": options, "round": next_round,
            })
        }
        Outcome::Task(t) => {
            let mut task = json!({ "title": t.title, "data_class": t.data_class });
            if let Some(p) = t.public_title {
                task["public_title"] = json!(p);
            }
            // A plainly named day becomes the task's due date, so a dated
            // reminder reaches the member's calendar (DECISIONS 884).
            let today = state
                .now()
                .with_timezone(&state.config().timezone)
                .date_naive();
            if let Some(due) = fa_intake::due_from_text(text, today) {
                task["due"] = json!(due.to_string());
            }
            json!({ "kind": "task", "task": task })
        }
    }))
}
