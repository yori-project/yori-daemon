//! The holder protocol's legacy, revisions 1 to 9, and Yori's own holder
//! types, each way: what a daemon of this build sends a holder of 0.1.1 or
//! older, and what it reads from one.

use crate::holder as own;
use crate::legacy::holder::{
    FromHolder, GENERATION, Held, Hello, Limits, ProcessCap, REVISION, Started, TerminalLimits, ToHolder,
};

impl Hello {
    /// A daemon's hello in legacy, at 0.1.1's generation and its newest
    /// revision, 9, which this build speaks. `version` is the daemon's as
    /// legacy says it, its release and its commit (`0.1.2+a1b2c3d`), where
    /// `hello` says the release alone.
    pub fn from_daemon(hello: &own::Hello, version: &str) -> Hello {
        Hello {
            generation: GENERATION,
            revision: REVISION,
            version: version.into(),
            build: hello.build.clone(),
            pid: hello.pid,
            instance: hello.instance,
        }
    }
}

impl From<Hello> for own::Hello {
    /// A holder's hello in legacy as Yori's own: its version is its
    /// release, and it lists no capability (its revision says what it can
    /// do).
    fn from(h: Hello) -> own::Hello {
        own::Hello { release: h.version, build: h.build, pid: h.pid, instance: h.instance, capabilities: Vec::new() }
    }
}

impl TryFrom<own::ToHolder> for ToHolder {
    type Error = anyhow::Error;

    fn try_from(msg: own::ToHolder) -> anyhow::Result<ToHolder> {
        Ok(match msg {
            own::ToHolder::SpawnChecked { .. }
            | own::ToHolder::CheckedPaste(_)
            | own::ToHolder::CancelCheckedPaste { .. } => {
                anyhow::bail!("legacy holders cannot perform a checked launch or paste")
            }
            own::ToHolder::Spawn { id, name, command, argv, cwd, env, cols, rows } => {
                ToHolder::Spawn { id, name, command, argv, cwd, env, cols, rows }
            }
            own::ToHolder::Exec { id, argv, cwd, env, stdin } => ToHolder::Exec { id, argv, cwd, env, stdin },
            own::ToHolder::EndInput { id } => ToHolder::EndInput { id },
            own::ToHolder::Retire => ToHolder::Retire,
            other => legacy_terminal_message(other),
        })
    }
}

fn legacy_terminal_message(msg: own::ToHolder) -> ToHolder {
    match msg {
        own::ToHolder::Input { id, bytes } => ToHolder::Input { id, bytes },
        own::ToHolder::Resize { id, cols, rows } => ToHolder::Resize { id, cols, rows },
        own::ToHolder::Kill { id } => ToHolder::Kill { id },
        own::ToHolder::Watch { id, from } => ToHolder::Watch { id, from },
        own::ToHolder::Forget { id } => ToHolder::Forget { id },
        own::ToHolder::Nudge { id } => ToHolder::Nudge { id },
        own::ToHolder::Release { id } => ToHolder::Release { id },
        _ => unreachable!("non-terminal message handled by `TryFrom`"),
    }
}

impl FromHolder {
    /// It as Yori's own, all of a revision's ways of saying a start as
    /// one. `None` for `StartedFolders`, which is read only right after
    /// the terminal list ([`Held::own_with_folder`]).
    pub fn into_own(self) -> Option<own::FromHolder> {
        // One match, a line a case over flat enums: it reads clearest, and the compiler checks no case is missed.
        Some(match self {
            FromHolder::Terminals(held) => {
                let held = held.into_iter().map(|h| h.own_with_folder(None)).collect();
                own::FromHolder::Terminals { held, more: false }
            }
            FromHolder::Busy => own::FromHolder::Busy,
            FromHolder::Spawned { id, pid } => own_started(Started { id, pid, started: None, cgroup: None }, None),
            FromHolder::SpawnFailed { id, reason } => own::FromHolder::SpawnFailed { id, reason },
            FromHolder::Output { id, at, bytes } => own::FromHolder::Output { id, at, bytes },
            FromHolder::Exited { id, code } => own::FromHolder::Exited { id, code },
            FromHolder::Limits(limits) => own::FromHolder::Limits(limits.into()),
            FromHolder::Started(started) => own_started(started, None),
            FromHolder::ExecOutput { id, stderr, bytes } => own::FromHolder::ExecOutput { id, stderr, bytes },
            FromHolder::ExecEnded { id, code, signal, stdout_cut, stderr_cut } => {
                own::FromHolder::ExecEnded { id, code, signal, stdout_cut, stderr_cut }
            }
            FromHolder::Wrote { id, bytes } => own::FromHolder::Wrote { id, bytes },
            FromHolder::Program { id, program } => own::FromHolder::Program { id, program: program.map(Into::into) },
            FromHolder::Folder { id, folder } => own::FromHolder::Folder { id, folder },
            FromHolder::StartedIn { started, folder } => own_started(started, folder),
            FromHolder::StartedFolders(_) => return None,
        })
    }
}

/// A start as Yori's own, with the folder its program started in.
fn own_started(started: Started, folder: Option<String>) -> own::FromHolder {
    own::FromHolder::Started { started: started.into(), folder }
}

impl Held {
    /// It as Yori's own, with the folder its program started in, as the
    /// holder's `StartedFolders` said it (revision 9; `None` before).
    pub fn own_with_folder(self, started_in: Option<String>) -> own::Held {
        own::Held {
            id: self.id,
            name: self.name,
            command: self.command,
            pid: self.pid,
            cols: self.cols,
            rows: self.rows,
            start: self.start,
            end: self.end,
            exited: self.exited,
            started_in,
            token: None,
        }
    }
}

impl From<Started> for own::Started {
    fn from(s: Started) -> own::Started {
        own::Started { id: s.id, pid: s.pid, started: s.started, cgroup: s.cgroup.map(std::path::PathBuf::from) }
    }
}

impl From<Limits> for own::Limits {
    fn from(l: Limits) -> own::Limits {
        own::Limits { cap: l.cap.into(), terminals: l.terminals.into_iter().map(Into::into).collect() }
    }
}

impl From<TerminalLimits> for own::TerminalLimits {
    fn from(t: TerminalLimits) -> own::TerminalLimits {
        own::TerminalLimits { id: t.id, cap: t.cap.into(), hit: t.hit }
    }
}

impl From<ProcessCap> for own::ProcessCap {
    fn from(cap: ProcessCap) -> own::ProcessCap {
        match cap {
            ProcessCap::Cgroup { max } => own::ProcessCap::Cgroup { max },
            ProcessCap::Rlimit { max, why } => own::ProcessCap::Rlimit { max, why },
            ProcessCap::None { why } => own::ProcessCap::None { why },
        }
    }
}

impl From<crate::legacy::Program> for crate::Program {
    fn from(p: crate::legacy::Program) -> crate::Program {
        crate::Program { name: p.name, script: p.script }
    }
}
