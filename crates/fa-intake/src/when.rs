//! Reads a plain date out of the member's words for the plain-task offer
//! (DESIGN_SPEC section 13 scenario 1: "remind me about my eye appointment on
//! the 14th"). Rules only, no model: a few unambiguous phrases, in the
//! family's local calendar, always today or later (DECISIONS 884).
//!
//! Understood: `today`, `tomorrow`, `the 14th` (this month, or next month
//! once the day has passed), `March 14` / `March 14th` / `14 March` /
//! `14th of March` (this year, or next year once passed), and a weekday after
//! `on` or `next` (the next one after today). Anything else gives no date.

use chrono::{Datelike, Days, Months, NaiveDate, Weekday};

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

const WEEKDAYS: [(&str, Weekday); 7] = [
    ("monday", Weekday::Mon),
    ("tuesday", Weekday::Tue),
    ("wednesday", Weekday::Wed),
    ("thursday", Weekday::Thu),
    ("friday", Weekday::Fri),
    ("saturday", Weekday::Sat),
    ("sunday", Weekday::Sun),
];

/// The due date `text` names, if it names one plainly. `today` is the
/// family's local date.
#[must_use]
pub fn due_from_text(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    for (i, w) in words.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| words[p].as_str());
        let next = words.get(i + 1).map(String::as_str);
        match w.as_str() {
            "today" => return Some(today),
            "tomorrow" => return today.checked_add_days(Days::new(1)),
            _ => {}
        }
        if let Some(month) = month_of(w) {
            // "March 14", "March 14th". "may" is also a verb: as a month it
            // needs "on" before it or an ordinal after it ("on May 3", "May 3rd").
            let plain = w != "may" || prev == Some("on") || next.is_some_and(has_ordinal_suffix);
            if let Some(day) = next.filter(|_| plain).and_then(day_of) {
                return in_year_from(today, month, day);
            }
            continue;
        }
        if let Some(day) = day_of(w) {
            // "14 March", "14th of March"
            let after = match next {
                Some("of") => words.get(i + 2).map(String::as_str),
                other => other,
            };
            if let Some(month) = after.and_then(month_of) {
                return in_year_from(today, month, day);
            }
            // "the 14th": an ordinal after "the"
            if prev == Some("the") && has_ordinal_suffix(w) {
                return in_month_from(today, day);
            }
            continue;
        }
        if matches!(prev, Some("on" | "next"))
            && let Some((_, weekday)) = WEEKDAYS.iter().find(|(name, _)| name == w)
        {
            let mut d = today.checked_add_days(Days::new(1))?;
            while d.weekday() != *weekday {
                d = d.checked_add_days(Days::new(1))?;
            }
            return Some(d);
        }
    }
    None
}

/// A month by its full name or its first three letters, 1 to 12.
fn month_of(word: &str) -> Option<u32> {
    MONTHS
        .iter()
        .position(|m| *m == word || (word.len() == 3 && m.starts_with(word)))
        .and_then(|i| u32::try_from(i + 1).ok())
}

/// A day of the month, `14` or `14th`, 1 to 31.
fn day_of(word: &str) -> Option<u32> {
    let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let suffix = &word[digits.len()..];
    if !matches!(suffix, "" | "st" | "nd" | "rd" | "th") || digits.len() > 2 {
        return None;
    }
    digits.parse().ok().filter(|d| (1..=31).contains(d))
}

fn has_ordinal_suffix(word: &str) -> bool {
    ["st", "nd", "rd", "th"].iter().any(|s| word.ends_with(s))
}

/// `day` of this month, or of the next month that has it once it has passed.
fn in_month_from(today: NaiveDate, day: u32) -> Option<NaiveDate> {
    let first = today.with_day(1)?;
    (0..12).find_map(|ahead| {
        let month = first.checked_add_months(Months::new(ahead))?;
        month.with_day(day).filter(|d| *d >= today)
    })
}

/// `month`/`day` this year, or next year once it has passed.
fn in_year_from(today: NaiveDate, month: u32, day: u32) -> Option<NaiveDate> {
    (0..=4).find_map(|ahead| {
        NaiveDate::from_ymd_opt(today.year() + ahead, month, day).filter(|d| *d >= today)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    // Tuesday 8 December 2026.
    const TODAY: &str = "2026-12-08";

    fn due(text: &str) -> Option<String> {
        due_from_text(text, d(TODAY)).map(|x| x.to_string())
    }

    #[test]
    fn the_nth_is_this_month_or_next() {
        assert_eq!(
            due("remind me about my eye appointment on the 14th").as_deref(),
            Some("2026-12-14")
        );
        assert_eq!(due("on the 8th").as_deref(), Some("2026-12-08"));
        assert_eq!(due("on the 3rd").as_deref(), Some("2027-01-03"));
        // February has no 31st: the next month that has one.
        let feb = due_from_text("the 31st", d("2027-02-10")).unwrap();
        assert_eq!(feb, d("2027-03-31"));
    }

    #[test]
    fn month_and_day_either_way_round() {
        assert_eq!(due("dentist March 3").as_deref(), Some("2027-03-03"));
        assert_eq!(due("dentist 3rd of March").as_deref(), Some("2027-03-03"));
        assert_eq!(due("call on 20 Dec").as_deref(), Some("2026-12-20"));
        assert_eq!(due("party on December 1st").as_deref(), Some("2027-12-01"));
        assert_eq!(due("Feb 29").as_deref(), Some("2028-02-29"));
    }

    #[test]
    fn words_for_days() {
        assert_eq!(due("bins today").as_deref(), Some("2026-12-08"));
        assert_eq!(
            due("Call the plumber tomorrow!").as_deref(),
            Some("2026-12-09")
        );
        assert_eq!(due("pay on Friday").as_deref(), Some("2026-12-11"));
        assert_eq!(due("next Tuesday chores").as_deref(), Some("2026-12-15"));
    }

    #[test]
    fn nothing_plain_gives_no_date() {
        for text in [
            "buy 3 eggs",
            "milk",
            "the 14 apples",
            "friday feeling",
            "I may 3 times",
            "walk 30 minutes",
            "on the 45th",
        ] {
            assert_eq!(due(text), None, "{text}");
        }
    }
}
