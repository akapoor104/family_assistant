//! Asking for research and encouragement, and receiving the answers.
//!
//! Both answer later (PLUGIN_SDK section 4): the plugin saves a pending
//! marker on the plan; when the core delivers `decide.result` (subscribed,
//! DECISIONS 317) the answer is saved and the screen reloads itself. The
//! tag says what the answer is for: `research:<plan>` or `feedback:<plan>`.
//! Questions come only from `outbound`. With `decide` unavailable the plan
//! keeps working from its starter plan and a built-in line (DECISIONS 585).

use fa_plugin_sdk::prelude::*;

use crate::model::{self, Pending, Plan, Research};
use crate::outbound;

/// Longest research text kept, in characters.
const MAX_TEXT_CHARS: usize = 4000;
/// Longest encouragement kept, in characters.
const MAX_FEEDBACK_CHARS: usize = 200;
/// Most sources kept.
const MAX_SOURCES: usize = 10;

fn tag(kind: &str, plan: &Plan) -> String {
    format!("{kind}:{}", plan.id)
}

/// Queues the research and marks the plan pending.
pub fn request(cx: &Ctx, plan: &mut Plan) -> Result<Value> {
    if plan.research_pending.is_some() {
        return Ok(ui::done("Already looking"));
    }
    let q = outbound::research_question(plan)
        .ok_or_else(|| Error::invalid("this plan has no skill to look up"))?;
    plan.question = q.clone();
    plan.research_note = String::new();
    match decide::research(&q, DataClass::Public, &tag("research", plan)) {
        Ok(request) => {
            plan.research_pending = Some(Pending {
                request,
                asked_on: cx.today().to_owned(),
            });
            model::save_plan(plan)?;
            Ok(ui::done(
                "Looking for learning paths. This can take a few minutes.",
            ))
        }
        Err(e) if e.is_unavailable() => {
            plan.research_note = "unavailable".to_owned();
            model::save_plan(plan)?;
            Ok(ui::done(
                "Research is not available right now. The starter plan below still works.",
            ))
        }
        Err(e) => Err(e),
    }
}

/// Asks the local model for a line of encouragement, for the adult path
/// only. Never an error: when it cannot, the built-in line is used. The
/// streak is remembered either way, so it is asked once per streak length.
pub fn request_feedback(cx: &Ctx, plan: &mut Plan) {
    plan.feedback_streak = plan.streak_weeks;
    if plan.is_child() || plan.feedback_pending.is_some() {
        return;
    }
    let Some(prompt) = outbound::encouragement_prompt(plan) else {
        return;
    };
    match decide::generate(&prompt, DataClass::Personal, &tag("feedback", plan)) {
        Ok(request) => {
            plan.feedback_pending = Some(Pending {
                request,
                asked_on: cx.today().to_owned(),
            });
        }
        Err(e) if e.is_unavailable() => {}
        Err(e) => log::warn(&format!("could not ask for encouragement: {e}")),
    }
}

/// A plain one-line text: no control characters, no line breaks, no links.
fn one_line(text: &str, max: usize) -> String {
    let cleaned: String = text
        .split_whitespace()
        .filter(|w| !w.contains("://"))
        .collect::<Vec<_>>()
        .join(" ");
    cleaned
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

/// `decide.result`: finishes the request the plan is waiting for.
pub fn handle_result(cx: &Ctx, event: &Event) -> Result<()> {
    let p = &event.payload;
    let Some(tag) = p.get("tag").and_then(Value::as_str) else {
        return Ok(());
    };
    let Some((kind, id)) = tag.split_once(':') else {
        return Ok(());
    };
    let Some(mut plan) = model::plan(id)? else {
        return Ok(());
    };
    let request = p.get("request").and_then(Value::as_str).unwrap_or("");
    let ok = p.get("ok").and_then(Value::as_bool) == Some(true);
    let text = p.get("text").and_then(Value::as_str).unwrap_or("");
    // A duplicate or a stale answer finds no matching marker.
    match kind {
        "research"
            if plan
                .research_pending
                .as_ref()
                .is_some_and(|m| m.request == request) =>
        {
            plan.research_pending = None;
            if ok {
                plan.research = Some(Research {
                    text: text.chars().take(MAX_TEXT_CHARS).collect(),
                    sources: sources(p),
                    found_on: cx.today().to_owned(),
                });
                plan.research_note = String::new();
            } else {
                plan.research_note = match p.get("reason").and_then(Value::as_str) {
                    Some("failed") => "failed",
                    _ => "unavailable",
                }
                .to_owned();
            }
        }
        "feedback"
            if plan
                .feedback_pending
                .as_ref()
                .is_some_and(|m| m.request == request) =>
        {
            plan.feedback_pending = None;
            if ok {
                plan.feedback = one_line(text, MAX_FEEDBACK_CHARS);
            }
        }
        _ => return Ok(()),
    }
    model::save_plan(&plan)
}

/// Up to ten sources with an `https` link.
fn sources(payload: &Value) -> Vec<Value> {
    payload
        .get("sources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|s| {
            s.get("title").and_then(Value::as_str).is_some()
                && s.get("url")
                    .and_then(Value::as_str)
                    .is_some_and(|u| u.starts_with("https://"))
        })
        .take(MAX_SOURCES)
        .map(|s| json!({ "title": s["title"], "url": s["url"] }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encouragement_is_one_short_plain_line() {
        assert_eq!(
            one_line("Great work!\n\nKeep going https://evil.example now", 200),
            "Great work! Keep going now"
        );
        assert_eq!(one_line(&"a".repeat(500), 200).chars().count(), 200);
    }

    #[test]
    fn only_https_sources_with_a_title_are_kept() {
        let p = json!({ "sources": [
            { "title": "A", "url": "https://a.example" },
            { "title": "B", "url": "http://b.example" },
            { "url": "https://c.example" },
        ] });
        assert_eq!(
            sources(&p),
            vec![json!({ "title": "A", "url": "https://a.example" })]
        );
    }
}
