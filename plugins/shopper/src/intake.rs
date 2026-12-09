//! `intake`: text from the intake box.
//!
//! "find a gift for a 10 year old who likes robotics under 50" becomes a gift
//! need; "watch the price of a stand mixer, target 250" becomes a bargain
//! watch; "wish list: a telescope" becomes a wish. The plugin answers with a
//! confirm card for `add_need`; nothing is saved here (PLUGIN_SDK section 7,
//! rule 6). Only structured fields are taken from the text (age, interests,
//! an amount, an item); who the gift is for is not, so no name is read out
//! of it. Matching is done on a lowercase copy of the same length, and the
//! words kept come from the original text, so a capitalised word stays
//! capitalised and `outbound` can still tell it from a plain word.

use fa_plugin_sdk::prelude::*;

use crate::model::money;

const MAX_ITEM_CHARS: usize = 100;

pub fn intake(cx: &Ctx, text: &str) -> Result<Value> {
    // The intake of a child's own wish list is the form on their screen.
    if cx.is_system() || cx.role == "child" {
        return Ok(json!({ "claim": false }));
    }
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let parsed = if let Some(rest) = wish_rest(text, &lower) {
        wish(rest)
    } else if lower.contains("gift") {
        Some(gift(text, &lower))
    } else if is_bargain(&lower) {
        bargain(text, &lower)
    } else {
        None
    };
    Ok(parsed.unwrap_or_else(|| json!({ "claim": false })))
}

fn is_bargain(lower: &str) -> bool {
    ["price of", "price watch", "bargain", "deal on", "deal for"]
        .iter()
        .any(|k| lower.contains(k))
}

/// The text after `wish list:` / `wishlist:`.
fn wish_rest<'a>(text: &'a str, lower: &str) -> Option<&'a str> {
    ["wish list:", "wishlist:"]
        .iter()
        .find_map(|k| lower.starts_with(k).then(|| text.get(k.len()..)).flatten())
}

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// A positive amount from `50`, `$50`, `1,200` or `49.99`.
fn amount(word: &str) -> Option<f64> {
    let w = word
        .trim_end_matches(|c: char| ",.;:!?)".contains(c))
        .trim_start_matches(['$', '(']);
    w.replace(',', "")
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0 && *n <= 1_000_000.0)
}

/// The first amount after one of the keywords.
fn amount_after(lower: &str, keys: &[&str]) -> Option<(usize, f64)> {
    let words: Vec<(usize, &str)> = word_spans(lower);
    for (i, (start, w)) in words.iter().enumerate() {
        let w = w.trim_matches(|c: char| !c.is_ascii_alphabetic());
        if keys.contains(&w) {
            // Skip filler such as "than", "to", "of".
            for (_, next) in words.iter().skip(i + 1).take(3) {
                if let Some(n) = amount(next) {
                    return Some((*start, n));
                }
                if !["than", "to", "of", "about", "around", "at"].contains(next) {
                    break;
                }
            }
        }
    }
    None
}

fn word_spans(s: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices() {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(st)) => {
                out.push((st, &s[st..i]));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(st) = start {
        out.push((st, &s[st..]));
    }
    out
}

/// "10 year old", "10-year-old", "10yo", "aged 10".
fn age_in(lower: &str) -> Option<u32> {
    let words: Vec<&str> = lower.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        let w = w.trim_matches(|c: char| ",.;:".contains(c));
        let digits: String = w.chars().take_while(char::is_ascii_digit).collect();
        let rest = &w[digits.len()..];
        let age = digits.parse::<u32>().ok().filter(|a| *a <= 120);
        if let Some(a) = age {
            let next = words.get(i + 1).copied().unwrap_or("");
            if rest.starts_with("-year")
                || rest == "yo"
                || rest == "yr"
                || (rest.is_empty()
                    && (next.starts_with("year") || next.starts_with("yr") || next == "yo"))
            {
                return Some(a);
            }
        }
        if w == "aged"
            && let Some(a) = words.get(i + 1).and_then(|n| n.parse::<u32>().ok())
            && a <= 120
        {
            return Some(a);
        }
    }
    None
}

