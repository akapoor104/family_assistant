//! Ideas from public research.
//!
//! A plan can ask for party ideas or an itinerary. The question goes out
//! through `decide.research`, labelled `public`, and it is built here from
//! a fixed template plus a few plain facts: an age, what the person likes,
//! a place, a month, a rounded budget. It never holds a name: the plan's
//! title and "who" stay in the plan's own record, and a free-text field that
//! repeats one of them is refused (CLAUDE.md rule 6).
//!
//! The answer is asynchronous (PLUGIN_SDK section 4). `ask` saves a pending
//! marker and returns; `handle_result` finishes when `decide.result`
//! arrives. When `decide` is `unavailable` the plan shows a plain note, and
//! its starter checklist is still there.

use fa_plugin_sdk::prelude::*;

use crate::actions;
use crate::dates::{self, Date};
use crate::model::{self, Ideas, Kind, Plan};

/// The tag on a research request: `ideas:<plan id>`.
const TAG_PREFIX: &str = "ideas:";
/// Longest answer kept, in characters.
const MAX_TEXT_CHARS: usize = 6000;
const MAX_SOURCES: usize = 10;

pub fn tag(plan_id: &str) -> String {
    format!("{TAG_PREFIX}{plan_id}")
}

/// Words in a title that are not names, so they may appear in a question.
const PLAIN_WORDS: &[&str] = &[
    "birthday", "party", "trip", "to", "the", "a", "an", "of", "for", "and", "vacation", "holiday",
    "visit", "weekend", "family", "big", "surprise",
];

/// The words that would identify someone: the plan's `who`, and the
/// capitalised words of its title that are not plain words or the place.
fn name_tokens(plan: &Plan) -> Vec<String> {
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() >= 2)
            .map(str::to_lowercase)
            .collect()
    };
    let place = words(&plan.destination);
    let mut tokens = words(&plan.who);
    for raw in plan.title.split_whitespace() {
        let stem = raw.split('\'').next().unwrap_or(raw);
        let stem = stem.trim_matches(|c: char| !c.is_alphanumeric());
        let lower = stem.to_lowercase();
        let capital = stem.chars().next().is_some_and(char::is_uppercase);
        if capital
            && stem.chars().count() >= 2
            && !PLAIN_WORDS.contains(&lower.as_str())
            && !place.contains(&lower)
        {
            tokens.push(lower);
        }
    }
    tokens.sort();
    tokens.dedup();
    tokens
}

/// Whether `text` repeats any of the tokens as a word.
fn mentions(text: &str, tokens: &[String]) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .any(|w| tokens.contains(&w))
}

/// The budget as "about $200": rounded to the nearest 50 (at least 50), so
/// the question carries a band and not a figure typed in.
fn budget_phrase(budget: f64) -> String {
    let rounded = ((budget / 50.0).round() * 50.0).max(50.0);
    format!("budget around ${rounded:.0}")
}

/// "an" before 8, 11, 18 and the eighties, else "a".
fn article(age: i32) -> &'static str {
    if matches!(age, 8 | 11 | 18) || (80..90).contains(&age) {
        "an"
    } else {
        "a"
    }
}

/// The research question for a plan, or why there is none.
pub fn question(plan: &Plan) -> Result<String> {
    let tokens = name_tokens(plan);
    for (text, what) in [
        (&plan.interests, "interests"),
        (&plan.destination, "destination"),
    ] {
        if mentions(text, &tokens) {
            return Err(Error::invalid(format!(
                "{what} must not include a name: the ideas request goes to a search service"
            )));
        }
    }
    let date = plan
        .date_parsed()
        .ok_or_else(|| Error::failed("the plan's date is malformed"))?;
    let mut question = match plan.kind {
        Kind::Birthday => {
            let mut q = match plan.age_turning() {
                Some(age) => format!("Birthday party ideas for {} {age}-year-old", article(age)),
                None => "Birthday party ideas".to_owned(),
            };
            if !plan.interests.is_empty() {
                q.push_str(&format!(" who likes {}", plan.interests));
            }
            q
        }
        Kind::Trip => {
            let days = plan
                .end_date
                .as_deref()
                .and_then(Date::parse)
                .map(|end| date.days_until(end) + 1)
                .filter(|d| (1..=60).contains(d));
            let mut q = match days {
                Some(d) => format!("{d}-day itinerary for {}", plan.destination),
                None => format!("Itinerary ideas for {}", plan.destination),
            };
            q.push_str(&format!(" in {}", dates::month_name(date)));
            if plan.with_child {
                q.push_str(" with a child");
            }
            q
        }
    };
    if let Some(budget) = plan.budget.filter(|b| *b > 0.0) {
        question.push_str(&format!(", {}", budget_phrase(budget)));
    }
    Ok(question)
}

