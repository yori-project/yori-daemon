//! The token a terminal's program carries, read from the processes
//! themselves: for a holder that never says it (one of legacy), whose
//! terminal has no record.

use super::{CONFIRM, Session, platform};

/// The token terminal program `pid` carries, each process's read with
/// `read` ([`super::token_of`], but for tests). First its own environment,
/// read again after each of [`CONFIRM`] while it reads as none (a process
/// in the middle of an exec reads so for a moment); failing that, the one
/// token the other processes of its Unix session carry. `None` if none of
/// them carries one, or they carry different ones.
pub fn token_of_program(pid: u32, read: &mut dyn FnMut(u32) -> Option<String>) -> Option<String> {
    let mut token = read(pid);
    for wait in CONFIRM {
        if token.is_some() {
            break;
        }
        std::thread::sleep(wait);
        token = read(pid);
    }
    token.or_else(|| carried_in_session(pid, read))
}

/// The one token the processes of program `pid`'s Unix session, but the
/// program, carry.
fn carried_in_session(pid: u32, read: &mut dyn FnMut(u32) -> Option<String>) -> Option<String> {
    let session = Session::of_program(pid);
    let mut carried = platform::pids().into_iter().filter(|&p| p != pid && session.has(p)).filter_map(read);
    let token = carried.next()?;
    carried.all(|other| other == token).then_some(token)
}
