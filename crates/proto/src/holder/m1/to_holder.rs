//! What a daemon sends a holder, each way between Yori's own
//! [`ToHolder`] and its envelope.

use super::{Received, cols, rows};
use crate::holder::ToHolder;
use crate::utf8_bytes::{bytes_of_texts, maybe_text_of_bytes, said, texts_of_bytes, variable_of};
use crate::wire::yori::holder::m1 as wire;
use anyhow::{Context as _, Result, bail};
use prost::Message as _;
use wire::to_holder::Message;

/// `msg` as its frame's body.
pub fn encode_to_holder(msg: ToHolder) -> Vec<u8> {
    wire::ToHolder { message: Some(message(msg)) }.encode_to_vec()
}

/// What a daemon's frame after its hello holds. Bytes that aren't an
/// envelope, and a second hello, are errors.
pub fn decode_to_holder(frame: &[u8]) -> Result<Received<ToHolder>> {
    let envelope = wire::ToHolder::decode(frame).context("decoding a message from the daemon")?;
    let Some(message) = envelope.message else { return Ok(Received::Unknown) };
    if matches!(message, Message::Hello(_)) {
        bail!("the daemon said hello again");
    }
    Ok(match own(message) {
        Ok(msg) => Received::Message(msg),
        Err(why) => Received::Refused(why),
    })
}

/// `msg` as its envelope's case.
fn message(msg: ToHolder) -> Message {
    match msg {
        ToHolder::SpawnChecked { spawn, checks } => Message::CheckedSpawn(super::checked::spawn_to(spawn, *checks)),
        ToHolder::CheckedPaste(paste) => Message::CheckedPaste(super::checked::paste_to(paste)),
        ToHolder::CancelCheckedPaste { request, caller } => {
            Message::CancelCheckedPaste(wire::CancelCheckedPaste { request, caller })
        }
        ToHolder::Spawn { id, name, command, argv, cwd, env, cols, rows } => {
            let argv = argv.map(|args| wire::Argv { args: bytes_of_texts(&args) });
            let (cols, rows, env, cwd) = (cols.into(), rows.into(), variables(env), cwd.map(String::into_bytes));
            Message::Spawn(wire::Spawn { id, name, command, argv, cwd, env, cols, rows })
        }
        ToHolder::Exec { id, argv, cwd, env, stdin } => {
            let (argv, cwd) = (bytes_of_texts(&argv), cwd.map(String::into_bytes));
            Message::Exec(wire::Exec { id, argv, cwd, env: variables(env), stdin })
        }
        ToHolder::EndInput { id } => Message::EndInput(wire::EndInput { id }),
        ToHolder::Retire => Message::Retire(wire::Retire {}),
        other => terminal_message(other),
    }
}

fn terminal_message(msg: ToHolder) -> Message {
    match msg {
        ToHolder::Input { id, bytes } => Message::Input(wire::Input { id, bytes }),
        ToHolder::Resize { id, cols, rows } => {
            Message::Resize(wire::Resize { id, cols: cols.into(), rows: rows.into() })
        }
        ToHolder::Kill { id } => Message::Kill(wire::Kill { id }),
        ToHolder::Watch { id, from } => Message::Watch(wire::Watch { id, from }),
        ToHolder::Forget { id } => Message::Forget(wire::Forget { id }),
        ToHolder::Nudge { id } => Message::Nudge(wire::Nudge { id }),
        ToHolder::Release { id } => Message::Release(wire::Release { id }),
        _ => unreachable!("non-terminal message handled by `message`"),
    }
}

/// The message an envelope's case holds, its sizes checked into range.
fn own(message: Message) -> Result<ToHolder, String> {
    match message {
        Message::CheckedSpawn(spawn) => super::checked::spawn_from(spawn),
        Message::CheckedPaste(paste) => super::checked::paste_from(paste),
        Message::CancelCheckedPaste(cancel) => {
            Ok(ToHolder::CancelCheckedPaste { request: cancel.request, caller: cancel.caller })
        }
        Message::Hello(_) => Err("a hello after the first frame".into()),
        Message::Spawn(s) => spawn(s),
        Message::Exec(e) => exec(e),
        Message::EndInput(e) => Ok(ToHolder::EndInput { id: e.id }),
        Message::Retire(_) => Ok(ToHolder::Retire),
        other => terminal_own(other),
    }
}

fn terminal_own(message: Message) -> Result<ToHolder, String> {
    Ok(match message {
        Message::Input(i) => ToHolder::Input { id: i.id, bytes: i.bytes },
        Message::Resize(r) => ToHolder::Resize { id: r.id, cols: cols(r.cols)?, rows: rows(r.rows)? },
        Message::Kill(k) => ToHolder::Kill { id: k.id },
        Message::Watch(w) => ToHolder::Watch { id: w.id, from: w.from },
        Message::Forget(f) => ToHolder::Forget { id: f.id },
        Message::Nudge(n) => ToHolder::Nudge { id: n.id },
        Message::Release(r) => ToHolder::Release { id: r.id },
        _ => return Err("unexpected non-terminal holder message".into()),
    })
}

pub(super) fn spawn(s: wire::Spawn) -> Result<ToHolder, String> {
    Ok(ToHolder::Spawn {
        id: s.id,
        name: s.name,
        command: s.command,
        argv: said(s.argv.map(|a| texts_of_bytes("an argument", a.args)).transpose())?,
        cwd: said(maybe_text_of_bytes("the working folder", s.cwd))?,
        env: pairs(s.env)?,
        cols: cols(s.cols)?,
        rows: rows(s.rows)?,
    })
}

fn exec(e: wire::Exec) -> Result<ToHolder, String> {
    Ok(ToHolder::Exec {
        id: e.id,
        argv: said(texts_of_bytes("an argument", e.argv))?,
        cwd: said(maybe_text_of_bytes("the working folder", e.cwd))?,
        env: pairs(e.env)?,
        stdin: e.stdin,
    })
}

pub(super) fn variables(env: Vec<(String, String)>) -> Vec<wire::Variable> {
    env.into_iter().map(|(name, value)| wire::Variable { name: name.into_bytes(), value: value.into_bytes() }).collect()
}

fn pairs(env: Vec<wire::Variable>) -> Result<Vec<(String, String)>, String> {
    env.into_iter().map(|v| said(variable_of(v.name, v.value))).collect()
}
