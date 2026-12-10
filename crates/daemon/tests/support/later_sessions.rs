//! A sessions file that only a later release of its file major reads: the
//! one this release wrote, made to require a feature it lacks, so a daemon
//! of this release leaves it alone and holds none of its sessions. One a
//! later release wrote by hand, its parts at field numbers or of kinds this
//! release doesn't have. And a session none of whose terminals runs, so
//! that file alone brings it back.

use super::{eventually, holds};
use prost::encoding::{WireType, encode_key, encode_varint};
use std::path::Path;
use std::time::Duration;
use yori_daemon::state;

/// A field number no schema of this release has.
pub const LATER_FIELD: u32 = 99;

/// What a later release's starter holds, to find it in a file.
pub const LATER_STARTER: &str = "a later release's starter";

/// A later release's sessions file: session `session` called `name`, with
/// one entry, `entry` (an exited one with `ended`), whose starter is of a
/// kind this release doesn't know: kept whole, never acted on.
pub fn later_sessions(session: u64, name: &str, entry: u64, ended: bool) -> Vec<u8> {
    let starter = bytes(LATER_FIELD, LATER_STARTER.as_bytes());
    let mut terminal = [number(1, entry), number(2, 1), bytes(4, b"cat"), bytes(9, &starter)].concat();
    if ended {
        terminal.extend(bytes(7, &[number(2, 1), number(3, 80), number(4, 24)].concat()));
    }
    let record = [number(1, session), bytes(2, name.as_bytes()), bytes(3, &terminal)].concat();
    file_of(bytes(2, &record))
}

/// A state file of this file major holding `body`.
pub fn file_of(body: Vec<u8>) -> Vec<u8> {
    let mut file = state::FILE_MAJOR.to_be_bytes().to_vec();
    file.extend(body);
    file
}

/// Field `field` of a message, a varint.
pub fn number(field: u32, value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    encode_key(field, WireType::Varint, &mut out);
    encode_varint(value, &mut out);
    out
}

/// Field `field` of a message, its bytes length-delimited.
pub fn bytes(field: u32, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_key(field, WireType::LengthDelimited, &mut out);
    encode_varint(value.len() as u64, &mut out);
    out.extend(value);
    out
}

/// A feature no release has.
const LATER_FEATURE: &str = "a-later-feature";

/// Make `home`'s sessions file require a feature this release lacks, as a
/// later release of its file major may write it. The file as it was is
/// given back, for the test to put back when that later release runs.
pub fn needing_a_later_feature(home: &Path) -> Vec<u8> {
    let path = state::sessions_file(home);
    let readable = std::fs::read(&path).unwrap();
    // Field 1 of the body is `required`: one more of it after the rest is
    // one more feature, wherever it is.
    std::fs::write(&path, [readable.as_slice(), &bytes(1, LATER_FEATURE.as_bytes())].concat()).unwrap();
    readable
}

/// Wait until `home`'s files say every terminal of session `session` has
/// ended: the sessions file lists each exited, and no terminal record
/// names one, so a daemon that starts brings none of them back running.
pub async fn until_ended_on_disk(home: &Path, session: u64, within: Duration) {
    eventually(within, async || {
        let sessions = state::load_sessions(home).unwrap().value().map(|file| file.sessions).unwrap_or_default();
        let terminals: Vec<_> = sessions.into_iter().filter(|s| s.id == session).flat_map(|s| s.terminals).collect();
        let records = state::load_terminals(home).unwrap().value().map(|(file, _)| file.records).unwrap_or_default();
        let recorded = records.iter().any(|r| r.session.as_ref().is_some_and(|s| s.session == session));
        holds(!terminals.is_empty() && terminals.iter().all(|t| t.ended.is_some()) && !recorded)
    })
    .await
    .unwrap_or_else(|()| panic!("session {session:016x}'s terminals never ended on disk"));
}

/// The id of a later release's terminal a sessions file keeps whole, far
/// past any a test's daemon gives.
pub const KEPT_WHOLE: u64 = 0x7777;

/// Give session `session` of `home`'s sessions file a later release's
/// terminal, [`KEPT_WHOLE`], beside its own, as that release may write it:
/// one this release keeps whole and never runs or lists, so the session
/// is there while the file keeps it.
pub fn with_a_later_terminal_kept_whole(home: &Path, session: u64) {
    let ours = state::load_sessions(home).unwrap().value().unwrap();
    let record = ours.sessions.into_iter().find(|s| s.id == session).expect("the session is in the file");
    std::fs::write(state::sessions_file(home), later_sessions(session, &record.name, KEPT_WHOLE, false)).unwrap();
    let state::Loaded::Read { mut value, mut kept } = state::load_sessions(home).unwrap() else { panic!("unread") };
    value.sessions[0].terminals.extend(record.terminals);
    state::save_sessions(home, &value, &mut kept).unwrap();
}
