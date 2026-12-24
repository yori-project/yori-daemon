//! What a holder sends its daemon, each way between Yori's own
//! [`FromHolder`] and its envelope.

use super::{Received, cols, rows};
use crate::holder::{FromHolder, Held, Limits, MAX_FRAME, ProcessCap, Started, TerminalLimits};
use crate::path_bytes::{bytes_of_path, path_of_bytes};
use crate::utf8_bytes::{maybe_text_of_bytes, said};
use crate::wire::yori::holder::m1 as wire;
use anyhow::{Context as _, Result, bail};
use prost::Message as _;
use wire::from_holder::Message;
use wire::process_cap::Cap;

/// `msg` as its frame's body.
pub fn encode_from_holder(msg: FromHolder) -> Vec<u8> {
    wire::FromHolder { message: Some(message(msg)) }.encode_to_vec()
}

/// What a holder's frame after its hello holds. Bytes that aren't an
/// envelope, and a second hello, are errors.
pub fn decode_from_holder(frame: &[u8]) -> Result<Received<FromHolder>> {
    let envelope = wire::FromHolder::decode(frame).context("decoding a message from the holder")?;
    let Some(message) = envelope.message else { return Ok(Received::Unknown) };
    if matches!(message, Message::Hello(_)) {
        bail!("the holder said hello again");
    }
    Ok(match own(message) {
        Ok(msg) => Received::Message(msg),
        Err(why) => Received::Refused(why),
    })
}

/// The most bytes of a piece's frame that aren't its terminals: the
/// envelope's case's key and length, and `more`, take fewer.
const ENVELOPE_BYTES: usize = 16;

/// `held`, a holder's list of terminals, in as few pieces as keep each
/// one's frame within [`MAX_FRAME`], in order, each but the last saying
/// `more`; an empty list is one piece. A terminal too big for a frame of
/// its own is a piece alone, and the frame is refused where it is said.
pub fn pieces(held: Vec<Held>) -> Vec<FromHolder> {
    let room = MAX_FRAME - ENVELOPE_BYTES;
    let mut pieces = Vec::new();
    let mut piece = Vec::new();
    let mut size = 0;
    for h in held {
        let len = prost::encoding::message::encoded_len(1, &wire_held(h.clone()));
        if !piece.is_empty() && size + len > room {
            pieces.push(FromHolder::Terminals { held: std::mem::take(&mut piece), more: true });
            size = 0;
        }
        size += len;
        piece.push(h);
    }
    pieces.push(FromHolder::Terminals { held: piece, more: false });
    pieces
}

/// `msg` as its envelope's case.
fn message(msg: FromHolder) -> Message {
    match msg {
        FromHolder::Terminals { held, more } => {
            Message::Terminals(wire::Terminals { terminals: wire_list(held), more })
        }
        FromHolder::Busy => Message::Busy(wire::Busy {}),
        FromHolder::Started { started, folder } => Message::Started(wire_started(started, folder)),
        FromHolder::SpawnFailed { id, reason } => Message::SpawnFailed(wire::SpawnFailed { id, reason }),
        FromHolder::Limits(limits) => Message::Limits(wire_limits(limits)),
        FromHolder::ExecOutput { id, stderr, bytes } => Message::ExecOutput(wire::ExecOutput { id, stderr, bytes }),
        FromHolder::ExecEnded { id, code, signal, stdout_cut, stderr_cut } => {
            Message::ExecEnded(wire::ExecEnded { id, code, signal, stdout_cut, stderr_cut })
        }
        terminal => message_terminal(terminal),
    }
}

fn message_terminal(msg: FromHolder) -> Message {
    match msg {
        FromHolder::CheckedPasted { request, result } => {
            Message::CheckedPasted(super::checked::pasted_to(request, result))
        }
        FromHolder::Output { id, at, bytes } => Message::Output(wire::Output { id, at, bytes }),
        FromHolder::Exited { id, code } => Message::Exited(wire::Exited { id, code }),
        FromHolder::Wrote { id, bytes } => Message::Wrote(wire::Wrote { id, bytes }),
        FromHolder::Program { id, program } => Message::Program(wire_program(id, program)),
        FromHolder::Folder { id, folder } => {
            Message::Folder(wire::Folder { id, folder: folder.map(String::into_bytes) })
        }
        FromHolder::InputMode { id, mode } => {
            Message::InputMode(wire::TerminalInputMode { id, mode: wire_input_mode(mode).into() })
        }
        _ => unreachable!("handled by message()"),
    }
}

fn wire_input_mode(mode: crate::InputMode) -> wire::InputMode {
    match mode {
        crate::InputMode::Raw => wire::InputMode::Raw,
        crate::InputMode::LineEcho => wire::InputMode::LineEcho,
        crate::InputMode::NoEcho => wire::InputMode::NoEcho,
    }
}

fn own_input_mode(mode: i32) -> crate::InputMode {
    match wire::InputMode::try_from(mode) {
        Ok(wire::InputMode::LineEcho) => crate::InputMode::LineEcho,
        Ok(wire::InputMode::NoEcho) => crate::InputMode::NoEcho,
        Ok(wire::InputMode::Raw | wire::InputMode::Unspecified) | Err(_) => crate::InputMode::Raw,
    }
}

fn wire_list(held: Vec<Held>) -> Vec<wire::Held> {
    held.into_iter().map(wire_held).collect()
}

fn wire_started(started: Started, folder: Option<String>) -> wire::Started {
    wire::Started {
        id: started.id,
        pid: started.pid,
        started: started.started,
        cgroup: started.cgroup.as_deref().map(bytes_of_path),
        folder: folder.map(String::into_bytes),
    }
}

