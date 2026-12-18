use std::time::{SystemTime, UNIX_EPOCH};

/// Current wall-clock time as Unix milliseconds. Returns 0 if the clock is before 1970,
/// which can only happen on a badly misconfigured machine.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}
