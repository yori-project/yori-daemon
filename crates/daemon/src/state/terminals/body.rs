//! The terminals' records' body: Yori's own types as the schema has them,
//! and back, checked where they arrive. What each person has seen is kept
//! as this machine's owners' turn and each member's, by their key, so every
//! item of a list has a key of its own.

use super::{InSession, Seer, TerminalRecord, Terminals};
use crate::holder::sweep::Session;
use anyhow::{Context as _, Result};
use yori_proto::path_bytes::{bytes_of_path, path_of_bytes};

/// `terminals` as their file's body.
pub(super) fn to_wire(terminals: &Terminals) -> wire::TerminalsFile {
    wire::TerminalsFile { required: Vec::new(), records: terminals.records.iter().map(record_to_wire).collect() }
}

/// A terminals' records' body as Yori's own.
pub(super) fn from_wire(file: wire::TerminalsFile) -> Result<Terminals> {
    let records = file.records.into_iter().map(|r| {
        let (instance, terminal) = (r.instance, r.terminal);
        record_from_wire(r).with_context(|| format!("the record of terminal {terminal} of holder {instance}"))
    });
    Ok(Terminals { records: records.collect::<Result<_>>()? })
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
    pub(super) use crate::wire::yori::files::m1::terminals_file::TerminalRecord;
    pub(super) use crate::wire::yori::files::m1::terminals_file::terminal_record::{
        Conversation, InSession, MemberSeen, ProgramSession,
    };
}
