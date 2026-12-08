//! `intake`: free text from the intake box ("plan Maya's birthday party on
//! March 3", "trip to Yosemite June 10-14").
//!
//! The plugin claims text about a birthday or a trip and answers with a
//! confirm card for the `add_plan` action. Nothing is saved here: the member
//! confirms, and then the action runs (PLUGIN_SDK section 7, rule 6). Dates
//! come from `ctx.today()` only. The names in the text go into the plan's
//! own record when it is confirmed and nowhere else.
//!
//! A follow-up answer arrives as `original\nanswer` (DECISIONS 390): the
//! kind and the title come from the first line, the date and place from any
//! line.

use fa_plugin_sdk::prelude::*;

use crate::actions::MAX_TITLE_CHARS;
use crate::dates::{self, Date};
use crate::model::Kind;

const MONTHS: [(&str, u32); 12] = [
    ("january", 1),
    ("february", 2),
    ("march", 3),
    ("april", 4),
    ("may", 5),
    ("june", 6),
    ("july", 7),
    ("august", 8),
    ("september", 9),
    ("october", 10),
    ("november", 11),
    ("december", 12),
];

/// Words that begin a request and are not part of the plan's name.
const LEADING: &[&str] = &[
    "please",
    "help me plan",
    "i want to plan",
    "we want to plan",
    "let's plan",
    "lets plan",
    "we are planning",
    "we're planning",
    "i'm planning",
    "start planning",
    "planning",
    "plan",
    "organize",
    "organise",
    "add",
];

/// Words that end a destination.
const PLACE_STOPS: &[&str] = &[
    "for", "with", "from", "by", "on", "starting", "next", "this",
];

#[derive(Debug, PartialEq)]
struct Parsed {
    kind: Kind,
    title: String,
    who: String,
    destination: String,
    start: Option<Date>,
    end: Option<Date>,
}

pub fn intake(cx: &Ctx, text: &str) -> Result<Value> {
    if cx.is_system() {
        return Ok(json!({ "claim": false }));
    }
    let today = Date::parse(cx.today()).ok_or_else(|| Error::failed("today is malformed"))?;
    let Some(p) = parse(text, today) else {
        return Ok(json!({ "claim": false }));
    };
    if p.kind == Kind::Trip && p.destination.is_empty() {
        return Ok(json!({ "ask": "Where are you going?" }));
    }
    let Some(start) = p.start else {
        return Ok(json!({ "ask": "What date is it? For example 3 March." }));
    };
    let when = when(start, p.end, today);
    let mut payload = json!({
        "kind": p.kind.as_str(),
        "title": p.title,
        "date": start.text(),
    });
    let mut lines = vec![
        json!({ "label": "Plan", "value": p.kind.label() }),
        json!({ "label": "Name", "value": clip(&p.title, 80) }),
        json!({ "label": "When", "value": when }),
    ];
    if let Some(end) = p.end {
        payload["end_date"] = json!(end.text());
    }
    if !p.destination.is_empty() {
        payload["destination"] = json!(p.destination);
        lines.push(json!({ "label": "Where", "value": clip(&p.destination, 80) }));
    }
    if !p.who.is_empty() {
        payload["who"] = json!(p.who);
    }
    Ok(json!({
        "type": "confirm",
        "title": clip(&format!("Add \"{}\", {when}?", p.title), 120),
        "lines": lines,
        "action": "add_plan",
        "payload": payload,
        "confirm_label": "Add",
    }))
}

