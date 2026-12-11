//! The daemon's status, each way: its build (its release, hash and how it
//! was made, without legacy's numbers), holders, terminals, limits, and the
//! files it left alone or set aside, which it also tells by itself
//! (`FilesNotRead`).

use super::areas::{Area, Taken};
use super::checked::required;
use super::first::{build_of, wire_build};
use crate::utf8_bytes::maybe_text_of_bytes;
use crate::wire::yori::client::m1 as wire;
use crate::{
    ClientMsg, DaemonStatus, EndedTerminal, FileLeftAlone, FileSetAside, FilesNotRead, HolderInfo, HolderLimits,
    LeftAlone, LimitsStatus, MemoryGuard, ProcessCap, ServerMsg, TerminalLimit, TerminalStatus,
};
use anyhow::Result;
use wire::file_left_alone::Why;
use wire::from_daemon::Message as FromDaemon;
use wire::memory_guard::Guard;
use wire::process_cap::Cap;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries { requests: &["Status"], to_clients: &["Status", "FilesNotRead"] },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::Status(_) => Taken::Mine(Ok(ClientMsg::Status { id })),
        other => Taken::Not(other),
    }
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    matches!(msg, ClientMsg::Status { .. }).then_some(ToDaemon::Status(wire::Status {}))
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    match case {
        FromDaemon::Status(s) => {
            Taken::Mine(status_of(s).map(|(status, limits)| ServerMsg::Status { id, status, limits }))
        }
        FromDaemon::FilesNotRead(f) => Taken::Mine(files_not_read_of(f).map(ServerMsg::FilesNotRead)),
        other => Taken::Not(other),
    }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    match msg {
        ServerMsg::Status { status, limits, .. } => Some(FromDaemon::Status(wire_status(status, limits))),
        ServerMsg::FilesNotRead(files) => Some(FromDaemon::FilesNotRead(wire::FilesNotRead {
            left_alone: files.left_alone.iter().map(wire_left_alone).collect(),
            set_aside: files.set_aside.iter().map(wire_set_aside).collect(),
        })),
        _ => None,
    }
}

fn files_not_read_of(f: wire::FilesNotRead) -> Result<FilesNotRead> {
    Ok(FilesNotRead {
        left_alone: f.left_alone.into_iter().map(left_alone_of).collect::<Result<_>>()?,
        set_aside: f.set_aside.into_iter().map(set_aside_of).collect::<Result<_>>()?,
    })
}

fn status_of(s: wire::DaemonStatus) -> Result<(DaemonStatus, LimitsStatus)> {
    let status = DaemonStatus {
        build: build_of(required("the daemon's build", s.build)?),
        pid: s.pid,
        holders: s.holders.into_iter().map(holder_of).collect(),
        terminals: s.terminals.into_iter().map(terminal_of).collect(),
        lost: s.lost,
        ended: s.ended.into_iter().map(|e| EndedTerminal { name: e.name, code: e.code }).collect(),
        left_alone: s.left_alone.into_iter().map(left_alone_of).collect::<Result<_>>()?,
        set_aside: s.set_aside.into_iter().map(set_aside_of).collect::<Result<_>>()?,
    };
    Ok((status, limits_of(required("the daemon's limits", s.limits)?)?))
}

fn set_aside_of(f: wire::FileSetAside) -> Result<FileSetAside> {
    Ok(FileSetAside { kind: f.kind, copy: maybe_text_of_bytes("the path of the file's copy", f.copy)? })
}

fn holder_of(h: wire::Holder) -> HolderInfo {
    HolderInfo {
        build: h.build,
        version: h.version,
        generation: 0,
        revision: 0,
        pid: h.pid,
        terminals: h.terminals,
        current: h.current,
        problem: h.problem,
    }
}

fn terminal_of(t: wire::TerminalStatus) -> TerminalStatus {
    TerminalStatus { name: t.name, holder: t.holder, approximate: t.approximate, unreachable: t.unreachable }
}

fn left_alone_of(f: wire::FileLeftAlone) -> Result<FileLeftAlone> {
    let why = match required(&format!("why the {} file was left alone", f.kind), f.why)? {
        Why::NewerMajor(major) => LeftAlone::NewerMajor(major),
        Why::Lacks(lacks) => LeftAlone::Lacks(lacks.features),
    };
    Ok(FileLeftAlone { kind: f.kind, why })
}