/// The "Find ideas" button: asks the question and saves a pending marker.
pub fn ask(cx: &Ctx, payload: &Value) -> Result<Value> {
    if cx.is_system() {
        return Err(Error::invalid("a member must do this"));
    }
    let plan = model::plan(actions::id_field(payload, "plan")?)?
        .ok_or_else(|| Error::invalid("no such plan"))?;
    // One request at a time; one pending since an earlier day is stale.
    if let Some(old) = model::ideas(&plan.id)?
        && old.state == "pending"
        && old.asked_on == cx.today()
    {
        return Ok(ui::done("Still looking. Check back in a minute."));
    }
    let question = question(&plan)?;
    let mut ideas = Ideas {
        state: "pending".to_owned(),
        request: String::new(),
        asked_on: cx.today().to_owned(),
        text: String::new(),
        sources: Vec::new(),
    };
    match decide::research(&question, DataClass::Public, &tag(&plan.id)) {
        Ok(request) => {
            ideas.request = request;
            model::save_ideas(&plan.id, &ideas)?;
            Ok(ui::done_then(
                "Looking for ideas. This can take a minute.",
                "plan",
                json!({ "id": plan.id }),
            ))
        }
        Err(e) if e.is_unavailable() => {
            ideas.state = "unavailable".to_owned();
            model::save_ideas(&plan.id, &ideas)?;
            Ok(ui::done_then(
                "Ideas from the web are not available right now. The checklist still works.",
                "plan",
                json!({ "id": plan.id }),
            ))
        }
        Err(e) => Err(e),
    }
}

/// `decide.result`: finishes a pending request. Results for a request that
/// is not the plan's current one, or that was already finished, are ignored
/// (delivery is at least once).
pub fn handle_result(event: &Event) -> Result<()> {
    let Some(plan_id) = event
        .payload
        .get("tag")
        .and_then(Value::as_str)
        .and_then(|t| t.strip_prefix(TAG_PREFIX))
    else {
        return Ok(());
    };
    if actions::check_id(plan_id).is_err() {
        return Ok(());
    }
    let request = event.payload.get("request").and_then(Value::as_str);
    let Some(mut ideas) = model::ideas(plan_id)? else {
        return Ok(());
    };
    if ideas.state != "pending" || request != Some(ideas.request.as_str()) {
        return Ok(());
    }
    if event.payload.get("ok").and_then(Value::as_bool) == Some(true) {
        ideas.state = "ok".to_owned();
        ideas.text = event.payload["text"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(MAX_TEXT_CHARS)
            .collect();
        ideas.sources = event.payload["sources"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| {
                        let url = s["url"].as_str().filter(|u| u.starts_with("https://"))?;
                        let title = s["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(url);
                        Some((title.chars().take(120).collect(), url.to_owned()))
                    })
                    .take(MAX_SOURCES)
                    .collect()
            })
            .unwrap_or_default();
    } else {
        ideas.state = match event.payload.get("reason").and_then(Value::as_str) {
            Some("failed") => "failed",
            _ => "unavailable",
        }
        .to_owned();
    }
    model::save_ideas(plan_id, &ideas)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::sample;

    #[test]
    fn a_birthday_question_has_an_age_and_interests_and_no_name() {
        let q = question(&sample()).unwrap();
        assert_eq!(
            q,
            "Birthday party ideas for an 11-year-old who likes robotics, budget around $200"
        );
        assert!(!q.to_lowercase().contains("maya"));
    }

    #[test]
    fn a_trip_question_has_days_place_month_and_no_title() {
        let mut p = sample();
        p.kind = Kind::Trip;
        p.title = "Trip to Yosemite".into();
        p.who = String::new();
        p.destination = "Yosemite".into();
        p.date = "2027-06-10".into();
        p.end_date = Some("2027-06-12".into());
        p.with_child = true;
        p.budget = None;
        assert_eq!(
            question(&p).unwrap(),
            "3-day itinerary for Yosemite in June with a child"
        );
    }

    #[test]
    fn a_name_in_a_free_text_field_is_refused() {
        let mut p = sample();
        p.interests = "robotics and Maya's friends".into();
        assert!(question(&p).is_err());
        let mut p = sample();
        p.title = "Grandma Rose's 80th".into();
        p.who = "Rose".into();
        p.interests = "tea with rose petals".into();
        assert!(question(&p).is_err());
    }

    #[test]
    fn budgets_go_out_as_a_rounded_band() {
        assert_eq!(budget_phrase(212.0), "budget around $200");
        assert_eq!(budget_phrase(10.0), "budget around $50");
    }
}