/// `3 March`, `10 June to 14 June`; the year is added when it is not this one.
fn when(start: Date, end: Option<Date>, today: Date) -> String {
    let one = |d: Date| {
        if d.year == today.year {
            dates::label(d)
        } else {
            format!("{} {}", dates::label(d), d.year)
        }
    };
    match end {
        Some(e) if e != start => format!("{} to {}", one(start), one(e)),
        _ => one(start),
    }
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn clean(token: &str) -> String {
    token
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// A day of the month from `3`, `3rd`, `03,`.
fn day_number(token: &str) -> Option<u32> {
    let t = clean(token);
    let digits = ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|s| t.strip_suffix(s))
        .unwrap_or(&t);
    digits.parse().ok().filter(|d| (1..=31).contains(d))
}

/// `10`, or `10-14` (also with an en dash): the first day and the last.
fn day_range(token: &str) -> Option<(u32, Option<u32>)> {
    let t = token.trim_matches(|c: char| c == ',' || c == '.' || c == ';');
    match t.split_once(['-', '\u{2013}', '\u{2014}']) {
        Some((a, b)) => Some((day_number(a)?, Some(day_number(b)?))),
        None => Some((day_number(t)?, None)),
    }
}

fn month_of(token: &str) -> Option<u32> {
    let w = clean(token);
    MONTHS.iter().find(|(n, _)| *n == w).map(|(_, m)| *m)
}

/// The first `month`/`day` on or after `today`.
fn on_or_after(today: Date, month: u32, day: u32) -> Option<Date> {
    (today.year..today.year + 5)
        .filter_map(|y| Date::parse(&format!("{y:04}-{month:02}-{day:02}")))
        .find(|d| *d >= today)
}

/// Finds the first date, or date range, in the tokens. Marks the words it
/// used (and a preposition before them) in `drop`.
fn find_dates(tokens: &[&str], today: Date, drop: &mut [bool]) -> (Option<Date>, Option<Date>) {
    for i in 0..tokens.len() {
        if drop[i] {
            continue;
        }
        let word = clean(tokens[i]);
        let iso = Date::parse(tokens[i].trim_matches(|c: char| c == ',' || c == '.'));
        let found: Option<(Date, Option<Date>, usize, usize)> = if word == "tomorrow" {
            Some((today.add_days(1), None, i, i))
        } else if word == "today" {
            Some((today, None, i, i))
        } else if let Some(d) = iso {
            Some((d, None, i, i))
        } else if let Some(month) = month_of(tokens[i]) {
            month_dates(tokens, drop, i, month, today)
        } else {
            None
        };
        let Some((start, end, first, last)) = found else {
            continue;
        };
        for d in &mut drop[first..=last] {
            *d = true;
        }
        if first > 0
            && !drop[first - 1]
            && matches!(
                clean(tokens[first - 1]).as_str(),
                "in" | "on" | "by" | "before" | "from" | "during"
            )
        {
            drop[first - 1] = true;
        }
        return (Some(start), end);
    }
    (None, None)
}

/// A month word with its days: `June 10-14`, `June 10 to 14`, `10-14 June`,
/// `3 March`, or the month alone. Returns the dates and the span of tokens.
fn month_dates(
    tokens: &[&str],
    drop: &[bool],
    i: usize,
    month: u32,
    today: Date,
) -> Option<(Date, Option<Date>, usize, usize)> {
    let make = |day: u32| on_or_after(today, month, day);
    let after = tokens.get(i + 1).and_then(|t| day_range(t));
    if let Some((a, b)) = after {
        let start = make(a)?;
        let mut last = i + 1;
        let mut end_day = b;
        // "June 10 to 14", "June 10 until 14".
        if end_day.is_none()
            && tokens
                .get(i + 2)
                .is_some_and(|t| matches!(clean(t).as_str(), "to" | "until" | "through" | "thru"))
            && let Some(Some((e, None))) = tokens.get(i + 3).map(|t| day_range(t))
        {
            end_day = Some(e);
            last = i + 3;
        }
        let end = end_day
            .and_then(|e| Date::parse(&format!("{:04}-{month:02}-{e:02}", start.year)))
            .filter(|e| *e >= start);
        return Some((start, end, i, last));
    }
    if i > 0 && !drop[i - 1] {
        if let Some((a, b)) = day_range(tokens[i - 1]) {
            let start = make(a)?;
            let end = b
                .and_then(|e| Date::parse(&format!("{:04}-{month:02}-{e:02}", start.year)))
                .filter(|e| *e >= start);
            return Some((start, end, i - 1, i));
        }
    }
    // A month alone: this month means today, another the first of it.
    let start = if month == today.month {
        today
    } else {
        make(1)?
    };
    Some((start, None, i, i))
}

/// Which kind of plan the text is about, if either.
fn kind_of(text: &str) -> Option<Kind> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(str::to_lowercase)
        .collect();
    let has = |w: &str| words.iter().any(|x| x == w || x == &format!("{w}s"));
    if has("birthday") {
        Some(Kind::Birthday)
    } else if has("trip") || has("vacation") {
        Some(Kind::Trip)
    } else {
        None
    }
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |f| f.to_uppercase().chain(chars).collect())
}

