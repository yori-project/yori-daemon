//! `yori holders`: which holders keep the terminals running, the files
//! the daemon left as they are or set aside, and the limits each terminal
//! runs under.

use super::Running;
use super::restarted::ended;
use crate::home;
use crate::ls::count;
use anyhow::Result;
use yori_client::files_not_read_lines;
use yori_proto::{DaemonStatus, LimitsStatus, MemoryGuard, ProcessCap};

pub async fn holders(target: &crate::machines::Target, dials: &yori_client::Dials) -> Result<()> {
    let mut running = match target {
        crate::machines::Target::On(_) => Running::of(target.connect(dials).await?),
        crate::machines::Target::Here => {
            let Some(stream) = home::existing_daemon().await else {
                println!("no daemon running");
                return Ok(());
            };
            Running::connect(stream, "this build").await?
        }
    };
    let (s, l) = running.status().await?;
    for line in holders_lines(&s).into_iter().chain(files_not_read_lines(&s.files_not_read())) {
        println!("{line}");
    }
    print_terminal_notes(&s);
    for line in limits(&l) {
        println!("{line}");
    }
    Ok(())
}

/// `yori holders`'s daemon line and a line for each holder.
pub(super) fn holders_lines(s: &DaemonStatus) -> Vec<String> {
    let mut lines = vec![format!("daemon {} (pid {})", s.build, s.pid)];
    if !s.holders.iter().any(|h| h.current) {
        lines.push(format!("current holder: none yet (build {} starts with the next terminal)", s.build.build));
    }
    for h in &s.holders {
        let pid = h.pid.map_or_else(|| "?".to_string(), |p| p.to_string());
        let what = match (&h.problem, h.current) {
            (Some(why), _) => format!("{}; {why}", count(h.terminals as usize, "terminal")),
            (None, true) => format!("current, {}", count(h.terminals as usize, "terminal")),
            (None, false) => format!("draining, {}", count(h.terminals as usize, "terminal")),
        };
        lines.push(format!("holder {} (build {})\tpid {pid}\t{what}", h.version, h.build));
    }
    lines
}

/// What `yori holders` says of terminals: those whose screen is
/// approximate or whose holder isn't answering, and those lost or ended.
fn print_terminal_notes(s: &DaemonStatus) {
    for t in &s.terminals {
        if let Some(why) = &t.approximate {
            println!("terminal {}: screen approximate ({why}); older lines may be missing", t.name);
        }
        if t.unreachable {
            println!(
                "terminal {}: unreachable (its holder isn't answering; the daemon keeps trying to reach it)",
                t.name
            );
        }
    }
    if !s.lost.is_empty() {
        println!("lost since the daemon started: {}", s.lost.join(", "));
    }
    if !s.ended.is_empty() {
        let list: Vec<String> = s.ended.iter().map(ended).collect();
        println!("ended while no daemon was running: {}", list.join(", "));
    }
}

/// The limits lines of `yori holders`: never a silent "none".
fn limits(l: &LimitsStatus) -> Vec<String> {
    let mut lines = vec![memory(&l.memory)];
    for h in &l.holders {
        let pid = h.pid.map_or_else(|| "?".to_string(), |p| p.to_string());
        let what = match &h.cap {
            Some(c) => format!("each new terminal {}", cap(c)),
            None => "limits unknown (an older holder, or one that isn't answering, doesn't say)".into(),
        };
        lines.push(format!("holder pid {pid} (build {}): {what}", h.build));
    }
    for t in &l.terminals {
        let what = match &t.cap {
            Some(c) => cap(c),
            None => "limits unknown (its holder doesn't say)".into(),
        };
        let hit = if t.hit { "; hit its process cap: starting more processes in it failed" } else { "" };
        lines.push(format!("terminal {}: {what}{hit}", t.name));
    }
    lines
}

/// The memory guard line of `yori holders`.
fn memory(m: &MemoryGuard) -> String {
    match m {
        MemoryGuard::Slice { slice, max, ram } if *ram > 0 => format!(
            "memory guard: everything in {slice} at most {} ({}% of this machine's {})",
            yori_daemon::bytes(*max),
            (max * 100 + ram / 2) / ram,
            yori_daemon::bytes(*ram)
        ),
        MemoryGuard::Slice { slice, max, .. } => {
            format!("memory guard: everything in {slice} at most {}", yori_daemon::bytes(*max))
        }
        MemoryGuard::None { why } => format!("no memory guard ({why})"),
    }
}

/// `at most 4096 processes, in its own cgroup`.
fn cap(cap: &ProcessCap) -> String {
    match cap {
        ProcessCap::Cgroup { max } => format!("at most {max} processes and threads, in its own cgroup"),
        ProcessCap::Rlimit { max, why } => {
            format!("at most {max} processes per user, not per terminal (RLIMIT_NPROC; no cgroup: {why})")
        }
        ProcessCap::None { why } => format!("no process cap: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_with_no_cap_says_why() {
        let why = "you already run 4000 processes and threads (a per-user cap of 4096 would block you)";
        assert_eq!(
            cap(&ProcessCap::None { why: why.into() }),
            "no process cap: you already run 4000 processes and threads (a per-user cap of 4096 would block you)"
        );
    }
}
