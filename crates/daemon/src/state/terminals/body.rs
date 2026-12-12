//! The terminals' records' body: Yori's own types as the schema has them,
//! and back, checked where they arrive. What each person has seen is kept
//! as this machine's owners' turn and each member's, by their key, so every
//! item of a list has a key of its own.

use super::{EndedToken, InSession, Seer, TerminalRecord, Terminals};
use crate::file_body::required;
use crate::grant::{Ender, RecordedStarter, Starter};
use crate::holder::sweep::Session;
use anyhow::Result;
use yori_proto::keeping::{ItemKey, Kept};
use yori_proto::path_bytes::{bytes_of_path, path_of_bytes};

/// `terminals` as their file's body.
pub(super) fn to_wire(terminals: &Terminals) -> wire::TerminalsFile {
    wire::TerminalsFile {
        required: Vec::new(),
        records: terminals.records.iter().map(record_to_wire).collect(),
        ended: terminals.ended.iter().map(ended_to_wire).collect(),
        token_key_fingerprint: terminals.token_key_fingerprint.map(|f| f.to_vec()),
    }
}

/// A terminals' records' body as Yori's own. A record that decodes but
/// holds what this release can't is kept whole in `kept`, as an item it
/// can't understand is, so the rest are read and it is written back as it
/// was: with why, for each.
pub(super) fn from_wire(file: wire::TerminalsFile, kept: &mut Kept<wire::TerminalsFile>) -> (Terminals, Vec<String>) {
    let (mut records, mut skipped) = (Vec::new(), Vec::new());
    let ended = ended_from_wire(file.ended, kept, &mut skipped);
    let token_key_fingerprint = file.token_key_fingerprint.and_then(|f| {
        let len = f.len();
        let read = <[u8; 32]>::try_from(f).ok();
        if read.is_none() {
            skipped.push(format!("the token key's fingerprint: {len} bytes, not 32"));
        }
        read
    });
    for r in file.records {
        let (instance, terminal, key) = (r.instance, r.terminal, ItemKey::Text(r.token.clone()));
        match record_from_wire(r) {
            Ok(record) => records.push(record),
            Err(e) => {
                kept.keep_whole(RECORDS, &key);
                skipped.push(format!("the record of terminal {terminal} of holder {instance}: {e:#}"));
            }
        }
    }
    (Terminals { records, ended, token_key_fingerprint }, skipped)
}

/// The list of records in the file's body.
const RECORDS: &str = "records";

/// The list of ended terminals' tokens in the file's body.
const ENDED: &str = "ended";

/// The ended terminals' tokens of a file's body. One whose starter this
/// release can't hold is kept whole in `kept`, with why in `skipped`.
fn ended_from_wire(
    ended: Vec<wire::EndedToken>,
    kept: &mut Kept<wire::TerminalsFile>,
    skipped: &mut Vec<String>,
) -> Vec<EndedToken> {
    let mut read = Vec::new();
    for e in ended {
        let (terminal, key) = (e.terminal, ItemKey::Text(e.token.clone()));
        match e.starter.map_or(Ok(RecordedStarter::Unnamed), starter_from_wire) {
            Ok(starter) => read.push(EndedToken { token: e.token, terminal, starter }),
            Err(why) => {
                kept.keep_whole(ENDED, &key);
                skipped.push(format!("the token of ended terminal {terminal}: {why:#}"));
            }
        }
    }
    read
}

fn ended_to_wire(e: &EndedToken) -> wire::EndedToken {
    wire::EndedToken { token: e.token.clone(), terminal: e.terminal, starter: starter_to_wire(e.starter) }
}

fn record_to_wire(r: &TerminalRecord) -> wire::TerminalRecord {
    let (owners_seen, members_seen) = seen_to_wire(&r.seen);
    wire::TerminalRecord {
        token: r.token.clone(),
        instance: r.instance,
        terminal: r.terminal,
        socket: r.socket.as_deref().map(bytes_of_path),
        name: r.name.clone(),
        program_session: r.program_session.map(|s| wire::ProgramSession { id: s.id, started: s.started }),
        cgroup: r.cgroup.as_deref().map(bytes_of_path),
        session: r.session.as_ref().map(in_session_to_wire),
        owners_seen,
        members_seen,
        turns: r.turns,
        conversation: r
            .conversation
            .as_ref()
            .map(|c| wire::Conversation { program: c.program.clone(), id: c.id.clone() }),
        holder_major: r.holder_major,
        starter: starter_to_wire(r.starter),
        ending_by: r.ending_by.as_ref().and_then(|by| starter_to_wire(RecordedStarter::Named(by.device))),
        ending_name: r.ending_by.as_ref().map(|by| by.name.clone()),
    }
}