/// The words of `text` with the date words removed.
fn without_dates(text: &str, today: Date) -> (Vec<String>, Option<Date>, Option<Date>) {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut drop = vec![false; tokens.len()];
    let (start, end) = find_dates(&tokens, today, &mut drop);
    let kept = tokens
        .iter()
        .zip(&drop)
        .filter(|(_, d)| !**d)
        .map(|(t, _)| (*t).to_owned())
        .collect();
    (kept, start, end)
}

fn parse(text: &str, today: Date) -> Option<Parsed> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next()?;
    let answers: Vec<&str> = lines.collect();
    let kind = kind_of(first)?;

    let (kept, mut start, mut end) = without_dates(first, today);
    // A date (or a place) may come in a later line, as the answer to a question.
    let mut answer_words: Vec<Vec<String>> = Vec::new();
    for a in &answers {
        let (words, s, e) = without_dates(a, today);
        if start.is_none() && s.is_some() {
            start = s;
            end = e;
        }
        if !words.is_empty() {
            answer_words.push(words);
        }
    }

    let mut title_words = strip_leading(kept);
    while title_words.last().is_some_and(|w| {
        matches!(
            clean(w).as_str(),
            "on" | "in" | "for" | "at" | "from" | "to"
        )
    }) {
        title_words.pop();
    }
    let mut parsed = Parsed {
        kind,
        title: String::new(),
        who: String::new(),
        destination: String::new(),
        start,
        end,
    };
    match kind {
        Kind::Birthday => {
            // "Maya's birthday": the word before it, without the 's.
            for pair in title_words.windows(2) {
                if clean(&pair[1]) == "birthday" {
                    let ends_possessive = pair[0].ends_with("'s") || pair[0].ends_with("\u{2019}s");
                    if ends_possessive {
                        parsed.who = clip(
                            pair[0].trim_end_matches("'s").trim_end_matches("\u{2019}s"),
                            60,
                        );
                    }
                    break;
                }
            }
            parsed.title = capitalise(&title_words.join(" "));
        }
        Kind::Trip => {
            let marker = title_words.iter().position(|w| {
                matches!(clean(w).as_str(), "trip" | "trips" | "vacation" | "holiday")
            });
            let mut place: Vec<String> = Vec::new();
            if let Some(m) = marker {
                let mut rest = title_words[m + 1..].iter();
                if rest
                    .next()
                    .is_some_and(|w| matches!(clean(w).as_str(), "to" | "in" | "at"))
                {
                    for w in rest {
                        if PLACE_STOPS.contains(&clean(w).as_str()) {
                            break;
                        }
                        place.push(w.clone());
                    }
                }
            }
            if place.is_empty() {
                // The answer to "Where are you going?".
                if let Some(words) = answer_words.first() {
                    place = words.clone();
                }
            }
            parsed.destination = clip(
                place
                    .join(" ")
                    .trim_matches(|c: char| !c.is_alphanumeric())
                    .trim(),
                80,
            );
            if !parsed.destination.is_empty() {
                parsed.title = clip(&format!("Trip to {}", parsed.destination), MAX_TITLE_CHARS);
            }
        }
    }
    parsed.title = clip(&parsed.title, MAX_TITLE_CHARS);
    if parsed.title.is_empty() && kind == Kind::Birthday {
        parsed.title = "Birthday".to_owned();
    }
    Some(parsed)
}