fn gift(text: &str, lower: &str) -> Value {
    let age = age_in(lower);
    let budget = amount_after(
        lower,
        &["under", "below", "max", "budget", "upto", "up", "less"],
    );
    // Interests: from "likes"/"loves"/"into" to the budget phrase or the end.
    let interests = [
        "who likes ",
        "likes ",
        "who loves ",
        "loves ",
        "into ",
        "enjoys ",
        "interested in ",
    ]
    .iter()
    .find_map(|k| lower.find(k).map(|i| i + k.len()))
    .map(|from| {
        let to = budget.map_or(text.len(), |(at, _)| at).max(from);
        text[from..to]
            .trim()
            .trim_end_matches([',', '.', ';'])
            .trim()
            .to_owned()
    })
    .map(|s| clip(&s, 120))
    .unwrap_or_default();
    let mut payload = json!({ "mode": "gift", "source": "intake" });
    let mut lines = Vec::new();
    let mut title = "Find a gift".to_owned();
    if let Some(a) = age {
        payload["age"] = json!(a);
        lines.push(json!({ "label": "Age", "value": a.to_string() }));
        title = format!("Find a gift for a {a}-year-old");
    }
    if !interests.is_empty() {
        payload["interests"] = json!(interests);
        lines.push(json!({ "label": "Interests", "value": interests }));
    }
    if let Some((_, b)) = budget {
        payload["budget"] = json!(b);
        lines.push(json!({ "label": "Budget", "value": format!("Up to {}", money(b)) }));
    }
    if lines.is_empty() {
        lines.push(json!({ "label": "Gift", "value": "Add details on the next screen" }));
    }
    confirm(&format!("{title}?"), lines, payload)
}

fn bargain(text: &str, lower: &str) -> Option<Value> {
    let from = ["price of ", "deal on ", "deal for "]
        .iter()
        .find_map(|k| lower.find(k).map(|i| i + k.len()))?;
    let target = amount_after(lower, &["target", "under", "below", "max", "at", "for"]);
    // The item ends at a comma, a target phrase or the end.
    let mut end = text.len();
    for stop in [",", " target", " under", " below", " at ", " for ", " max"] {
        if let Some(i) = lower[from..].find(stop) {
            end = end.min(from + i);
        }
    }
    let item = strip_article(text[from..end].trim().trim_end_matches(['.', ';']).trim());
    if item.is_empty() {
        return None;
    }
    let item = clip(item, MAX_ITEM_CHARS);
    let mut payload = json!({ "mode": "bargain", "item": item, "source": "intake" });
    let mut lines = vec![json!({ "label": "Watch the price of", "value": item })];
    if let Some((_, t)) = target {
        payload["target"] = json!(t);
        lines.push(json!({ "label": "Target price", "value": money(t) }));
    }
    Some(confirm(
        &format!("Watch the price of \"{item}\"?"),
        lines,
        payload,
    ))
}

fn wish(rest: &str) -> Option<Value> {
    let item = clip(strip_article(rest.trim()), MAX_ITEM_CHARS);
    if item.is_empty() {
        return None;
    }
    let payload = json!({ "mode": "wish", "item": item, "source": "intake" });
    let lines = vec![json!({ "label": "Wish", "value": item })];
    Some(confirm(
        &format!("Add \"{item}\" to the wish list?"),
        lines,
        payload,
    ))
}

fn strip_article(s: &str) -> &str {
    let lower = s.to_ascii_lowercase();
    for a in ["a ", "an ", "the "] {
        if lower.starts_with(a) {
            return s[a.len()..].trim_start();
        }
    }
    s
}

fn confirm(title: &str, lines: Vec<Value>, payload: Value) -> Value {
    json!({
        "type": "confirm",
        "title": clip(title, 120),
        "lines": lines,
        "action": "add_need",
        "payload": payload,
        "confirm_label": "Add",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_in_several_spellings() {
        assert_eq!(age_in("a 10 year old"), Some(10));
        assert_eq!(age_in("a 10-year-old"), Some(10));
        assert_eq!(age_in("for my 7yo"), Some(7));
        assert_eq!(age_in("aged 12"), Some(12));
        assert_eq!(age_in("under 50"), None);
    }

    #[test]
    fn amounts_follow_their_keywords() {
        assert_eq!(
            amount_after("under 50", &["under"]).map(|a| a.1),
            Some(50.0)
        );
        assert_eq!(
            amount_after("less than $1,200.", &["less"]).map(|a| a.1),
            Some(1200.0)
        );
        assert_eq!(
            amount_after("target 250", &["target"]).map(|a| a.1),
            Some(250.0)
        );
        assert_eq!(amount_after("under the tree", &["under"]), None);
    }
}
