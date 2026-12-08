//! `intake`: text from the intake box.
//!
//! "practised piano 20 minutes" or "finished the typing lesson" becomes a
//! confirm card for `log_practice`; nothing is saved here (PLUGIN_SDK
//! section 7, rule 6). The plan is the member's one plan, or the one whose
//! skill the text names; with several plans and no skill named the plugin
//! asks once, and the answer arrives as `original\nanswer` (DECISIONS 390).
//! Only the plan and the minutes are read out of the text.

use fa_plugin_sdk::prelude::*;

use crate::model::{self, Plan};

pub fn intake(cx: &Ctx, text: &str) -> Result<Value> {
    if cx.is_system() {
        return Ok(json!({ "claim": false }));
    }
    let lower = text.trim().to_ascii_lowercase();
    if !is_practice(&lower) {
        return Ok(json!({ "claim": false }));
    }
    let plans: Vec<Plan> = model::plans()?
        .into_iter()
        .filter(Plan::is_active)
        .collect();
    let named: Vec<&Plan> = plans.iter().filter(|p| names(p, &lower)).collect();
    let plan = match (named.as_slice(), plans.as_slice()) {
        ([one], _) => *one,
        ([], [one]) => one,
        (_, []) => return Ok(json!({ "claim": false })),
        _ => {
            let options: Vec<String> = plans.iter().map(Plan::skill_label).collect();
            return Ok(json!({ "ask": "Which plan was that practice for?", "options": options }));
        }
    };
    let minutes = minutes_in(&lower);
    let mut lines = vec![json!({ "label": "Plan", "value": plan.skill_label() })];
    let mut payload = json!({ "plan": plan.id });
    if let Some(m) = minutes {
        lines.push(json!({ "label": "Minutes", "value": m.to_string() }));
        payload["minutes"] = json!(m);
    }
    Ok(json!({
        "type": "confirm",
        "title": "Mark practice",
        "lines": lines,
        "action": "log_practice",
        "payload": payload,
        "confirm_label": "Mark practised",
        "edit": { "view": "plan", "params": { "id": plan.id } },
    }))
}

fn is_practice(lower: &str) -> bool {
    ["practis", "practic", "lesson", "rehears", "drills"]
        .iter()
        .any(|k| lower.contains(k))
}

/// Whether the text names the plan's skill.
fn names(plan: &Plan, lower: &str) -> bool {
    let label = plan.skill_label().to_ascii_lowercase();
    lower.contains(&label)
        || plan.skill().is_some_and(|s| {
            lower.contains(s.label) || s.words.iter().any(|w| contains_word(lower, w))
        })
}

fn contains_word(lower: &str, word: &str) -> bool {
    lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w == word)
        || (word.contains(' ') && lower.contains(word))
}

/// "20 minutes", "20 min", "1 hour", "an hour", "half an hour", "1.5 hours".
fn minutes_in(lower: &str) -> Option<u32> {
    if lower.contains("half an hour") || lower.contains("half hour") {
        return Some(30);
    }
    let words: Vec<&str> = lower
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| ",.;:!?()".contains(c)))
        .collect();
    for (i, w) in words.iter().enumerate() {
        let next = words.get(i + 1).copied().unwrap_or("");
        // "20min" or "20 min".
        let digits: String = w
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let unit = if digits.is_empty() {
            None
        } else if w.len() > digits.len() {
            Some(&w[digits.len()..])
        } else {
            Some(next)
        };
        if let (Ok(n), Some(unit)) = (digits.parse::<f64>(), unit) {
            let per = if unit.starts_with("min") {
                1.0
            } else if unit.starts_with("hour") || unit.starts_with("hr") || unit == "h" {
                60.0
            } else {
                continue;
            };
            let m = (n * per).round();
            if (1.0..=600.0).contains(&m) {
                return Some(m as u32);
            }
        }
        if (*w == "an" || *w == "one") && next.starts_with("hour") {
            return Some(60);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minutes_are_read_from_plain_phrases() {
        assert_eq!(minutes_in("practised piano 20 minutes"), Some(20));
        assert_eq!(minutes_in("practiced coding for 45 mins."), Some(45));
        assert_eq!(minutes_in("swim practice 1.5 hours"), Some(90));
        assert_eq!(minutes_in("an hour of guitar lesson"), Some(60));
        assert_eq!(minutes_in("half an hour of typing practice"), Some(30));
        assert_eq!(minutes_in("practised 15min"), Some(15));
        assert_eq!(minutes_in("finished the typing lesson"), None);
        assert_eq!(minutes_in("practised 9999 minutes"), None);
        assert_eq!(minutes_in("lesson 3 of 10"), None);
    }

    #[test]
    fn only_practice_talk_is_claimed() {
        assert!(is_practice("practised piano"));
        assert!(is_practice("finished the typing lesson"));
        assert!(!is_practice("buy milk"));
    }
}
