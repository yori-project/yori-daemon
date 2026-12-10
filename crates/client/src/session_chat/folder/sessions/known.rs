//! The devices a home knows in a session:
//! `machines/<machine>/<session>/known`, the chat
//! it was last in and the devices it saw there from what MLS
//! authenticated (the members when it joined, every device an add it took
//! put in, less every device a commit it took removed), and the devices a
//! person here accepted, each for the chat its welcome was to. Replaced,
//! not added to, as the home joins or opens a later chat; written before
//! the chat's state in the step that changed it. What the continuity rule
//! reads ([`super::super::super::work::continuity`]).
//!
//! A file that can't be read is moved aside, with why beside it, and the
//! home knows nobody there (it offers the next welcome); a later release's
//! is refused in words, and what one wrote that this release doesn't
//! understand is written back with each change.

pub(in crate::session_chat::folder) mod file;

use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat_file::{Loaded, Opened};
use crate::session_chat::folder::chat_folder::Locked;
use crate::session_chat::folder::sessions::session_files::SessionFiles;
use crate::wire::yori::files::m1 as wire;
use file::CHAT_KNOWN;
use std::path::PathBuf;
use yori_proto::keeping::Kept;

/// The file, in the session's folder.
const KNOWN_FILE: &str = "known";

/// The devices this home knows in a session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Known {
    /// The chat this home was last in, by its id.
    pub(crate) chat: Vec<u8>,
    /// The devices it saw there.
    pub(crate) devices: Vec<[u8; 32]>,
    /// The devices a person here accepted, by the chat each one's welcome
    /// was to.
    pub(crate) accepted: Vec<Accepted>,
}

/// The devices a person here accepted for one chat: the chat their
/// welcomes were to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Accepted {
    pub(crate) chat: Vec<u8>,
    pub(crate) devices: Vec<[u8; 32]>,
}

impl Known {
    /// What `files` keep; none known before the home was in a chat there.
    pub(crate) fn read(locked: &Locked, files: &SessionFiles) -> Result<Known, Failure> {
        Ok(load(locked, files)?.0)
    }

    /// Whether a person here accepted `device` for the chat `chat`.
    pub(crate) fn accepted(&self, chat: &[u8], device: &[u8; 32]) -> bool {
        self.accepted.iter().any(|accepted| accepted.chat == chat && accepted.devices.contains(device))
    }
}

/// What `files` keep, and what the file carries that this release doesn't
/// understand.
fn load(locked: &Locked, files: &SessionFiles) -> Result<(Known, Option<Kept<wire::ChatKnown>>), Failure> {
    let path = known_file(files);
    match CHAT_KNOWN.open(locked, &path)? {
        Opened::Missing => Ok((Known::default(), None)),
        Opened::Loaded(Loaded { value, kept }) => Ok((value, Some(kept))),
        Opened::LeftAlone(why) => Err(Failure::Folder(format!(
            "this session's known devices were written by a later release ({why}): update yori to open them"
        ))),
        Opened::Damaged(why) => {
            locked.set_aside(&path, &why)?;
            Ok((Known::default(), None))
        }
    }
}

fn save(
    locked: &Locked,
    files: &SessionFiles,
    known: &Known,
    kept: Option<Kept<wire::ChatKnown>>,
) -> Result<(), Failure> {
    CHAT_KNOWN.save(locked, &known_file(files), known, kept.as_ref()).map(drop)
}

/// This home is in the chat `chat` now, with `devices` in it (joining
/// it, the members in its welcome; opening it, itself): what it knows is
/// replaced, keeping the acceptances for that chat.
pub(crate) fn known_now(
    locked: &Locked,
    files: &SessionFiles,
    chat: &[u8],
    devices: Vec<[u8; 32]>,
) -> Result<(), Failure> {
    let (mut known, kept) = load(locked, files)?;
    known.accepted.retain(|accepted| accepted.chat == chat);
    let known = Known { chat: chat.to_vec(), devices, accepted: known.accepted };
    save(locked, files, &known, kept)
}

/// A commit this home took in the chat `chat` put `added` in and took
/// `removed` out: known accordingly, when it is the chat it knows.
pub(crate) fn known_changed(
    locked: &Locked,
    files: &SessionFiles,
    chat: &[u8],
    (added, removed): (&[[u8; 32]], &[[u8; 32]]),
) -> Result<(), Failure> {
    let (mut known, kept) = load(locked, files)?;
    if known.chat != chat || (added.is_empty() && removed.is_empty()) {
        return Ok(());
    }
    known.devices.retain(|device| !removed.contains(device));
    known.devices.extend(added.iter().filter(|device| !known.devices.contains(device)).copied().collect::<Vec<_>>());
    save(locked, files, &known, kept)
}

/// A person here accepted `device`'s welcome into the chat `chat`.
pub(crate) fn known_accepted(
    locked: &Locked,
    files: &SessionFiles,
    chat: &[u8],
    device: [u8; 32],
) -> Result<(), Failure> {
    let (mut known, kept) = load(locked, files)?;
    if known.accepted(chat, &device) {
        return Ok(());
    }
    match known.accepted.iter_mut().find(|accepted| accepted.chat == chat) {
        Some(accepted) => accepted.devices.push(device),
        None => known.accepted.push(Accepted { chat: chat.to_vec(), devices: vec![device] }),
    }
    save(locked, files, &known, kept)
}

fn known_file(files: &SessionFiles) -> PathBuf {
    files.folder().join(KNOWN_FILE)
}
