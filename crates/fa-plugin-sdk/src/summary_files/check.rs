//! Content rules shared by every kind of summary file: what counts as an
//! identifier, a long number, a full date or an e-mail address, and the
//! [`Problem`] a check reports.
//!
//! A problem never carries a value from the file, only a fixed message and a
//! path made of field names and positions of this format. That keeps invalid
//! sensitive input out of logs and error strings.

use serde_json::{Map, Value};

/// Most digits (spaces and dashes between them allowed) a text may hold in a
/// row before it is taken for an account number, a phone number or a
/// government identifier.
pub const MAX_DIGIT_RUN: usize = 8;

/// Longest free text of any kind, in characters.
pub const MAX_TEXT: usize = 80;

/// One thing wrong with a summary file or a set of answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Where, in this format's own names: `accounts[1].allocation`.
    pub path: String,
    /// What, in a fixed sentence that holds none of the input.
    pub message: &'static str,
}

impl Problem {
    /// A problem at `path`.
    #[must_use]
    pub fn new(path: impl Into<String>, message: &'static str) -> Self {
        Self {
            path: path.into(),
            message,
        }
    }
}

/// The text shown for any content the format does not allow in free text.
pub const REFUSED_TEXT: &str =
    "has something this format does not allow (a name, an e-mail address, a long number or a full date)";

/// `m_` followed by 1 to 64 of `A-Za-z0-9_-`.
#[must_use]
pub fn is_member_id(s: &str) -> bool {
    has_prefix_id(s, "m_")
}

/// `h_` followed by 1 to 64 of `A-Za-z0-9_-`.
#[must_use]
pub fn is_household_id(s: &str) -> bool {
    has_prefix_id(s, "h_")
}

/// A member or household id.
#[must_use]
pub fn is_owner_id(s: &str) -> bool {
    is_member_id(s) || is_household_id(s)
}

fn has_prefix_id(s: &str, prefix: &str) -> bool {
    match s.strip_prefix(prefix) {
        Some(rest) => {
            (1..=64).contains(&rest.len())
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        }
        None => false,
    }
}

/// A file id as the server writes it: `fil_` and 1 to 64 of `A-Za-z0-9_-`.
#[must_use]
pub fn is_file_id(s: &str) -> bool {
    has_prefix_id(s, "fil_")
}

/// `YYYY-MM-DD` with a month from 1 to 12 and a day from 1 to 31.
#[must_use]
pub fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if !(digits(0..4) && digits(5..7) && digits(8..10)) {
        return false;
    }
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// `YYYY-MM`.
#[must_use]
pub fn is_year_month(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 7 || b[4] != b'-' {
        return false;
    }
    if !(b[..4].iter().all(u8::is_ascii_digit) && b[5..].iter().all(u8::is_ascii_digit)) {
        return false;
    }
    (1..=12).contains(&s[5..7].parse::<u32>().unwrap_or(0))
}

/// `HH:MM`, 24 hours.
#[must_use]
pub fn is_clock_time(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && b[..2].iter().all(u8::is_ascii_digit)
        && b[3..].iter().all(u8::is_ascii_digit)
        && s[..2].parse::<u32>().unwrap_or(99) < 24
        && s[3..].parse::<u32>().unwrap_or(99) < 60
}

/// The year of a `YYYY-MM-DD` date.
#[must_use]
pub fn year_of(date: &str) -> Option<i64> {
    date.get(..4)?.parse().ok()
}

/// The longest run of digits in `s`, where single spaces and dashes between
/// digits do not break the run.
fn longest_digit_run(s: &str) -> usize {
    let (mut best, mut run, mut gap) = (0, 0, false);
    for c in s.chars() {
        if c.is_ascii_digit() {
            run += 1;
            gap = false;
            best = best.max(run);
        } else if (c == ' ' || c == '-') && run > 0 && !gap {
            gap = true;
        } else {
            run = 0;
            gap = false;
        }
    }
    best
}

/// Whether `s` holds `dddd-dd-dd` or `d/d/dd` style dates anywhere.
fn has_full_date(s: &str) -> bool {
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    for i in 0..b.len() {
        // 2026-12-01
        if digit(i)
            && digit(i + 1)
            && digit(i + 2)
            && digit(i + 3)
            && b.get(i + 4) == Some(&b'-')
            && digit(i + 5)
            && digit(i + 6)
            && b.get(i + 7) == Some(&b'-')
            && digit(i + 8)
            && digit(i + 9)
        {
            return true;
        }
        // 3/2/1944, 03/02/44
        if digit(i) {
            let mut j = i + 1;
            if digit(j) {
                j += 1;
            }
            if b.get(j) == Some(&b'/') && digit(j + 1) {
                let mut k = j + 2;
                if digit(k) {
                    k += 1;
                }
                if b.get(k) == Some(&b'/') && digit(k + 1) && digit(k + 2) {
                    return true;
                }
            }
        }
    }
    false
}

