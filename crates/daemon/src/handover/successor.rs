//! What this build speaks and reads, said once: the kinds of file each
//! schema and its reader declare, the features this build knows of each,
//! and the protocol and holder majors it speaks. A hand-over's successor
//! says it from here, and a running daemon checks the files on disk by
//! the same kinds.

use crate::connect_holder;
use crate::state;
use crate::{chat_relay, history, structure};
use yori_proto::Successor;
use yori_proto::keeping::FileKind;
use yori_proto::major::SPOKEN;

/// Kinds of file a successor needn't read: a release without one ignores the
/// file, and no terminal is worse for it. Leaving one out of [`file_kinds`]
/// keeps a hand-over back to that release possible.
pub const NEEDED_BY_NO_SUCCESSOR: [&str; 1] = ["setup"];

/// Every kind of file in a home this build reads: the daemon's own, and
/// `clients'`, which only clients open (the chat folder's).
pub fn file_kinds(clients: &[FileKind]) -> Vec<FileKind> {
    let mut kinds: Vec<FileKind> = state::file_kinds().into();
    kinds.extend([structure::file_kind(), history::file_kind(), yori_net::trust::file_kind()]);
    kinds.extend(chat_relay::file_kinds());
    kinds.extend(clients.iter().cloned());
    kinds
}

/// This build, release `release` and build `build`, as the successor of a
/// hand-over, reading `clients'` kinds of file too.
pub fn this_build_as_successor(release: &str, build: &str, clients: &[FileKind]) -> Successor {
    Successor {
        release: release.into(),
        build: build.into(),
        protocol_majors: (SPOKEN.lowest..=SPOKEN.highest).collect(),
        holder_majors: connect_holder::spoken_majors().collect(),
        files: file_kinds(clients).iter().map(FileKind::reading).collect(),
    }
}
