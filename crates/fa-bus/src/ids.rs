//! New event ids: `evt_` and a ULID body (48-bit milliseconds, 80 random
//! bits, Crockford base 32), so ids sort by creation time. Plugin-published
//! events get theirs from the host with the same shape (DECISIONS 82).

use fa_core::{EventId, TaskId, Timestamp};

use crate::BusError;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A new event id for `at`.
pub(crate) fn new_event_id(at: Timestamp) -> Result<EventId, BusError> {
    Ok(EventId::parse(prefixed("evt_", at)?)?)
}

/// A new task id for `at`.
pub(crate) fn new_task_id(at: Timestamp) -> Result<TaskId, BusError> {
    Ok(TaskId::parse(prefixed("tsk_", at)?)?)
}

fn prefixed(prefix: &str, at: Timestamp) -> Result<String, BusError> {
    let millis = u128::try_from(at.timestamp_millis().max(0)).unwrap_or(0) & ((1 << 48) - 1);
    let mut random = [0u8; 10];
    getrandom::fill(&mut random).map_err(|_| BusError::Random)?;
    let mut value = millis << 80;
    for (i, byte) in random.iter().enumerate() {
        value |= u128::from(*byte) << (8 * (9 - i));
    }
    let mut out = String::from(prefix);
    for i in 0..26 {
        let shift = 5 * (25 - i);
        out.push(char::from(ALPHABET[((value >> shift) & 0x1f) as usize]));
    }
    Ok(out)
}
