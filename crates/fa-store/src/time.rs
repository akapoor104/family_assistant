//! Time columns are UTC RFC 3339 with milliseconds (`2026-12-06T18:49:44.000Z`),
//! so comparing the text compares the times.

use chrono::{DateTime, SecondsFormat, Utc};
use fa_core::Timestamp;

use crate::StoreError;

pub(crate) fn to_db(t: &Timestamp) -> String {
    t.with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(crate) fn from_db(text: &str, column: &'static str) -> Result<Timestamp, StoreError> {
    DateTime::parse_from_rfc3339(text).map_err(|_| StoreError::Corrupt(column))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_in_utc_and_ordered_as_text() {
        let a = DateTime::parse_from_rfc3339("2026-12-06T10:00:00-05:00").unwrap();
        let b = DateTime::parse_from_rfc3339("2026-12-06T16:00:00+01:00").unwrap();
        assert_eq!(to_db(&a), "2026-12-06T15:00:00.000Z");
        assert_eq!(to_db(&b), "2026-12-06T15:00:00.000Z");
        let c = DateTime::parse_from_rfc3339("2026-12-06T15:00:00.001Z").unwrap();
        assert!(to_db(&a) < to_db(&c));
        assert_eq!(from_db(&to_db(&a), "t").unwrap(), a);
        assert!(from_db("yesterday", "t").is_err());
    }
}
