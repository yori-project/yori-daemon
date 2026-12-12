//! A session's history in words: one line per entry,
//! as the app's history tab shows it and `yori history` prints it. Both
//! need them, so they live here and the two can't disagree (D27). The entries
//! are the daemon's values (who, how, which terminal, when): this only words
//! them, and dates them by this machine's clock and time zone.

mod control;

use crate::sharing::InviteEnd;
use crate::{ControlHow, ControlMove, Happened, HistoryEntry, Person, Role};
use control::control_line;

/// A person as a line names them: their name on the session's machine.
fn name(p: &Person) -> String {
    crate::peer_text(&crate::called(Some(&p.name)))
}

/// "a viewer", "an editor", "an owner".
fn a_role(r: Role) -> &'static str {
    match r {
        Role::Viewer => "a viewer",
        Role::Editor => "an editor",
        Role::Owner => "an owner",
    }
}

/// A terminal's address, made safe to show.
fn at(address: &str) -> String {
    crate::peer_text(address)
}

/// A key code's life, as a person says it: "10 min", "1 h", "45 s".
fn span(seconds: u32) -> String {
    match seconds {
        s if s >= 3600 && s % 3600 == 0 => format!("{} h", s / 3600),
        s if s >= 60 && s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// What `entry` says, as one line (without its time): "kai took control
/// of api/1 from laptop".
pub fn line(what: &Happened) -> String {
    match what {
        Happened::Joined { .. } | Happened::Left { .. } | Happened::Role { .. } => membership_line(what),
        Happened::InviteMade { .. } | Happened::InviteUsed { .. } => invite_line(what),
        Happened::InviteEnded { how, by, .. } => invite_ended_line(how, by.as_ref()),
        Happened::Control { address, moved, .. } => control_line(&at(address), moved),
        Happened::TerminalStarted { .. }
        | Happened::TerminalEnded { .. }
        | Happened::TerminalLost { .. }
        | Happened::TerminalRemoved { .. }
        | Happened::TerminalKept { .. } => terminal_line(what),
        Happened::HelperStarted { .. } | Happened::TypedInto { .. } | Happened::TakenPrivate { .. } => {
            orchestration_line(what)
        }
        Happened::Dropped { .. } | Happened::TypingDropped { .. } | Happened::SessionEnded => record_line(what),
    }
}

// Each family's line below is asked by `line` for its own entries only:
// any other entry is a mistake there, and says so.

/// Who joined or left a session, and how their role changed.
fn membership_line(what: &Happened) -> String {
    match what {
        Happened::Joined { who, role, invite: None } => format!("{} joined as {}", name(who), a_role(*role)),
        Happened::Joined { who, role, invite: Some(_) } => {
            format!("{} joined with a key code, as {}", name(who), a_role(*role))
        }
        Happened::Left { who } => format!("{} left", name(who)),
        Happened::Role { who, was, now, by } => role_line(name(who), *was, *now, by.as_ref().map(name)),
        _ => unreachable!("not a member's entry: {what:?}"),
    }
}

/// How `who`'s role `was` changed to what it is `now`, and `by` whom.
fn role_line(who: String, was: Option<Role>, now: Option<Role>, by: Option<String>) -> String {
    match (now, by) {
        (Some(r), Some(by)) => format!("{by} made {who} {}", a_role(r)),
        (Some(r), None) => format!("{who} is {} now", a_role(r)),
        (None, Some(by)) if by == who => format!("{who} gave up their access"),
        (None, Some(by)) => match was {
            Some(r) => {
                format!("{by} removed {who} ({})", a_role(r).trim_start_matches("a ").trim_start_matches("an "))
            }
            None => format!("{by} removed {who}"),
        },
        (None, None) => format!("{who} no longer has access"),
    }
}

/// A key code made, or used.
fn invite_line(what: &Happened) -> String {
    match what {
        Happened::InviteMade { by, role, seconds, .. } => {
            let can = match role {
                Role::Viewer => "watch only",
                _ => "watch and drive when handed control",
            };
            format!("{} made a key code ({can}, works for {})", name(by), span(*seconds))
        }
        Happened::InviteUsed { by, role, .. } => {
            format!("{} was let in with a key code, as {}", name(by), a_role(*role))
        }
        _ => unreachable!("not a key code's entry: {what:?}"),
    }
}

/// How a key code ended, and who ended it.
fn invite_ended_line(how: &InviteEnd, by: Option<&Person>) -> String {
    match how {
        InviteEnd::Revoked => match by {
            Some(by) => format!("{} revoked an unused key code", name(by)),
            None => "an unused key code was revoked".into(),
        },
        InviteEnd::Expired => "an unused key code expired".into(),
        InviteEnd::Failed => "a key code was revoked after 3 failed joins".into(),
        InviteEnd::SessionEnded => "an unused key code ended with the session".into(),
        InviteEnd::Used { by } => format!("a key code was used by {}", crate::peer_text(by)),
        InviteEnd::Said(why) => format!("a key code ended: {}", crate::peer_text(why)),
        // Never in a history: the reader's own connection, not the invite.
        InviteEnd::Disconnected => "a key code ended".into(),
    }
}

/// A terminal started, ended, lost, removed or kept.
fn terminal_line(what: &Happened) -> String {
    match what {
        Happened::TerminalStarted { address, by, command, .. } => started_line(address, by.as_ref(), command),
        Happened::TerminalEnded { address, code, by, .. } => ended_line(address, *code, by.as_ref()),
        Happened::TerminalLost { address, .. } => format!("{} was lost: its holder stopped", at(address)),
        Happened::TerminalRemoved { address, by, .. } => match by {
            Some(by) => format!("{} removed {}", name(by), at(address)),
            None => format!("{} was removed: the oldest of too many that ended", at(address)),
        },
        Happened::TerminalKept { address, keep, by, .. } => match keep {
            true => format!("{} kept {}", name(by), at(address)),
            false => format!("{} stopped keeping {}", name(by), at(address)),
        },
        _ => unreachable!("not a terminal's entry: {what:?}"),
    }
}

/// A terminal's program ended: by whom, when a person's end did, and its
/// exit code, when it had one.
fn ended_line(address: &str, code: Option<u32>, by: Option<&Person>) -> String {
    match (by, code) {
        (Some(by), Some(code)) => format!("{} ended {} (exit {code})", name(by), at(address)),
        (Some(by), None) => format!("{} ended {}", name(by), at(address)),
        (None, Some(code)) => format!("{} ended (exit {code})", at(address)),
        (None, None) => format!("{} ended by a signal", at(address)),
    }
}

/// Who started a terminal, and with what; or that it came back, kept.
fn started_line(address: &str, by: Option<&Person>, command: &str) -> String {
    let command = crate::peer_text(command);
    match by {
        Some(by) if command.is_empty() => format!("{} started {}", name(by), at(address)),
        Some(by) => format!("{} started {} ({command})", name(by), at(address)),
        None => format!("{} came back as a fresh shell (kept)", at(address)),
    }
}

/// A helper started, typing into a terminal as an agent does, or a
/// terminal moved to a private session.
fn orchestration_line(what: &Happened) -> String {
    match what {
        Happened::HelperStarted { address, parent_address, by, .. } => {
            format!("{} ({}) started helper {}", at(parent_address), name(by), at(address))
        }
        Happened::TypedInto { address, by, from_address, times, .. } => {
            let times = match times {
                0 | 1 => String::new(),
                n => format!(" ({} times)", grouped(*n)),
            };
            match from_address {
                Some(from) => format!("{} ({}) typed into {}{times}", at(from), name(by), at(address)),
                None => format!("{} typed into {} as an agent does{times}", name(by), at(address)),
            }
        }
        Happened::TakenPrivate { address, to, by, .. } => {
            format!("{} moved {} to a private session ({})", name(by), at(address), at(to))
        }
        _ => unreachable!("not an orchestration entry: {what:?}"),
    }
}

/// What the history itself recorded: entries dropped, and the session's end.
fn record_line(what: &Happened) -> String {
    match what {
        Happened::Dropped { entries } => {
            format!(
                "earlier history was dropped ({} {})",
                grouped(*entries),
                if *entries == 1 { "entry" } else { "entries" }
            )
        }
        Happened::TypingDropped { entries } => format!(
            "earlier typing was dropped ({} {})",
            grouped(*entries),
            if *entries == 1 { "entry" } else { "entries" }
        ),
        Happened::SessionEnded => "the session ended".into(),
        _ => unreachable!("not the history's own entry: {what:?}"),
    }
}

/// `n` with its thousands apart: 1,000.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The people an entry names, the one who did it first: whose avatars a
/// line shows.
pub fn people(what: &Happened) -> Vec<&Person> {
    let all: Vec<&Person> = match what {
        Happened::Joined { who, .. } | Happened::Left { who } => vec![who],
        Happened::Role { who, by, .. } => by.iter().chain(std::iter::once(who)).collect(),
        Happened::InviteMade { by, .. }
        | Happened::InviteUsed { by, .. }
        | Happened::TerminalKept { by, .. }
        | Happened::HelperStarted { by, .. }
        | Happened::TypedInto { by, .. }
        | Happened::TakenPrivate { by, .. } => vec![by],
        Happened::InviteEnded { by, .. }
        | Happened::TerminalStarted { by, .. }
        | Happened::TerminalRemoved { by, .. } => by.iter().collect(),
        Happened::Control { moved, .. } => control_people(moved),
        Happened::TerminalEnded { .. }
        | Happened::TerminalLost { .. }
        | Happened::Dropped { .. }
        | Happened::TypingDropped { .. }
        | Happened::SessionEnded => Vec::new(),
    };
    each_once(all)
}

/// Who a move of control names: the one who moved it first, then who
/// drove, then who drives.
fn control_people(moved: &ControlMove) -> Vec<&Person> {
    let by = match &moved.how {
        ControlHow::Handed { by } => Some(by),
        ControlHow::Lowered { by, .. } => by.as_ref(),
        ControlHow::TakenPrivate { by } => Some(by),
        _ => None,
    };
    let first = match &moved.how {
        ControlHow::Took | ControlHow::FirstKey | ControlHow::Attached => moved.to.as_ref(),
        _ => by.or(moved.from.as_ref()),
    };
    first.into_iter().chain(moved.from.as_ref()).chain(moved.to.as_ref()).collect()
}

/// Each person once, by their key (the machine's own socket has none).
fn each_once(mut all: Vec<&Person>) -> Vec<&Person> {
    let mut seen: Vec<(Option<crate::Fingerprint>, bool)> = Vec::new();
    all.retain(|p| {
        let key = (p.fingerprint, p.is_you && p.fingerprint.is_none());
        if seen.contains(&key) {
            return false;
        }
        seen.push(key);
        true
    });
    all
}

/// A time as this machine's clock and time zone show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Local {
    /// The year.
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
    /// 0 (Sunday) to 6.
    pub weekday: u32,
    /// 0 to 23.
    pub hour: u32,
    /// 0 to 59.
    pub minute: u32,
    /// 0 to 59.
    pub second: u32,
}

impl Local {
    /// `ms` (since 1970, UTC) in this machine's time zone.
    pub fn of(ms: u64) -> Local {
        let secs = i64::try_from(ms / 1000).unwrap_or(i64::MAX);
        Local::at(secs, offset_at(secs))
    }

    /// `secs` (since 1970, UTC) at `offset` seconds east of UTC.
    pub fn at(secs: i64, offset: i64) -> Local {
        let t = secs.saturating_add(offset);
        let days = t.div_euclid(86_400);
        let rest = t.rem_euclid(86_400);
        // Days to a civil date (proleptic Gregorian), from 1970-01-01.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        Local {
            year: i32::try_from(year).unwrap_or(i32::MAX),
            month: month as u32,
            day: day as u32,
            weekday: (days + 4).rem_euclid(7) as u32,
            hour: (rest / 3600) as u32,
            minute: (rest % 3600 / 60) as u32,
            second: (rest % 60) as u32,
        }
    }

    /// "14:02".
    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// "2026-11-11 14:02:07".
    pub fn stamp(&self) -> String {
        format!(
            "{}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// "Wednesday 11 November 2026".
    pub fn day_heading(&self) -> String {
        const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        let month = MONTHS.get(self.month.saturating_sub(1) as usize).copied().unwrap_or("");
        format!("{} {} {month} {}", DAYS[self.weekday as usize % 7], self.day, self.year)
    }

    /// Which day it is, for grouping: the same for every time of one day.
    pub fn date(&self) -> (i32, u32, u32) {
        (self.year, self.month, self.day)
    }
}

/// This machine's time zone's offset from UTC at `secs`, in seconds east.
fn offset_at(secs: i64) -> i64 {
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

/// One entry as `yori history` prints it: its time, then its line.
pub fn printed(entry: &HistoryEntry) -> String {
    format!("{}  {}", Local::of(entry.at).stamp(), line(&entry.what))
}

#[cfg(test)]
mod tests;
