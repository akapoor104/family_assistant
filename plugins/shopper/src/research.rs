//! Asking for research and receiving the answer.
//!
//! `decide.research` answers later (PLUGIN_SDK section 4): the plugin saves
//! a pending marker on the need and shows a `pending` card; when the core
//! delivers `decide.result` (the plugin subscribes to it, DECISIONS 317) the
//! answer and its sources are saved and the screen reloads itself.
//!
//! The question is built only by `outbound` from structured fields. When
//! `decide` is unavailable the need keeps working by hand.

use fa_plugin_sdk::prelude::*;

use crate::model::{self, Mode, Need, Pending, Research};
use crate::outbound::{self, Brief};

/// Longest research text kept, in characters.
const MAX_TEXT_CHARS: usize = 4000;
/// Most sources kept.
const MAX_SOURCES: usize = 10;

/// The words that must not be sent: everything the member typed as a name
/// or label for this need.
fn forbidden(need: &Need) -> Vec<String> {
    outbound::forbidden_words(&[
        need.label.as_str(),
        need.person.as_deref().unwrap_or(""),
        need.plan.as_deref().unwrap_or(""),
    ])
}

/// The structured brief of a gift need.
#[must_use]
pub fn brief(need: &Need) -> Brief {
    Brief {
        age: need.age,
        interests: outbound::clean_interests(&need.interests, &forbidden(need)),
        budget_band: need.budget_max.map(outbound::budget_band),
        category: Some(outbound::category_or_other(&need.category)),
    }
}

/// The question for a need, or `None` when there is nothing safe to ask
/// (a wish, or a gift with no age, interests or category yet, or a bargain
/// whose item has no plain lowercase words).
#[must_use]
pub fn question(need: &Need) -> Option<String> {
    match need.mode {
        Mode::Gift => {
            let b = brief(need);
            (b.age.is_some() || !b.interests.is_empty() || b.category != Some("other"))
                .then(|| outbound::gift_question(&b))
        }
        Mode::Bargain => {
            let item = outbound::clean_phrase(&need.item, &forbidden(need));
            (!item.is_empty())
                .then(|| outbound::bargain_question(&item, need.target.map(outbound::budget_band)))
        }
        Mode::Wish => None,
    }
}

/// Queues the research and marks the need pending.
pub fn request(cx: &Ctx, need: &mut Need) -> Result<Value> {
    if need.pending.is_some() {
        return Ok(ui::done("Already looking"));
    }
    let q = question(need).ok_or_else(|| {
        Error::invalid("add an age, interests or a category (in lowercase words) first")
    })?;
    need.question = q.clone();
    need.research_note = String::new();
    match decide::research(&q, DataClass::Public, &need.tag()) {
        Ok(request) => {
            need.pending = Some(Pending {
                request,
                asked_on: cx.today().to_owned(),
            });
            model::save_need(need)?;
            Ok(ui::done("Looking for ideas. This can take a few minutes."))
        }
        Err(e) if e.is_unavailable() => {
            need.research_note = "unavailable".to_owned();
            model::save_need(need)?;
            Ok(ui::done(
                "Research is not available right now. You can add ideas by hand.",
            ))
        }
        Err(e) => Err(e),
    }
}

/// `decide.result`: finishes the request the need is waiting for.
pub fn handle_result(cx: &Ctx, event: &Event) -> Result<()> {
    let p = &event.payload;
    let Some(id) = p
        .get("tag")
        .and_then(Value::as_str)
        .and_then(|t| t.strip_prefix("need:"))
    else {
        return Ok(());
    };
    let Some(mut need) = model::need(id)? else {
        return Ok(());
    };
    let request = p.get("request").and_then(Value::as_str).unwrap_or("");
    // A duplicate or a stale answer finds no matching marker.
    if need.pending.as_ref().is_none_or(|m| m.request != request) {
        return Ok(());
    }
    need.pending = None;
    if p.get("ok").and_then(Value::as_bool) == Some(true) {
        let text: String = p
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(MAX_TEXT_CHARS)
            .collect();
        let sources: Vec<Value> = p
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
            .collect();
        need.research = Some(Research {
            text,
            sources,
            found_on: cx.today().to_owned(),
        });
        need.research_note = String::new();
    } else {
        need.research_note = match p.get("reason").and_then(Value::as_str) {
            Some("unavailable") | None => "unavailable",
            Some(_) => "failed",
        }
        .to_owned();
    }
    model::save_need(&need)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn need(mode: Mode) -> Need {
        Need {
            id: "n1".into(),
            mode,
            label: "Emma".into(),
            person: Some("p_emma_x".into()),
            plan: Some("plan_emmas_party".into()),
            occasion_date: None,
            age: Some(10),
            interests: "robotics, emma likes frogs, Minecraft".into(),
            budget_max: Some(48.0),
            category: "toys".into(),
            item: "emma's stand mixer".into(),
            note: "from Emma".into(),
            target: Some(240.0),
            needed_by: None,
            status: "open".into(),
            source: "manual".into(),
            created: "2027-01-01".into(),
            pending: None,
            research: None,
            research_note: String::new(),
            question: String::new(),
        }
    }

    #[test]
    fn no_person_label_plan_name_or_member_entered_name_reaches_research_arguments() {
        for mode in [Mode::Gift, Mode::Bargain] {
            let n = need(mode);
            let q = question(&n).expect("something to ask");
            let lower = q.to_lowercase();
            for banned in ["emma", "plan_", "p_", "minecraft", "from emma"] {
                assert!(!lower.contains(banned), "{banned} in {q}");
            }
        }
        let q = question(&need(Mode::Gift)).unwrap();
        assert_eq!(
            q,
            "Gift ideas for a 10-year-old who likes robotics, likes frogs. Budget: 25 to 50. Category: toys. Suggest a few specific, widely available products with a typical price range and where they are sold. Give sources."
        );
    }

    #[test]
    fn nothing_is_asked_when_nothing_safe_is_left() {
        let mut n = need(Mode::Gift);
        n.age = None;
        n.interests = "Emma".into();
        n.category = "other".into();
        assert_eq!(question(&n), None);
        let mut b = need(Mode::Bargain);
        b.item = "Emma's".into();
        assert_eq!(question(&b), None);
        assert_eq!(question(&need(Mode::Wish)), None);
    }
}
