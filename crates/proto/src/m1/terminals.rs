//! Terminals, each way: starting one, attaching to it (with its history
//! first, if asked), ending (checked or not), removing and keeping it.

use super::areas::{Area, Taken};
use super::checked::u16_of;
use super::listing::{conversation_of, wire_conversation};
use super::people::{person_id_of, wire_person_id};
use crate::utf8_bytes::{bytes_of_texts, maybe_text_of_bytes, texts_of_bytes};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, MAX_OTHERS, ServerMsg};
use anyhow::{Result, bail};
use bytes::Bytes;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["Start", "Attach", "Kill", "Remove", "Keep", "AttachWithHistory", "EndChecked"],
        to_clients: &["Created", "Attached"],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Start(s) => start_of(id, s),
        ToDaemon::Attach(a) => attach_of(id, a),
        ToDaemon::Kill(k) => Ok(ClientMsg::Kill { id, terminal: k.terminal }),
        ToDaemon::EndChecked(e) => end_checked_of(id, e),
        ToDaemon::Remove(r) => Ok(ClientMsg::Remove { id, terminal: r.terminal }),
        ToDaemon::Keep(k) => Ok(ClientMsg::Keep { id, terminal: k.terminal, keep: k.keep }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn start_of(id: u64, s: wire::Start) -> Result<ClientMsg> {
    Ok(ClientMsg::Start {
        id,
        session: s.session,
        name: s.name,
        command: command_of(s.command)?,
        cwd: maybe_text_of_bytes("the working folder", s.cwd)?,
        cols: u16_of("cols", s.cols)?,
        rows: u16_of("rows", s.rows)?,
        keep: s.keep,
        conversation: s.conversation.map(conversation_of),
    })
}

/// A checked end: at most [`MAX_OTHERS`] people, each one this build
/// knows how to count.
fn end_checked_of(id: u64, e: wire::EndChecked) -> Result<ClientMsg> {
    if e.others.len() > MAX_OTHERS {
        bail!("a checked end names {} people, past {MAX_OTHERS}", e.others.len());
    }
    let others = e.others.into_iter().map(person_id_of).collect::<Result<_>>()?;
    Ok(ClientMsg::EndChecked { id, terminal: e.terminal, others })
}

/// A terminal's program and its arguments, if a start names one.
pub(super) fn command_of(command: Option<wire::Command>) -> Result<Option<Vec<String>>> {
    command.map(|c| texts_of_bytes("an argument", c.argv)).transpose()
}

pub(super) fn wire_command(command: &Option<Vec<String>>) -> Option<wire::Command> {
    let argv = command.as_ref()?;
    Some(wire::Command { argv: bytes_of_texts(argv) })
}

/// An attach, with history first when it asks for some lines of it.
fn attach_of(id: u64, a: wire::Attach) -> Result<ClientMsg> {
    let (terminal, cols, rows) = (a.terminal, u16_of("cols", a.cols)?, u16_of("rows", a.rows)?);
    Ok(match a.history {
        Some(lines) => ClientMsg::AttachWithHistory { id, terminal, cols, rows, lines },
        None => ClientMsg::Attach { id, terminal, cols, rows },
    })
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Start { session, name, command, cwd, cols, rows, keep, conversation, .. } => {
            ToDaemon::Start(wire::Start {
                session: session.clone(),
                name: name.clone(),
                command: wire_command(command),
                cwd: cwd.clone().map(String::into_bytes),
                cols: (*cols).into(),
                rows: (*rows).into(),
                keep: *keep,
                conversation: conversation.as_ref().map(wire_conversation),
            })
        }
        ClientMsg::Attach { terminal, cols, rows, .. } => ToDaemon::Attach(wire_attach(terminal, *cols, *rows, None)),
        ClientMsg::AttachWithHistory { terminal, cols, rows, lines, .. } => {
            ToDaemon::Attach(wire_attach(terminal, *cols, *rows, Some(*lines)))
        }
        ClientMsg::Kill { terminal, .. } => ToDaemon::Kill(wire::Kill { terminal: terminal.clone() }),
        ClientMsg::EndChecked { terminal, others, .. } => ToDaemon::EndChecked(wire::EndChecked {
            terminal: terminal.clone(),
            others: others.iter().map(wire_person_id).collect(),
        }),
        ClientMsg::Remove { terminal, .. } => ToDaemon::Remove(wire::Remove { terminal: terminal.clone() }),
        ClientMsg::Keep { terminal, keep, .. } => {
            ToDaemon::Keep(wire::Keep { terminal: terminal.clone(), keep: *keep })
        }
        _ => return None,
    })
}

fn wire_attach(terminal: &str, cols: u16, rows: u16, history: Option<u32>) -> wire::Attach {
    wire::Attach { terminal: terminal.to_string(), cols: cols.into(), rows: rows.into(), history }
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Created(c) => Ok(ServerMsg::Created { id, terminal: c.terminal }),
        FromDaemon::Attached(a) => attached_of(id, a),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn attached_of(id: u64, a: wire::Attached) -> Result<ServerMsg> {
    Ok(ServerMsg::Attached {
        id,
        terminal: a.terminal,
        cols: u16_of("cols", a.cols)?,
        rows: u16_of("rows", a.rows)?,
        screen: Bytes::from(a.screen),
        terminal_id: Some(a.terminal_id),
    })
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Created { terminal, .. } => FromDaemon::Created(wire::Created { terminal: terminal.clone() }),
        ServerMsg::Attached { terminal, cols, rows, screen, terminal_id, .. } => FromDaemon::Attached(wire::Attached {
            terminal: terminal.clone(),
            terminal_id: terminal_id.unwrap_or_default(),
            cols: (*cols).into(),
            rows: (*rows).into(),
            screen: screen.to_vec(),
        }),
        _ => return None,
    })
}
