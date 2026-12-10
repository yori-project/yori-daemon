//! The hand-over, each way: asking the daemon to hand over to a successor
//! (in place or not), with everything the successor speaks and reads, and
//! the answers.

use super::areas::{Area, Taken};
use super::checked::{required, u8_of};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, FileReading, MAX_SUCCESSOR_LIST, MAX_SUCCESSOR_TEXT, ServerMsg, Successor};
use anyhow::{Result, bail};
use std::collections::BTreeSet;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["Handover", "HandoverInPlace"],
        to_clients: &["HandoverOk", "HandingOverInPlace"],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Handover(h) => successor_of(h.successor).map(|successor| ClientMsg::Handover {
            id,
            successor,
            force: h.force,
            check: h.check,
        }),
        ToDaemon::HandoverInPlace(h) => {
            successor_of(h.successor).map(|successor| ClientMsg::HandoverInPlace { id, successor, force: h.force })
        }
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Handover { successor, force, check, .. } => ToDaemon::Handover(wire::Handover {
            successor: Some(wire_successor(successor)),
            force: *force,
            check: *check,
        }),
        ClientMsg::HandoverInPlace { successor, force, .. } => ToDaemon::HandoverInPlace(wire::HandoverInPlace {
            successor: Some(wire_successor(successor)),
            force: *force,
        }),
        _ => return None,
    })
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    match case {
        FromDaemon::HandoverOk(h) => Taken::Mine(Ok(ServerMsg::HandoverOk { id, terminals: h.terminals })),
        FromDaemon::HandingOverInPlace(h) => {
            Taken::Mine(Ok(ServerMsg::HandingOverInPlace { id, terminals: h.terminals }))
        }
        other => Taken::Not(other),
    }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::HandoverOk { terminals, .. } => FromDaemon::HandoverOk(wire::HandoverOk { terminals: *terminals }),
        ServerMsg::HandingOverInPlace { terminals, .. } => {
            FromDaemon::HandingOverInPlace(wire::HandingOverInPlace { terminals: *terminals })
        }
        _ => return None,
    })
}

/// The successor a hand-over names, checked: every protocol and holder
/// major within a byte, as a preamble says one, each kind of file once,
/// and no list or text past its bound, so a daemon never holds more of
/// one than a build could say.
fn successor_of(successor: Option<wire::Successor>) -> Result<Successor> {
    let s = required("the successor", successor)?;
    text("its release", &s.release)?;
    text("its build", &s.build)?;
    let majors = |(all, one): (&str, &str), majors: Vec<u32>| {
        list(all, majors.len())?;
        majors.into_iter().map(|m| u8_of(one, m)).collect::<Result<_>>()
    };
    let protocol_majors = majors(("its protocol majors", "a protocol major"), s.protocol_majors)?;
    let holder_majors = majors(("its holder majors", "a holder major"), s.holder_majors)?;
    list("its kinds of file", s.files.len())?;
    let mut kinds = BTreeSet::new();
    let files = s.files.into_iter().map(|f| file_reading(f, &mut kinds)).collect::<Result<_>>()?;
    Ok(Successor { release: s.release, build: s.build, protocol_majors, holder_majors, files })
}

/// What the successor reads of one kind of file, checked: a kind not
/// in `kinds` already, which it joins.
fn file_reading(f: wire::successor::FileReading, kinds: &mut BTreeSet<String>) -> Result<FileReading> {
    text("a kind of file", &f.kind)?;
    if !kinds.insert(f.kind.clone()) {
        bail!("the successor says what it reads of {} twice", f.kind);
    }
    list(&format!("the file majors of {}", f.kind), f.majors.len())?;
    list(&format!("the features of {}", f.kind), f.features.len())?;
    f.features.iter().try_for_each(|feature| text(&format!("a feature of {}", f.kind), feature))?;
    Ok(FileReading { kind: f.kind, majors: f.majors, features: f.features })
}

fn list(name: &str, len: usize) -> Result<()> {
    if len > MAX_SUCCESSOR_LIST {
        bail!("{name} are {len}, past {MAX_SUCCESSOR_LIST}");
    }
    Ok(())
}

fn text(name: &str, value: &str) -> Result<()> {
    if value.len() > MAX_SUCCESSOR_TEXT {
        bail!("{name} is {} bytes, past {MAX_SUCCESSOR_TEXT}", value.len());
    }
    Ok(())
}

fn wire_successor(s: &Successor) -> wire::Successor {
    let numbers = |majors: &[u8]| majors.iter().map(|&m| u32::from(m)).collect();
    wire::Successor {
        release: s.release.clone(),
        build: s.build.clone(),
        protocol_majors: numbers(&s.protocol_majors),
        holder_majors: numbers(&s.holder_majors),
        files: s
            .files
            .iter()
            .map(|f| wire::successor::FileReading {
                kind: f.kind.clone(),
                majors: f.majors.clone(),
                features: f.features.clone(),
            })
            .collect(),
    }
}