/// What each person has seen, as the file keeps it: the owners' turn, and
/// each member's by their key. The daemon holds one turn for each person.
fn seen_to_wire(seen: &[(Seer, u64)]) -> (Option<u64>, Vec<wire::MemberSeen>) {
    let mut owners = None;
    let mut members = Vec::new();
    for (seer, turn) in seen {
        match seer {
            Seer::Owners => owners = Some(*turn),
            Seer::Key(key) => members.push(wire::MemberSeen { key: key.to_vec(), turn: *turn }),
        }
    }
    (owners, members)
}

fn record_from_wire(r: wire::TerminalRecord) -> Result<TerminalRecord> {
    let owners = r.owners_seen.map(|turn| (Seer::Owners, turn));
    let members = r.members_seen.into_iter().map(|seen| {
        let key: [u8; 32] = seen.key.try_into().map_err(|key: Vec<u8>| {
            anyhow::anyhow!("a member who has seen its turns has a key of {} bytes, not 32", key.len())
        })?;
        Ok((Seer::Key(key), seen.turn))
    });
    let seen = owners.into_iter().map(Ok).chain(members).collect::<Result<_>>()?;
    Ok(TerminalRecord {
        socket: r.socket.map(path_of_bytes),
        instance: r.instance,
        terminal: r.terminal,
        name: r.name,
        token: r.token,
        program_session: r.program_session.map(|s| Session { id: s.id, started: s.started }),
        cgroup: r.cgroup.map(path_of_bytes),
        session: r.session.map(in_session_from_wire),
        seen,
        turns: r.turns,
        conversation: r.conversation.map(|c| yori_proto::Conversation { program: c.program, id: c.id }),
        holder_major: r.holder_major,
        starter: r.starter.map_or(Ok(RecordedStarter::Unnamed), starter_from_wire)?,
        ending_by: Ender::kept(r.ending_by.map(starter_from_wire).transpose()?, r.ending_name),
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

/// Who started a terminal. The keeping helpers leave out a record whose
/// starter is of a kind this release doesn't know, so what is left is
/// unset or known.
fn starter_from_wire(starter: wire::Starter) -> Result<RecordedStarter> {
    Ok(match required(starter.starter, "starter")? {
        wire::starter::Starter::ThisMachine(_) => RecordedStarter::Named(Starter::ThisMachine),
        wire::starter::Starter::Key(key) => match <[u8; 32]>::try_from(key) {
            Ok(key) => RecordedStarter::Named(Starter::Key(key)),
            Err(key) => anyhow::bail!("its starter's key is {} bytes, not 32", key.len()),
        },
        wire::starter::Starter::Unknown(_) => RecordedStarter::Unknown,
    })
}

fn in_session_to_wire(s: &InSession) -> wire::InSession {
    wire::InSession { session: s.session, id: s.id, number: s.number, name: s.name.clone() }
}

fn in_session_from_wire(s: wire::InSession) -> InSession {
    InSession { session: s.session, id: s.id, number: s.number, name: s.name }
}

/// The terminals' records' generated messages, each nested in the one that
/// uses it, by their own names.
mod wire {
    pub(super) use crate::wire::yori::files::m1::TerminalsFile;
    pub(super) use crate::wire::yori::files::m1::terminals_file::EndedToken;
    pub(super) use crate::wire::yori::files::m1::terminals_file::TerminalRecord;
    pub(super) use crate::wire::yori::files::m1::terminals_file::terminal_record::starter::{ThisMachine, Unknown};
    pub(super) use crate::wire::yori::files::m1::terminals_file::terminal_record::{
        Conversation, InSession, MemberSeen, ProgramSession, Starter, starter,
    };
}
