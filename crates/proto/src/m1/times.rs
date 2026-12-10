//! Times each way: Yori's own count seconds since 1970, and the wire
//! milliseconds since 1970, as every time it carries.

/// `ms`, milliseconds since 1970, as whole seconds since 1970.
pub(super) fn seconds_of(ms: u64) -> u64 {
    ms / 1000
}

/// `seconds` since 1970 in milliseconds, the latest the wire holds for
/// a time past it.
pub(super) fn ms_of(seconds: u64) -> u64 {
    seconds.saturating_mul(1000)
}
