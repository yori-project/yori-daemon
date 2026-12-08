//! `story.md`: a run told in plain English, for a person or an agent who
//! doesn't want to read the Rust.

use crate::client::secs;
use crate::transcript::{ClientKind, StepResult, Transcript};
use crate::{Mode, Role};
use std::fmt::Write as _;
use std::time::{Duration, SystemTime};

/// The story of a run that `passed` (or failed with `failure`) in `took`.
pub(crate) fn write(t: &Transcript, failure: Option<&str>, took: Duration) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", t.title);
    match failure {
        None => {
            let _ = writeln!(out, "**Passed** in {}.\n", secs(round(took)));
        }
        Some(_) => {
            let _ = writeln!(out, "**Failed** after {}.\n", secs(round(took)));
        }
    }

    if !t.programs.is_empty() {
        let programs: Vec<String> = t.programs.iter().map(|p| format!("{} ({})", p.version, p.from)).collect();
        let _ = writeln!(out, "Programs: {}.", programs.join(", "));
    }
    if !t.machines.is_empty() {
        let machines: Vec<String> = t
            .machines
            .iter()
            .map(|m| match m.mode {
                Mode::Process => format!("{} (yori daemon)", m.name),
                Mode::Added(kind) => format!("{} ({kind} daemon)", m.name),
            })
            .collect();
        let _ = writeln!(out, "Machines: {}.", machines.join(", "));
        for m in &t.machines {
            if let Some(bin) = &m.binary {
                let when = m.binary_modified.map_or_else(|| "unknown".to_string(), utc);
                let _ = writeln!(out, "{} runs `{}` (modified {when}).", m.name, bin.display());
            }
        }
    }
    if !t.people.is_empty() {
        let people: Vec<String> = t
            .people
            .iter()
            .map(|p| match p.client {
                ClientKind::Protocol => format!("{} ({} on {})", p.name, role_word(p.role), p.machine),
                ClientKind::Cli => {
                    format!("{} ({} on {}, at the yori command line)", p.name, role_word(p.role), p.machine)
                }
                ClientKind::App => format!("{} ({} on {}, in the app)", p.name, role_word(p.role), p.machine),
            })
            .collect();
        let _ = writeln!(out, "People: {}.", people.join(", "));
    }
    // The network, once the run had a link: its seed, so a run's loss and
    // jitter can be had again, and what each way did.
    if !t.net.links.is_empty() {
        let seed = t.net.seed;
        let _ = writeln!(out, "Network: seed {seed} (`YORI_SCENARIO_SEED={seed}` runs with it again).");
        for l in &t.net.links {
            for s in 0..2 {
                let _ = writeln!(out, "{} to {}: {}.", l.ends[s], l.ends[1 - s], l.ways[s]);
            }
        }
    }
    out.push('\n');

    for (i, s) in t.steps.iter().enumerate() {
        let n = i + 1;
        let took = s.took.map(|d| secs(round(d))).unwrap_or_default();
        match &s.result {
            StepResult::Passed => {
                let _ = writeln!(out, "{n}. {} {}. ({took})", s.who, s.what);
            }
            StepResult::Running => {
                let _ = writeln!(out, "{n}. {} {}. **Still waiting when the run stopped.**", s.who, s.what);
            }
            StepResult::Failed(why) => {
                let _ = writeln!(out, "{n}. {} {}. **FAILED** ({took}):\n", s.who, s.what);
                let _ = writeln!(out, "   ```text");
                for line in why.lines() {
                    let _ = writeln!(out, "   {line}");
                }
                let _ = writeln!(out, "   ```");
            }
        }
    }

    // A failure that isn't any step's (the scenario's own timeout, a
    // panic, cleanup) is told at the end.
    if let Some(why) = failure
        && !t.steps.iter().any(|s| matches!(&s.result, StepResult::Failed(w) if why.contains(w.as_str())))
    {
        let _ = writeln!(out, "\n**The run failed:**\n\n```text\n{why}\n```");
    }
    out
}

pub(crate) fn role_word(r: Role) -> &'static str {
    match r {
        Role::Viewer => "viewer",
        Role::Editor => "editor",
        Role::Owner => "owner",
    }
}

/// `2026-11-03 10:02:11 UTC`.
fn utc(t: SystemTime) -> String {
    let Ok(since) = t.duration_since(SystemTime::UNIX_EPOCH) else { return "before 1970".into() };
    let secs = since.as_secs();
    let (days, rest) = (secs / 86_400, secs % 86_400);
    let (y, m, d) = civil(days as i64);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// The calendar date `days` after 1970-01-01 (proleptic Gregorian).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Stories are read by people: hundredths of a second are plenty.
fn round(d: Duration) -> Duration {
    Duration::from_millis((d.as_millis() as u64).div_ceil(10) * 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_utc_dates() {
        assert_eq!(utc(SystemTime::UNIX_EPOCH), "1970-01-01 00:00:00 UTC");
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_793_700_131);
        assert_eq!(utc(t), "2026-11-03 10:02:11 UTC");
        assert_eq!(civil(11_016), (2000, 2, 29));
    }
}
