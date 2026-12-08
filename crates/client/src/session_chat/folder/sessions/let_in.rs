//! The devices this home's clients let in: each one a person here compared the
//! six digits with, as the joiner of an invite to a session, or a machine
//! paired with this one (an owner of it, so in every session there). No device
//! is added to a chat on a daemon's word, so the client that let a device in
//! remembers it here (`let-in`), and adds it to the session's chat once
//! it waits there.
//!
//! A record outlives the add: a device the chat relay asked out (it fell
//! behind, or lost its role) is let in again on the same word. One a
//! device took out of the chat (an owner's removal) isn't: its record for that
//! session goes.

use crate::SessionId;
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat_folder::{ChatFolder, Locked};
use serde::{Deserialize, Serialize};
use std::path::Path;
use yori_net::file_format::{FileFormat, NotThisFormat};

const FILE: &str = "let-in";

/// What the file starts with, and its format: 1, this build's, the only
/// one there has been.
const FORMAT: FileFormat =
    FileFormat { magic: b"yorilets", writes: 1, reads: 1..=1, what: "the devices this home let in" };

/// A device a client of this home let in.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LetIn {
    /// The device key of the machine it was let in on.
    machine: [u8; 32],
    sessions: Sessions,
    /// The device's whole key, as the machine proved it: exactly the key that
    /// is added.
    device: [u8; 32],
}

/// Which sessions of the machine a device was let into.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
enum Sessions {
    /// By an invite, into one.
    One(String),
    /// Paired as an owner of the machine: every one, those started later
    /// too, but those a device took it out of the chat of.
    Every { except: Vec<String> },
}

impl LetIn {
    /// The device with the device key `device`, let into `session` on the
    /// machine with the device key `machine` by an invite this client
    /// confirmed.
    pub fn into_session(machine: [u8; 32], session: &SessionId, device: [u8; 32]) -> LetIn {
        LetIn { machine, sessions: Sessions::One(session.as_str().to_string()), device }
    }

    /// The device with the device key `device`, paired as an owner of the
    /// machine with the device key `machine` by a code this client
    /// confirmed.
    pub fn as_owner(machine: [u8; 32], device: [u8; 32]) -> LetIn {
        LetIn { machine, sessions: Sessions::Every { except: Vec::new() }, device }
    }

    /// Whether this is the device `device`, let into `session` on
    /// `machine`.
    fn lets_in(&self, machine: &[u8; 32], session: &str, device: &[u8; 32]) -> bool {
        let into = match &self.sessions {
            Sessions::One(one) => one == session,
            Sessions::Every { except } => !except.iter().any(|out| out == session),
        };
        self.machine == *machine && self.device == *device && into
    }

    /// The same device on the same machine, into the same sessions.
    fn same_as(&self, other: &LetIn) -> bool {
        let same_kind = matches!((&self.sessions, &other.sessions), (Sessions::Every { .. }, Sessions::Every { .. }))
            || self.sessions == other.sessions;
        self.machine == other.machine && self.device == other.device && same_kind
    }
}

/// Remembers, in `home`'s chat folder, that a client of this home let a
/// device in: what `yori invite` calls once the person said yes and the
/// machine let the joiner in (the client crate's own invitations and
/// pairings do it themselves). Let in again, it is let into every session
/// the record says, those a device took it out of too.
pub fn let_in(home: &Path, let_in: LetIn) -> Result<(), Failure> {
    let locked = ChatFolder::open(home)?.lock()?;
    let mut all = read(&locked)?;
    all.retain(|kept| !kept.same_as(&let_in));
    all.push(let_in);
    write(&locked, &all)
}

/// Which of `waiting` a client of this home let into `session` on
/// `machine`: the first, if any.
pub(crate) fn first_let_in(
    locked: &Locked,
    machine: &[u8; 32],
    session: &str,
    waiting: &[[u8; 32]],
) -> Result<Option<[u8; 32]>, Failure> {
    Ok(every_let_in(locked, machine, session, waiting)?.first().copied())
}

/// Which of `waiting` a client of this home let into `session` on
/// `machine`, in `waiting`'s order: those this home's clients add by
/// themselves.
pub(crate) fn every_let_in(
    locked: &Locked,
    machine: &[u8; 32],
    session: &str,
    waiting: &[[u8; 32]],
) -> Result<Vec<[u8; 32]>, Failure> {
    let all = read(locked)?;
    let lets_in = |device: &&[u8; 32]| all.iter().any(|let_in| let_in.lets_in(machine, session, device));
    Ok(waiting.iter().filter(lets_in).copied().collect())
}