/// Whether free text looks like something a summary file must not hold: an
/// e-mail address, a link, a long number, a full date, or too much text.
#[must_use]
pub fn text_refused(s: &str) -> bool {
    s.chars().count() > MAX_TEXT
        || s.contains('@')
        || s.contains("://")
        || s.contains("www.")
        || longest_digit_run(s) > MAX_DIGIT_RUN
        || has_full_date(s)
        || s.chars().any(char::is_control)
}

/// Checks a free-text field: not empty, short, and nothing [`text_refused`].
pub fn check_label(s: &str, path: &str, out: &mut Vec<Problem>) {
    if s.trim().is_empty() {
        out.push(Problem::new(path, "must not be empty"));
    } else if text_refused(s) {
        out.push(Problem::new(path, REFUSED_TEXT));
    }
}

/// Whether a JSON path is one where an id may hold digits freely.
fn is_id_slot(key: &str) -> bool {
    matches!(key, "owner" | "member" | "members")
}

/// Looks through a whole parsed file for content that must never be stored:
/// in any string, an e-mail address, link, long number or full date (except
/// `as_of`), and anywhere a number too large to be an amount. Returns true
/// when something is found. Keys are checked too, so a name used as a key
/// cannot slip through.
#[must_use]
pub fn contains_forbidden(value: &Value) -> bool {
    scan(value, "", true)
}

fn scan(value: &Value, key: &str, top: bool) -> bool {
    match value {
        Value::String(s) => {
            if is_id_slot(key) && is_owner_id(s) {
                false
            } else if top && key == "as_of" {
                false
            } else {
                text_refused(s)
            }
        }
        Value::Number(n) => n.as_f64().is_some_and(|f| f.abs() > 1.0e10),
        Value::Array(items) => items.iter().any(|v| scan(v, key, false)),
        Value::Object(map) => map_forbidden(map, top),
        Value::Bool(_) | Value::Null => false,
    }
}

fn map_forbidden(map: &Map<String, Value>, top: bool) -> bool {
    map.iter().any(|(k, v)| {
        k.chars().count() > 64 || text_refused(k) || scan(v, k, top && k != "data")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_dates() {
        assert!(is_member_id("m_parent1"));
        assert!(!is_member_id("h_home1"));
        assert!(!is_member_id("m_"));
        assert!(!is_member_id("m_a b"));
        assert!(is_household_id("h_home1"));
        assert!(is_file_id("fil_01JEXAMPLE"));
        assert!(!is_file_id("../fil_1"));
        assert!(is_date("2026-12-01"));
        assert!(!is_date("2026-13-01"));
        assert!(!is_date("2026-1-01"));
        assert!(is_year_month("2026-05"));
        assert!(!is_year_month("2026-13"));
        assert!(is_clock_time("09:30"));
        assert!(!is_clock_time("24:00"));
    }

    #[test]
    fn free_text_rules() {
        assert!(!text_refused("knee pain on stairs"));
        assert!(!text_refused("Retire at 65 in 2036"));
        assert!(!text_refused("College fund 150000"));
        assert!(text_refused("someone@example.com"));
        assert!(text_refused("https://example.com/me"));
        assert!(text_refused("acct 1234 5678 9012"));
        assert!(text_refused("123-45-6789"));
        assert!(text_refused("born 1944-03-02"));
        assert!(text_refused("born 3/2/1944"));
        assert!(text_refused(&"x".repeat(81)));
        assert!(text_refused("line\nbreak"));
    }

    #[test]
    fn scan_finds_forbidden_content_but_not_ids_or_as_of() {
        let ok = serde_json::json!({
            "as_of": "2026-12-01", "owner": "h_1234567890123", "members": ["m_1234567890123"],
            "data": { "goals": [ { "label": "Retire at 65" } ], "x": 1000000 }
        });
        assert!(!contains_forbidden(&ok));
        assert!(contains_forbidden(&serde_json::json!({ "data": { "label": "a@b.c" } })));
        assert!(contains_forbidden(&serde_json::json!({ "data": { "n": 123456789012_u64 } })));
        assert!(contains_forbidden(&serde_json::json!({ "data": { "d": "1944-03-02" } })));
        assert!(contains_forbidden(&serde_json::json!({ "data": { "a@b.c": 1 } })));
    }
}
