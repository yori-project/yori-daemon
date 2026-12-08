//! Wall-clock times in UTC for folder names, `started_at` and the times a
//! daemon's log lines were written, worked out from the Unix epoch without a
//! time library.

use std::time::{SystemTime, UNIX_EPOCH};

/// A wall-clock time in UTC.
pub(crate) struct Stamp {
    date: (i64, u32, u32),
    time: (u64, u64, u64),
    micros: u32,
}

impl Stamp {
    pub(crate) fn of(t: SystemTime) -> Stamp {
        let d = t.duration_since(UNIX_EPOCH).unwrap_or_default();
        let (days, s) = (d.as_secs() / 86_400, d.as_secs() % 86_400);
        Stamp { date: civil(days as i64), time: (s / 3_600, s / 60 % 60, s % 60), micros: d.subsec_micros() }
    }

    /// `20261103T142501.123456Z`: sorts in time order, and no `:`.
    pub(super) fn folder(&self) -> String {
        let ((y, mo, d), (h, mi, s)) = (self.date, self.time);
        format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}.{:06}Z", self.micros)
    }

    /// `2026-11-03T14:25:01.123456Z`.
    pub(crate) fn rfc3339(&self) -> String {
        let ((y, mo, d), (h, mi, s)) = (self.date, self.time);
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{:06}Z", self.micros)
    }
}

/// The calendar date `days` after 1970-01-01 (proleptic Gregorian).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month as u32, day as u32)
}
