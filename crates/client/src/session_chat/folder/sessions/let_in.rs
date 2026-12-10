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

pub(in crate::session_chat::folder) mod file;

use crate::SessionId;
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat_file::{Loaded, Opened};
use crate::session_chat::folder::chat_folder::{ChatFolder, Locked};
use crate::wire::yori::files::m1 as wire;
use file::CHAT_LET_IN;
use serde::{Deserialize, Serialize};
use std::path::Path;
use yori_proto::keeping::Kept;

const FILE: &str = "let-in";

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
}

/// Every device let in, by the machine it was let in on.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct LetInFile {
    pub(crate) machines: Vec<MachineLetIn>,
}

/// The devices let in on one machine, by its device key.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MachineLetIn {
    pub(crate) machine: [u8; 32],
    pub(crate) devices: Vec<DeviceLetIn>,
}

/// One device let in on a machine, by its whole key, and the sessions it
/// was let into.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DeviceLetIn {
    pub(crate) device: [u8; 32],
    /// Paired as an owner: every session but these, which a device took it
    /// out of the chat of.
    pub(crate) every: Option<Vec<String>>,
    /// Each session it was let into by an invite.
    pub(crate) sessions: Vec<String>,
}

impl LetInFile {
    /// Whether the device `device` was let into `session` on `machine`.
    fn lets_in(&self, machine: &[u8; 32], session: &str, device: &[u8; 32]) -> bool {
        let found = self.machine(machine).and_then(|on| on.devices.iter().find(|one| one.device == *device));
        found.is_some_and(|one| one.lets_into(session))
    }

    fn machine(&self, machine: &[u8; 32]) -> Option<&MachineLetIn> {
        self.machines.iter().find(|on| on.machine == *machine)
    }

    fn machine_mut(&mut self, machine: &[u8; 32]) -> Option<&mut MachineLetIn> {
        self.machines.iter_mut().find(|on| on.machine == *machine)
    }

    /// The device `device` let in on `machine`, made if it isn't there.
    fn device_made(&mut self, machine: [u8; 32], device: [u8; 32]) -> &mut DeviceLetIn {
        let at = match self.machines.iter().position(|on| on.machine == machine) {
            Some(at) => at,
            None => {
                self.machines.push(MachineLetIn { machine, devices: Vec::new() });
                self.machines.len() - 1
            }
        };
        let devices = &mut self.machines[at].devices;
        let at = match devices.iter().position(|one| one.device == device) {
            Some(at) => at,
            None => {
                devices.push(DeviceLetIn { device, every: None, sessions: Vec::new() });
                devices.len() - 1
            }
        };
        &mut devices[at]
    }

    /// Drops the machines this release emptied: none of its devices is
    /// let in any more.
    fn drop_emptied(&mut self, machine: &[u8; 32]) {
        self.machines.retain(|on| on.machine != *machine || !on.devices.is_empty());
    }
}

impl MachineLetIn {
    /// Drops the device `device` if this release emptied it: it is let
    /// into nothing it knows of any more.
    fn drop_if_emptied(&mut self, device: &[u8; 32]) {
        self.devices.retain(|one| one.device != *device || one.every.is_some() || !one.sessions.is_empty());
    }
}

impl DeviceLetIn {
    fn lets_into(&self, session: &str) -> bool {
        let every = self.every.as_ref().is_some_and(|except| !except.iter().any(|out| out == session));
        every || self.sessions.iter().any(|one| one == session)
    }
}

/// Remembers, in `home`'s chat folder, that a client of this home let a
/// device in: what `yori invite` calls once the person said yes and the
/// machine let the joiner in (the client crate's own invitations and
/// pairings do it themselves). Let in again, it is let into every session
/// the record says, those a device took it out of too.
pub fn let_in(home: &Path, let_in: LetIn) -> Result<(), Failure> {
    let locked = ChatFolder::open(home)?.lock()?;
    let (mut all, kept) = read(&locked)?;
    let device = all.device_made(let_in.machine, let_in.device);
    match let_in.sessions {
        Sessions::One(session) if !device.sessions.contains(&session) => device.sessions.push(session),
        Sessions::One(_) => {}
        Sessions::Every { except } => device.every = Some(except),
    }
    write(&locked, &all, kept)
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
    let (all, _) = read(locked)?;
    Ok(waiting.iter().filter(|device| all.lets_in(machine, session, device)).copied().collect())
}

/// A device took `device` out of `session`'s chat on `machine`: this home
/// lets it into that chat no more.
pub(crate) fn forget(locked: &Locked, machine: &[u8; 32], session: &str, device: &[u8; 32]) -> Result<(), Failure> {
    let (mut all, kept) = read(locked)?;
    let Some(on) = all.machine_mut(machine) else { return Ok(()) };
    let Some(one) = on.devices.iter_mut().find(|one| one.device == *device) else { return Ok(()) };
    if !one.lets_into(session) {
        return Ok(());
    }
    if let Some(except) = &mut one.every {
        except.push(session.to_string());
    }
    one.sessions.retain(|one| one != session);
    on.drop_if_emptied(device);
    all.drop_emptied(machine);
    write(locked, &all, kept)
}

/// `session` on `machine` is deleted: nothing is let into it any more.
pub(crate) fn session_deleted(locked: &Locked, machine: &[u8; 32], session: &str) -> Result<(), Failure> {
    let (mut all, kept) = read(locked)?;
    let Some(on) = all.machine_mut(machine) else { return Ok(()) };
    let mut changed = Vec::new();
    for one in &mut on.devices {
        let named = one.sessions.iter().chain(one.every.iter().flatten()).any(|named| named == session);
        if !named {
            continue;
        }
        one.sessions.retain(|one| one != session);
        if let Some(except) = &mut one.every {
            except.retain(|out| out != session);
        }
        changed.push(one.device);
    }
    if changed.is_empty() {
        return Ok(());
    }
    changed.iter().for_each(|device| on.drop_if_emptied(device));
    all.drop_emptied(machine);
    write(locked, &all, kept)
}

/// `machine` is forgotten: nothing is let in on it any more, into one
/// session or every one.
pub(crate) fn machine_forgotten(locked: &Locked, machine: &[u8; 32]) -> Result<(), Failure> {
    let (mut all, kept) = read(locked)?;
    let before = all.machines.len();
    all.machines.retain(|on| on.machine != *machine);
    if all.machines.len() == before { Ok(()) } else { write(locked, &all, kept) }
}

/// Every device let in, and what the file carries that this release
/// doesn't understand. A file a later release wrote is refused in words,
/// and never written over.
pub(crate) fn read(locked: &Locked) -> Result<(LetInFile, Option<Kept<wire::ChatLetIn>>), Failure> {
    match CHAT_LET_IN.open(locked, FILE.as_ref())? {
        Opened::Missing => Ok((LetInFile::default(), None)),
        Opened::Loaded(Loaded { value, kept }) => Ok((value, Some(kept))),
        Opened::LeftAlone(why) => Err(Failure::Folder(format!(
            "the devices let in were written by a later release ({why}): update yori to let devices in"
        ))),
        Opened::Damaged(why) => Err(Failure::Folder(format!("the devices let in can't be read: {why}"))),
    }
}

fn write(locked: &Locked, all: &LetInFile, kept: Option<Kept<wire::ChatLetIn>>) -> Result<(), Failure> {
    CHAT_LET_IN.save(locked, FILE.as_ref(), all, kept.as_ref()).map(drop)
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
