//! Showing amounts and dates. Amounts appear only on screens the owner
//! sees: never in an event, a log line, a task title, a summary or an error.

use crate::dates::{self, Date};

/// `$12,345` from whole dollars.
#[must_use]
pub fn dollars(amount: u64) -> String {
    let digits = amount.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("${out}")
}

/// `$12,345` from cents, rounded to the nearest dollar (half up).
#[must_use]
pub fn from_cents(cents: u64) -> String {
    dollars((cents + 50) / 100)
}

/// `-$12,345` or `$12,345` from signed cents.
#[must_use]
pub fn signed_cents(cents: i64) -> String {
    if cents < 0 {
        format!("-{}", from_cents(cents.unsigned_abs()))
    } else {
        from_cents(cents.unsigned_abs())
    }
}

/// `$12,345` from a dollar amount that may have cents; negatives show as 0.
#[must_use]
pub fn from_f64(amount: f64) -> String {
    dollars(amount.max(0.0).round() as u64)
}

/// `15 April 2026` from `2026-04-15`; the text itself if it is not a date.
#[must_use]
pub fn long_date(text: &str) -> String {
    match Date::parse(text) {
        Some(d) => format!("{} {}", dates::label(d), d.year),
        None => text.to_owned(),
    }
}

/// A percentage with one decimal where needed: `2.5%`, `22%`.
#[must_use]
pub fn percent(value: f64) -> String {
    let tenths = (value * 10.0).round() as i64;
    if tenths % 10 == 0 {
        format!("{}%", tenths / 10)
    } else {
        format!("{}.{}%", tenths / 10, (tenths % 10).abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts() {
        assert_eq!(dollars(0), "$0");
        assert_eq!(dollars(999), "$999");
        assert_eq!(dollars(1_000), "$1,000");
        assert_eq!(dollars(1_234_567), "$1,234,567");
        // 1,234.50 dollars rounds half up to 1,235.
        assert_eq!(from_cents(123_450), "$1,235");
        assert_eq!(from_cents(49), "$0");
        assert_eq!(from_cents(50), "$1");
        assert_eq!(signed_cents(-250_000), "-$2,500");
        assert_eq!(from_f64(-5.0), "$0");
        assert_eq!(from_f64(1_234.4), "$1,234");
    }

    #[test]
    fn dates_and_percent() {
        assert_eq!(long_date("2026-04-15"), "15 April 2026");
        assert_eq!(long_date("soon"), "soon");
        assert_eq!(percent(2.5), "2.5%");
        assert_eq!(percent(22.0), "22%");
        assert_eq!(percent(0.0), "0%");
    }
}
