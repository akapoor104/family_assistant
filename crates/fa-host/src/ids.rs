//! New ids: the prefix and a ULID body (48-bit milliseconds, 80 random bits,
//! Crockford base 32), so ids sort by creation time.

use fa_core::Timestamp;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A new ULID body for `at`, or `None` if the operating system's random
/// source fails.
pub(crate) fn ulid(at: Timestamp) -> Option<String> {
    let millis = u128::try_from(at.timestamp_millis().max(0)).unwrap_or(0) & ((1 << 48) - 1);
    let mut random = [0u8; 10];
    getrandom::fill(&mut random).ok()?;
    let mut value = millis << 80;
    for (i, byte) in random.iter().enumerate() {
        value |= u128::from(*byte) << (8 * (9 - i));
    }
    let mut out = String::with_capacity(26);
    for i in 0..26 {
        let shift = 5 * (25 - i);
        out.push(char::from(ALPHABET[((value >> shift) & 0x1f) as usize]));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;

    use super::*;

    #[test]
    fn sortable_and_distinct() {
        let a = DateTime::parse_from_rfc3339("2026-12-06T10:00:00Z").unwrap();
        let b = DateTime::parse_from_rfc3339("2026-12-06T10:00:01Z").unwrap();
        let (x, y, z) = (ulid(a).unwrap(), ulid(a).unwrap(), ulid(b).unwrap());
        assert_eq!(x.len(), 26);
        assert_ne!(x, y);
        assert!(x[..10] == y[..10] && x[..10] < z[..10]);
        assert!(fa_core::EventId::parse(format!("evt_{x}")).is_ok());
    }
}
