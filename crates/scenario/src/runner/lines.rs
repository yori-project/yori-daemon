//! The lines the runner prints: one per run and a summary for people, the same
//! as JSON lines, the scenario list, and the flag for a `fast` run over its
//! budget.

use super::{FAST_BUDGET, Summary, Tally};
use crate::{Outcome, Scenario};
use std::fmt::Write as _;

/// Whether this run of a `fast` scenario took [`FAST_BUDGET`] or longer.
pub fn over_fast_budget(o: &Outcome, tally: &Tally) -> bool {
    tally.fast && o.took >= FAST_BUDGET
}

/// The line for stderr when a run of a `fast` scenario went over
/// [`FAST_BUDGET`]; `None` when it didn't.
pub fn fast_budget_line(o: &Outcome, tally: &Tally) -> Option<String> {
    over_fast_budget(o, tally).then(|| {
        let mut line = format!(
            "SLOW {} {} took {:.2} s, over the {} s budget for a fast scenario",
            o.id,
            o.name,
            o.took.as_secs_f64(),
            FAST_BUDGET.as_secs()
        );
        if tally.planned > 1 {
            let _ = write!(line, " (run {} of {})", tally.runs, tally.planned);
        }
        line
    })
}

/// One run as one line of JSON:
/// `{id, name, passed, seconds, failure?, report_dir?, over_fast_budget?}`.
pub fn json_line(o: &Outcome, tally: &Tally) -> String {
    let mut line = format!(
        "{{\"id\":{},\"name\":{},\"passed\":{},\"seconds\":{:.3}",
        json_string(o.id),
        json_string(o.name),
        o.passed,
        o.took.as_secs_f64()
    );
    if let Some(why) = &o.failure {
        let _ = write!(line, ",\"failure\":{}", json_string(why));
    }
    if let Some(dir) = &o.report_dir {
        let _ = write!(line, ",\"report_dir\":{}", json_string(&dir.to_string_lossy()));
    }
    if let Some(what) = &o.pending {
        let _ = write!(line, ",\"pending\":{}", json_string(what));
    }
    if let Some(why) = &o.skipped {
        let _ = write!(line, ",\"skipped\":{}", json_string(why));
    }
    if over_fast_budget(o, tally) {
        line.push_str(",\"over_fast_budget\":true");
    }
    line.push('}');
    line
}

/// One scenario for `list --json`: `{id, name, tags, story}`.
pub fn list_json_line(s: &Scenario) -> String {
    let tags: Vec<String> = s.tags.iter().map(|t| json_string(t)).collect();
    format!(
        "{{\"id\":{},\"name\":{},\"tags\":[{}],\"story\":{}}}",
        json_string(s.id),
        json_string(s.name),
        tags.join(","),
        json_string(s.story)
    )
}

/// The scenarios for `list`, one line each: id, name (two client kinds
/// can share an id), tags and story, in columns.
pub fn list_lines(scenarios: &[&Scenario]) -> Vec<String> {
    let name_width = scenarios.iter().map(|s| s.name.len()).max().unwrap_or(0);
    let tags: Vec<String> = scenarios.iter().map(|s| s.tags.join(",")).collect();
    let tags_width = tags.iter().map(String::len).max().unwrap_or(0);
    scenarios
        .iter()
        .zip(&tags)
        .map(|(s, t)| format!("{}  {:<name_width$}  {t:<tags_width$}  {}", s.id, s.name, s.story))
        .collect()
}

/// One run for people: verdict, id, name and time, then why it failed and
/// where its folder is: a failure's report always, a pass's story only
/// when the command is a `single` run (one run of one scenario), so `--repeat
/// 20 --all` isn't a folder line per pass. The JSON line always has the folder.
/// Several planned runs add which run this was.
/// Control characters from what programs printed are shown escaped.
pub fn human_line(o: &Outcome, tally: &Tally, single: bool) -> String {
    let verdict = match (o.passed, &o.pending, &o.skipped) {
        (_, Some(_), _) => "PEND",
        (_, None, Some(_)) => "SKIP",
        (true, None, None) => "PASS",
        (false, None, None) => "FAIL",
    };
    let mut line = format!("{verdict} {} {} ({:.2} s)", o.id, o.name, o.took.as_secs_f64());
    if tally.planned > 1 {
        let _ = write!(line, " run {} of {}", tally.runs, tally.planned);
    }
    if let Some(what) = &o.pending {
        let _ = write!(line, "\n    waits for {what}");
    }
    if let Some(why) = &o.skipped {
        let _ = write!(line, "\n    skipped: {why}");
    }
    if let Some(why) = &o.failure {
        for l in why.lines() {
            let _ = write!(line, "\n    {}", printable(l));
        }
    }
    match &o.report_dir {
        Some(dir) if !o.passed => {
            let _ = write!(line, "\n  report: {}", dir.display());
        }
        Some(dir) if single => {
            let _ = write!(line, "\n  folder: {}", dir.display());
        }
        _ => {}
    }
    line
}

/// Whether a command runs `scenarios` (every variant counts) `repeat`
/// times each makes a single run: one run of one scenario.
pub fn is_single_run(scenarios: usize, repeat: usize) -> bool {
    scenarios == 1 && repeat == 1
}

/// The end of a command: pass counts per scenario when it ran more than
/// once or something failed, then the totals, and how many runs of `fast`
/// scenarios went over [`FAST_BUDGET`] if any did.
pub fn human_summary(s: &Summary) -> String {
    let mut out = String::new();
    let repeated = s.tallies.iter().any(|t| t.planned > 1);
    if repeated || !s.all_passed() {
        for t in &s.tallies {
            let mark = if t.passed + t.pending + t.skipped == t.runs && t.runs == t.planned { "  " } else { "! " };
            if t.pending > 0 {
                let _ = writeln!(out, "{mark}{} {}: {} of {} pending", t.id, t.name, t.pending, t.runs);
            } else if t.skipped > 0 {
                let _ = writeln!(out, "{mark}{} {}: {} of {} skipped", t.id, t.name, t.skipped, t.runs);
            } else {
                let _ = writeln!(out, "{mark}{} {}: {} of {} passed", t.id, t.name, t.passed, t.runs);
            }
        }
    }
    let failed = s.failed();
    let jobs = if s.jobs == 1 { "1 job".to_string() } else { format!("{} jobs", s.jobs) };
    let mut pending = if s.pending() > 0 { format!(", {} pending", s.pending()) } else { String::new() };
    if s.skipped() > 0 {
        let _ = write!(pending, ", {} skipped", s.skipped());
    }
    let _ = write!(
        out,
        "{} {}: {} passed, {failed} failed{pending}, in {:.1} s ({jobs})",
        s.runs(),
        if s.runs() == 1 { "run" } else { "runs" },
        s.passed(),
        s.took.as_secs_f64()
    );
    if s.runs() < s.planned {
        let _ = write!(out, "; {} of {} planned runs didn't happen", s.planned - s.runs(), s.planned);
    }
    // Said here too: the SLOW lines go to stderr, the totals may not.
    if s.over_fast_budget > 0 {
        let runs = if s.over_fast_budget == 1 { "run" } else { "runs" };
        let _ = write!(out, "; {} {runs} over the fast budget ({} s)", s.over_fast_budget, FAST_BUDGET.as_secs());
    }
    out
}

/// Text for a terminal: control characters other than newline and tab
/// escaped, so a program's output can't move the cursor or clear the
/// screen of whoever reads the runner.
fn printable(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() && c != '\n' && c != '\t' {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// A JSON string literal: quotes, backslashes and control characters escaped.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