fn wire_program(id: u64, program: Option<crate::Program>) -> wire::Program {
    wire::Program { id, program: program.map(|p| wire::ProgramName { name: p.name, script: p.script }) }
}

fn wire_limits(limits: Limits) -> wire::Limits {
    wire::Limits {
        cap: Some(wire_cap(limits.cap)),
        terminals: limits.terminals.into_iter().map(wire_terminal_limits).collect(),
    }
}

fn wire_held(h: Held) -> wire::Held {
    wire::Held {
        id: h.id,
        name: h.name,
        command: h.command,
        pid: h.pid,
        cols: h.cols.into(),
        rows: h.rows.into(),
        start: h.start,
        end: h.end,
        exited: h.exited.map(|code| wire::Exit { code }),
        started_in: h.started_in.map(String::into_bytes),
        token: h.token,
    }
}

fn wire_terminal_limits(t: TerminalLimits) -> wire::TerminalLimits {
    wire::TerminalLimits { id: t.id, cap: Some(wire_cap(t.cap)), hit: t.hit }
}

fn wire_cap(cap: ProcessCap) -> wire::ProcessCap {
    let cap = match cap {
        ProcessCap::Cgroup { max } => Cap::Cgroup(wire::CgroupCap { max }),
        ProcessCap::Rlimit { max, why } => Cap::Rlimit(wire::RlimitCap { max, why }),
        ProcessCap::None { why } => Cap::None(wire::NoCap { why }),
    };
    wire::ProcessCap { cap: Some(cap) }
}

/// The message an envelope's case holds, checked.
fn own(message: Message) -> Result<FromHolder, String> {
    Ok(match message {
        Message::Hello(_) => return Err("a hello after the first frame".into()),
        Message::Terminals(t) => FromHolder::Terminals { held: own_list(t.terminals)?, more: t.more },
        Message::Busy(_) => FromHolder::Busy,
        Message::Started(s) => own_started(s)?,
        Message::SpawnFailed(f) => FromHolder::SpawnFailed { id: f.id, reason: f.reason },
        Message::Limits(l) => FromHolder::Limits(own_limits(l)?),
        Message::ExecOutput(o) => FromHolder::ExecOutput { id: o.id, stderr: o.stderr, bytes: o.bytes },
        Message::ExecEnded(e) => own_exec_ended(e),
        terminal => own_terminal(terminal)?,
    })
}

fn own_terminal(message: Message) -> Result<FromHolder, String> {
    Ok(match message {
        Message::CheckedPasted(pasted) => return super::checked::pasted_from(pasted),
        Message::Output(o) => FromHolder::Output { id: o.id, at: o.at, bytes: o.bytes },
        Message::Exited(e) => FromHolder::Exited { id: e.id, code: e.code },
        Message::Wrote(w) => FromHolder::Wrote { id: w.id, bytes: w.bytes },
        Message::Program(p) => own_program(p),
        Message::Folder(f) => {
            FromHolder::Folder { id: f.id, folder: said(maybe_text_of_bytes("the terminal's folder", f.folder))? }
        }
        Message::InputMode(m) => FromHolder::InputMode { id: m.id, mode: own_input_mode(m.mode) },
        _ => unreachable!("handled by own()"),
    })
}

fn own_exec_ended(e: wire::ExecEnded) -> FromHolder {
    FromHolder::ExecEnded {
        id: e.id,
        code: e.code,
        signal: e.signal,
        stdout_cut: e.stdout_cut,
        stderr_cut: e.stderr_cut,
    }
}

fn own_program(p: wire::Program) -> FromHolder {
    FromHolder::Program { id: p.id, program: p.program.map(|p| crate::Program { name: p.name, script: p.script }) }
}

fn own_started(s: wire::Started) -> Result<FromHolder, String> {
    let cgroup = s.cgroup.map(path_of_bytes);
    let started = Started { id: s.id, pid: s.pid, started: s.started, cgroup };
    Ok(FromHolder::Started { started, folder: said(maybe_text_of_bytes("the folder it started in", s.folder))? })
}

fn own_list(held: Vec<wire::Held>) -> Result<Vec<Held>, String> {
    held.into_iter().map(own_held).collect()
}

fn own_held(h: wire::Held) -> Result<Held, String> {
    Ok(Held {
        id: h.id,
        name: h.name,
        command: h.command,
        pid: h.pid,
        cols: cols(h.cols)?,
        rows: rows(h.rows)?,
        start: h.start,
        end: h.end,
        exited: h.exited.map(|e| e.code),
        started_in: said(maybe_text_of_bytes("the folder it started in", h.started_in))?,
        token: h.token,
    })
}

fn own_limits(l: wire::Limits) -> Result<Limits, String> {
    let cap = own_cap(l.cap)?;
    let terminals = l.terminals.into_iter().map(own_terminal_limits).collect::<Result<_, _>>()?;
    Ok(Limits { cap, terminals })
}

fn own_terminal_limits(t: wire::TerminalLimits) -> Result<TerminalLimits, String> {
    Ok(TerminalLimits { id: t.id, cap: own_cap(t.cap)?, hit: t.hit })
}

/// A cap, which a holder's limits need: missing, or of a kind this
/// release doesn't know, refuses them.
fn own_cap(cap: Option<wire::ProcessCap>) -> Result<ProcessCap, String> {
    match cap.and_then(|c| c.cap) {
        Some(Cap::Cgroup(c)) => Ok(ProcessCap::Cgroup { max: c.max }),
        Some(Cap::Rlimit(r)) => Ok(ProcessCap::Rlimit { max: r.max, why: r.why }),
        Some(Cap::None(n)) => Ok(ProcessCap::None { why: n.why }),
        None => Err("limits without a cap this release knows".into()),
    }
}