/// Drops request words from the front: "plan", "please plan", "help me plan".
fn strip_leading(mut words: Vec<String>) -> Vec<String> {
    loop {
        let lower = words.iter().map(|w| clean(w)).collect::<Vec<_>>().join(" ");
        let Some(lead) = LEADING
            .iter()
            .find(|l| lower == **l || lower.starts_with(&format!("{l} ")))
        else {
            break;
        };
        words.drain(..lead.split(' ').count());
    }
    // "a trip to", "the trip": leave as is; the trip branch looks for the marker.
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> Date {
        Date::parse("2027-01-12").unwrap()
    }

    #[test]
    fn a_birthday_with_a_name_and_a_date() {
        let p = parse("plan Maya's birthday party on March 3", today()).unwrap();
        assert_eq!(p.kind, Kind::Birthday);
        assert_eq!(p.title, "Maya's birthday party");
        assert_eq!(p.who, "Maya");
        assert_eq!(p.start.unwrap().text(), "2027-03-03");
        assert!(p.end.is_none());
    }

    #[test]
    fn a_trip_with_a_range() {
        let p = parse("trip to Yosemite June 10-14", today()).unwrap();
        assert_eq!(p.kind, Kind::Trip);
        assert_eq!(p.destination, "Yosemite");
        assert_eq!(p.title, "Trip to Yosemite");
        assert_eq!(p.start.unwrap().text(), "2027-06-10");
        assert_eq!(p.end.unwrap().text(), "2027-06-14");
    }

    #[test]
    fn other_ways_to_write_a_range() {
        let r = |t: &str| {
            let p = parse(t, today()).unwrap();
            (p.start.unwrap().text(), p.end.map(|e| e.text()))
        };
        assert_eq!(
            r("vacation in Hawaii June 10 to 14"),
            ("2027-06-10".into(), Some("2027-06-14".into()))
        );
        assert_eq!(
            r("trip to Lisbon 10-14 June"),
            ("2027-06-10".into(), Some("2027-06-14".into()))
        );
        assert_eq!(r("plan a trip to Rome in May"), ("2027-05-01".into(), None));
        assert_eq!(
            r("plan a trip to Rome on 2027-08-02"),
            ("2027-08-02".into(), None)
        );
    }

    #[test]
    fn a_followup_answer_fills_in_the_date_or_the_place() {
        let p = parse("plan Maya's birthday party\nMarch 3", today()).unwrap();
        assert_eq!(p.start.unwrap().text(), "2027-03-03");
        assert_eq!(p.title, "Maya's birthday party");
        let p = parse("plan a trip in June\nYosemite", today()).unwrap();
        assert_eq!(p.destination, "Yosemite");
        assert_eq!(p.start.unwrap().text(), "2027-06-01");
    }

    #[test]
    fn other_text_is_not_claimed() {
        assert!(parse("buy milk", today()).is_none());
        assert!(parse("rotate the tires in March", today()).is_none());
    }

    #[test]
    fn the_card_asks_for_what_is_missing_and_holds_the_name_only_in_the_payload() {
        let cx = Ctx {
            viewer: "m_parent1".into(),
            subject: "m_parent1".into(),
            role: "adult".into(),
            mode: "standard".into(),
            now: "2027-01-12T09:00:00-08:00".into(),
            timezone: "America/Los_Angeles".into(),
        };
        let ask = intake(&cx, "plan Maya's birthday party").unwrap();
        assert!(ask["ask"].as_str().is_some());
        let ask = intake(&cx, "plan a trip in June").unwrap();
        assert_eq!(ask["ask"], "Where are you going?");
        let card = intake(&cx, "plan Maya's birthday party on March 3").unwrap();
        assert_eq!(card["action"], "add_plan");
        assert_eq!(card["payload"]["who"], "Maya");
    }
}