fn limits_of(l: wire::Limits) -> Result<LimitsStatus> {
    let memory = match required("the memory guard", l.memory.and_then(|m| m.guard))? {
        Guard::Slice(s) => MemoryGuard::Slice { slice: s.slice, max: s.max, ram: s.ram },
        Guard::None(why) => MemoryGuard::None { why },
    };
    let holders = l
        .holders
        .into_iter()
        .map(|h| Ok(HolderLimits { build: h.build, pid: h.pid, cap: h.cap.map(cap_of).transpose()? }))
        .collect::<Result<_>>()?;
    let terminals = l
        .terminals
        .into_iter()
        .map(|t| Ok(TerminalLimit { name: t.name, cap: t.cap.map(cap_of).transpose()?, hit: t.hit }))
        .collect::<Result<_>>()?;
    Ok(LimitsStatus { memory, holders, terminals })
}

fn cap_of(cap: wire::ProcessCap) -> Result<ProcessCap> {
    Ok(match required("the process cap", cap.cap)? {
        Cap::Cgroup(max) => ProcessCap::Cgroup { max },
        Cap::Rlimit(r) => ProcessCap::Rlimit { max: r.max, why: r.why },
        Cap::None(why) => ProcessCap::None { why },
    })
}

fn wire_status(s: &DaemonStatus, l: &LimitsStatus) -> wire::DaemonStatus {
    wire::DaemonStatus {
        build: Some(wire_build(&s.build)),
        pid: s.pid,
        holders: s.holders.iter().map(wire_holder).collect(),
        terminals: s.terminals.iter().map(wire_terminal).collect(),
        lost: s.lost.clone(),
        ended: s.ended.iter().map(|e| wire::EndedTerminal { name: e.name.clone(), code: e.code }).collect(),
        limits: Some(wire_limits(l)),
        left_alone: s.left_alone.iter().map(wire_left_alone).collect(),
        set_aside: s.set_aside.iter().map(wire_set_aside).collect(),
    }
}

fn wire_set_aside(f: &FileSetAside) -> wire::FileSetAside {
    wire::FileSetAside { kind: f.kind.clone(), copy: f.copy.clone().map(String::into_bytes) }
}

fn wire_holder(h: &HolderInfo) -> wire::Holder {
    wire::Holder {
        build: h.build.clone(),
        version: h.version.clone(),
        pid: h.pid,
        terminals: h.terminals,
        current: h.current,
        problem: h.problem.clone(),
    }
}

fn wire_terminal(t: &TerminalStatus) -> wire::TerminalStatus {
    wire::TerminalStatus {
        name: t.name.clone(),
        holder: t.holder.clone(),
        approximate: t.approximate.clone(),
        unreachable: t.unreachable,
    }
}

fn wire_left_alone(f: &FileLeftAlone) -> wire::FileLeftAlone {
    let why = match &f.why {
        LeftAlone::NewerMajor(major) => Why::NewerMajor(*major),
        LeftAlone::Lacks(features) => Why::Lacks(wire::file_left_alone::Features { features: features.clone() }),
    };
    wire::FileLeftAlone { kind: f.kind.clone(), why: Some(why) }
}

fn wire_limits(l: &LimitsStatus) -> wire::Limits {
    let guard = match &l.memory {
        MemoryGuard::Slice { slice, max, ram } => {
            Guard::Slice(wire::memory_guard::Slice { slice: slice.clone(), max: *max, ram: *ram })
        }
        MemoryGuard::None { why } => Guard::None(why.clone()),
    };
    wire::Limits {
        memory: Some(wire::MemoryGuard { guard: Some(guard) }),
        holders: l
            .holders
            .iter()
            .map(|h| wire::HolderLimits { build: h.build.clone(), pid: h.pid, cap: h.cap.as_ref().map(wire_cap) })
            .collect(),
        terminals: l
            .terminals
            .iter()
            .map(|t| wire::TerminalLimit { name: t.name.clone(), cap: t.cap.as_ref().map(wire_cap), hit: t.hit })
            .collect(),
    }
}

fn wire_cap(cap: &ProcessCap) -> wire::ProcessCap {
    let cap = match cap {
        ProcessCap::Cgroup { max } => Cap::Cgroup(*max),
        ProcessCap::Rlimit { max, why } => Cap::Rlimit(wire::process_cap::Rlimit { max: *max, why: why.clone() }),
        ProcessCap::None { why } => Cap::None(why.clone()),
    };
    wire::ProcessCap { cap: Some(cap) }
}