/// A device took `device` out of `session`'s chat on `machine`: this home
/// lets it into that chat no more.
pub(crate) fn forget(locked: &Locked, machine: &[u8; 32], session: &str, device: &[u8; 32]) -> Result<(), Failure> {
    let mut all = read(locked)?;
    if !all.iter().any(|let_in| let_in.lets_in(machine, session, device)) {
        return Ok(());
    }
    for let_in in all.iter_mut().filter(|let_in| let_in.machine == *machine && let_in.device == *device) {
        if let Sessions::Every { except } = &mut let_in.sessions {
            except.push(session.to_string());
        }
    }
    all.retain(|let_in| {
        !(let_in.machine == *machine && let_in.device == *device && let_in.sessions == Sessions::One(session.into()))
    });
    write(locked, &all)
}

/// `session` on `machine` is deleted: nothing is let into it any more.
pub(crate) fn session_deleted(locked: &Locked, machine: &[u8; 32], session: &str) -> Result<(), Failure> {
    let mut all = read(locked)?;
    let before = all.clone();
    all.retain(|let_in| !(let_in.machine == *machine && let_in.sessions == Sessions::One(session.into())));
    for let_in in all.iter_mut().filter(|let_in| let_in.machine == *machine) {
        if let Sessions::Every { except } = &mut let_in.sessions {
            except.retain(|out| out != session);
        }
    }
    if all == before { Ok(()) } else { write(locked, &all) }
}

/// `machine` is forgotten: nothing is let in on it any more, into one
/// session or every one.
pub(crate) fn machine_forgotten(locked: &Locked, machine: &[u8; 32]) -> Result<(), Failure> {
    let mut all = read(locked)?;
    let before = all.len();
    all.retain(|let_in| let_in.machine != *machine);
    if all.len() == before { Ok(()) } else { write(locked, &all) }
}

/// Every device let in. A file a newer build wrote is refused in words,
/// and never written over.
fn read(locked: &Locked) -> Result<Vec<LetIn>, Failure> {
    let Some(bytes) = locked.read(FILE.as_ref())? else { return Ok(Vec::new()) };
    let unreadable = |why: &dyn std::fmt::Display| Failure::Folder(format!("the devices let in can't be read: {why}"));
    let body = match FORMAT.unframe(&bytes) {
        Ok(framed) => framed.body,
        Err(NotThisFormat::Newer(format)) => {
            return Err(Failure::Folder(format!(
                "the devices let in were written by a newer yori (format {format}): update yori to let devices in"
            )));
        }
        Err(NotThisFormat::Unreadable(why)) => return Err(unreadable(&why)),
    };
    postcard::from_bytes(body).map_err(|e| unreadable(&e))
}

fn write(locked: &Locked, all: &[LetIn]) -> Result<(), Failure> {
    let body = postcard::to_stdvec(all).map_err(|e| Failure::Folder(e.to_string()))?;
    locked.write(FILE.as_ref(), &FORMAT.frame(&body))
}

#[cfg(test)]
mod tests {
    use super::{LetIn, every_let_in, first_let_in, forget, let_in, session_deleted};
    use crate::SessionId;
    use crate::session_chat::folder::chat_folder::ChatFolder;
    use crate::session_chat::scratch::ScratchHome;

    const MACHINE: [u8; 32] = [7; 32];
    const KAI: [u8; 32] = [1; 32];
    const LIN: [u8; 32] = [2; 32];

    #[test]
    fn a_device_a_device_took_out_is_let_in_no_more_and_one_the_relay_asked_out_is() {
        let home = ScratchHome::new();
        let_in(&home.0, LetIn::into_session(MACHINE, &SessionId::new("#1"), KAI)).unwrap();
        let_in(&home.0, LetIn::as_owner(MACHINE, LIN)).unwrap();
        let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
        let first = |session: &str, waiting: &[[u8; 32]]| first_let_in(&locked, &MACHINE, session, waiting).unwrap();
        assert_eq!(first("#1", &[[9; 32], KAI]), Some(KAI), "exactly that key");
        assert_eq!(first("#2", &[KAI]), None, "into that session alone");
        assert_eq!(first("#2", &[LIN]), Some(LIN), "a paired device into every one");
        assert_eq!(first("#1", &[KAI]), Some(KAI), "the relay asking it out forgets nothing");
        let every = every_let_in(&locked, &MACHINE, "#1", &[[9; 32], LIN, KAI]).unwrap();
        assert_eq!(every, [LIN, KAI], "every one let in, in the waiting order");

        // An owner's device took them out of #1's chat.
        forget(&locked, &MACHINE, "#1", &KAI).unwrap();
        forget(&locked, &MACHINE, "#1", &LIN).unwrap();
        assert_eq!(first("#1", &[KAI, LIN]), None);
        assert_eq!(first("#3", &[LIN]), Some(LIN), "a paired device still into the others");
        // #1 is deleted: nothing is remembered of it.
        session_deleted(&locked, &MACHINE, "#1").unwrap();
        drop(locked);
        // Let in again (paired again): every session, #1 too.
        let_in(&home.0, LetIn::as_owner(MACHINE, LIN)).unwrap();
        let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
        assert_eq!(first_let_in(&locked, &MACHINE, "#1", &[LIN]).unwrap(), Some(LIN));
    }
}
