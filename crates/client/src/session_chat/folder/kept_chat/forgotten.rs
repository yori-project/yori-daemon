//! The machines this home forgot: `forgotten/<machine>`
//! says when, in milliseconds since 1970. A client that began its work on
//! a session's chat before then keeps nothing more of that machine: every
//! step it takes there is refused, so a chat left running as its machine
//! is forgotten never writes its session's folder again. One that began
//! after works as any other: the machine was dialed again, and its mark
//! goes once this home's daemon is read to dial it.

use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat_folder::{Locked, hex, unhex};
use std::path::{Path, PathBuf};
use yori_chat::Time;

/// The folder of the marks.
const FORGOTTEN: &str = "forgotten";

/// `machine` is forgotten now.
pub(crate) fn mark(locked: &Locked, machine: &[u8; 32], now: Time) -> Result<(), Failure> {
    locked.write(&mark_of(machine), &now.unix_millis().to_be_bytes())
}

/// Whether `machine` was forgotten at or after `began`, when a client
/// began its work on one of its sessions' chats. A mark that can't be
/// read refuses: it was written, and nothing says when.
pub(crate) fn since_began(locked: &Locked, machine: &[u8; 32], began: Time) -> Result<bool, Failure> {
    let Some(bytes) = locked.read(&mark_of(machine))? else { return Ok(false) };
    Ok(<[u8; 8]>::try_from(bytes.as_slice()).map_or(true, |at| u64::from_be_bytes(at) >= began.unix_millis()))
}

/// The marks of the machines `dialed` says this home dials again, made
/// before `began`: a client began after, and read its daemon after that,
/// so each was dialed again since it was forgotten.
pub(crate) fn dialed_again(locked: &Locked, dialed: impl Fn(&[u8; 32]) -> bool, began: Time) -> Result<(), Failure> {
    for name in locked.names(Path::new(FORGOTTEN))? {
        let Some(machine) = unhex(&name).and_then(|key| <[u8; 32]>::try_from(key).ok()) else { continue };
        if dialed(&machine) && !since_began(locked, &machine, began)? {
            locked.remove(&mark_of(&machine))?;
        }
    }
    Ok(())
}

fn mark_of(machine: &[u8; 32]) -> PathBuf {
    Path::new(FORGOTTEN).join(hex(machine))
}

#[cfg(test)]
mod tests {
    use super::{dialed_again, mark, since_began};
    use crate::session_chat::folder::chat_folder::ChatFolder;
    use crate::session_chat::scratch::ScratchHome;
    use yori_chat::Time;

    #[test]
    fn a_mark_refuses_a_client_that_began_before_it_and_goes_once_the_machine_is_dialed_again_after() {
        let home = ScratchHome::new();
        let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
        let (machine, other) = ([7; 32], [8; 32]);
        mark(&locked, &machine, Time::from_unix_millis(100)).unwrap();
        assert!(since_began(&locked, &machine, Time::from_unix_millis(100)).unwrap(), "began as it was forgotten");
        assert!(!since_began(&locked, &machine, Time::from_unix_millis(101)).unwrap(), "began after");
        assert!(!since_began(&locked, &other, Time::from_unix_millis(0)).unwrap(), "never forgotten");
        // Not dialed, or read by a client that began before the mark: kept.
        dialed_again(&locked, |_| false, Time::from_unix_millis(101)).unwrap();
        dialed_again(&locked, |_| true, Time::from_unix_millis(100)).unwrap();
        assert!(since_began(&locked, &machine, Time::from_unix_millis(0)).unwrap());
        dialed_again(&locked, |key| *key == machine, Time::from_unix_millis(101)).unwrap();
        assert!(!since_began(&locked, &machine, Time::from_unix_millis(0)).unwrap(), "dialed again since");
    }
}
