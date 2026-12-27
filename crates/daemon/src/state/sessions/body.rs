//! The sessions file's body: Yori's own types as the schema has them, and
//! back, checked where they arrive.

use super::{ExitedEntry, SessionRecord, SessionsFile, TerminalEntry};
use crate::file_body::{in_range, required};
use crate::grant::{Ender, RecordedStarter, Starter};
use crate::holder::sweep::TokenHash;
use anyhow::{Context as _, Result, bail};

/// `sessions` as their file's body.
pub(super) fn to_wire(sessions: &SessionsFile) -> wire::SessionsFile {
    wire::SessionsFile { required: Vec::new(), sessions: sessions.sessions.iter().map(session_to_wire).collect() }
}

/// A sessions file's body as Yori's own.
pub(super) fn from_wire(file: wire::SessionsFile) -> Result<SessionsFile> {
    let sessions = file.sessions.into_iter().map(|s| {
        let id = s.id;
        session_from_wire(s).with_context(|| format!("session {id}"))
    });
    Ok(SessionsFile { sessions: sessions.collect::<Result<_>>()? })
}

fn session_to_wire(s: &SessionRecord) -> wire::SessionRecord {
    wire::SessionRecord { id: s.id, name: s.name.clone(), terminals: s.terminals.iter().map(entry_to_wire).collect() }
}

fn session_from_wire(s: wire::SessionRecord) -> Result<SessionRecord> {
    let terminals = s.terminals.into_iter().map(|t| {
        let id = t.id;
        entry_from_wire(t).with_context(|| format!("terminal {id}"))
    });
    Ok(SessionRecord { id: s.id, name: s.name, terminals: terminals.collect::<Result<_>>()? })
}

/// One terminal's entry as the schema has it: also how much of the file
/// it takes, when the file is bounded.
pub(super) fn entry_to_wire(t: &TerminalEntry) -> wire::TerminalEntry {
    wire::TerminalEntry {
        id: t.id,
        number: t.number,
        name: t.name.clone(),
        command: t.command.clone(),
        keep: t.keep,
        folder: t.folder.clone().map(String::into_bytes),
        ended: t.ended.as_ref().map(|e| wire::ExitedEntry {
            code: e.code,
            order: e.order,
            cols: e.cols.into(),
            rows: e.rows.into(),
            approximate: e.approximate,
            ended_by: e.ended_by.as_ref().and_then(|by| starter_to_wire(RecordedStarter::Named(by.device))),
            ended_name: e.ended_by.as_ref().map(|by| by.name.clone()),
        }),
        pending: t.pending,
        started_by: starter_to_wire(t.started_by),
        token_hash: t.token_hash.map(|h| h.0.to_vec()),
        started_name: t.started_name.clone(),
        parent: t.parent,
        outlive: t.outlive,
        conversation: t
            .conversation
            .as_ref()
            .map(|c| wire::Conversation { program: c.program.clone(), id: c.id.clone() }),
        mic_ready: t.mic_ready,
    }
}

fn entry_from_wire(t: wire::TerminalEntry) -> Result<TerminalEntry> {
    let ended = t.ended.map(|e| -> Result<ExitedEntry> {
        Ok(ExitedEntry {
            code: e.code,
            order: e.order,
            cols: in_range(e.cols, "cols")?,
            rows: in_range(e.rows, "rows")?,
            approximate: e.approximate,
            ended_by: Ender::kept(e.ended_by.map(starter_from_wire).transpose()?, e.ended_name),
        })
    });
    Ok(TerminalEntry {
        id: t.id,
        number: t.number,
        name: t.name,
        command: t.command,
        keep: t.keep,
        folder: t.folder.map(|folder| super::sessions_body().utf8_of::<wire::TerminalEntry>("folder", folder)),
        ended: ended.transpose()?,
        pending: t.pending,
        started_by: t.started_by.map_or(Ok(RecordedStarter::Unnamed), starter_from_wire)?,
        token_hash: t.token_hash.map(token_hash_from_wire).transpose()?,
        started_name: t.started_name,
        parent: t.parent,
        outlive: t.outlive,
        conversation: t.conversation.map(|c| yori_proto::Conversation { program: c.program, id: c.id }),
        mic_ready: t.mic_ready,
    })
}

fn starter_to_wire(starter: RecordedStarter) -> Option<wire::Starter> {
    let starter = match starter {
        RecordedStarter::Named(Starter::ThisMachine) => wire::starter::Starter::ThisMachine(wire::ThisMachine {}),
        RecordedStarter::Named(Starter::Key(key)) => wire::starter::Starter::Key(key.to_vec()),
        RecordedStarter::Unknown => wire::starter::Starter::Unknown(wire::Unknown {}),
        RecordedStarter::Unnamed => return None,
    };
    Some(wire::Starter { starter: Some(starter) })
}

/// Who started a terminal. The keeping helpers leave out an entry whose
/// starter is of a kind this release doesn't know, so what is left is
/// unset or known.
fn starter_from_wire(starter: wire::Starter) -> Result<RecordedStarter> {
    Ok(match required(starter.starter, "started_by")? {
        wire::starter::Starter::ThisMachine(_) => RecordedStarter::Named(Starter::ThisMachine),
        wire::starter::Starter::Key(key) => match <[u8; 32]>::try_from(key) {
            Ok(key) => RecordedStarter::Named(Starter::Key(key)),
            Err(key) => bail!("its starter's key is {} bytes, not 32", key.len()),
        },
        wire::starter::Starter::Unknown(_) => RecordedStarter::Unknown,
    })
}

/// The hash of a terminal's token: 32 bytes.
fn token_hash_from_wire(hash: Vec<u8>) -> Result<TokenHash> {
    match <[u8; 32]>::try_from(hash) {
        Ok(hash) => Ok(TokenHash(hash)),
        Err(hash) => bail!("its token's hash is {} bytes, not 32", hash.len()),
    }
}

/// The sessions file's generated messages, each nested in the one that
/// uses it, by their own names.
mod wire {
    pub(super) use crate::wire::yori::files::m1::SessionsFile;
    pub(super) use crate::wire::yori::files::m1::sessions_file::SessionRecord;
    pub(super) use crate::wire::yori::files::m1::sessions_file::session_record::TerminalEntry;
    pub(super) use crate::wire::yori::files::m1::sessions_file::session_record::terminal_entry::starter::{
        ThisMachine, Unknown,
    };
    pub(super) use crate::wire::yori::files::m1::sessions_file::session_record::terminal_entry::{
        Conversation, ExitedEntry, Starter, starter,
    };
}
