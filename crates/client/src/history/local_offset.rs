//! Local timezone offset lookup for [`super::words::Local`].

/// This machine's time zone's offset from UTC at `secs`, in seconds east.
#[cfg(unix)]
pub(super) fn offset_at(secs: i64) -> i64 {
    // SAFETY: a zeroed `tm` is valid, and localtime_r writes only into it.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // `secs` as the C time it is: 64 bits on every target Yori builds for,
    // so no cast (and libc's `time_t` alias, deprecated on musl while its
    // width changes, isn't named); a target with another would refuse to
    // compile here rather than cut times short.
    // SAFETY: both pointers are valid for the call.
    let ok = unsafe { !libc::localtime_r(&secs, &mut tm).is_null() };
    if ok { tm.tm_gmtoff } else { 0 }
}

/// This machine's time zone's offset from UTC at `secs`, in seconds east.
#[cfg(windows)]
pub(super) fn offset_at(secs: i64) -> i64 {
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    let mut utc: libc::tm = unsafe { std::mem::zeroed() };
    let t = secs as libc::time_t;
    // SAFETY: both pointers are valid for the call.
    let ok = unsafe { libc::localtime_s(&mut local, &t) == 0 && libc::gmtime_s(&mut utc, &t) == 0 };
    if !ok {
        return 0;
    }
    tm_to_seconds(&local) - tm_to_seconds(&utc)
}

#[cfg(windows)]
fn tm_to_seconds(tm: &libc::tm) -> i64 {
    let y = i64::from(tm.tm_year) + 1900;
    let m = i64::from(tm.tm_mon) + 1;
    let d = i64::from(tm.tm_mday);
    // Howard Hinnant's civil-to-days formula.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + i64::from(tm.tm_hour) * 3600 + i64::from(tm.tm_min) * 60 + i64::from(tm.tm_sec)
}
