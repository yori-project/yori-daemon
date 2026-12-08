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
//! home knows nobody there (it offers the next welcome); a newer build's is
//! refused in words.

use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat_folder::Locked;
use crate::session_chat::folder::sessions::session_files::SessionFiles;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use yori_net::file_format::{FileFormat, NotThisFormat};

/// What a session's known devices start with: format 1, the only one.
const FORMAT: FileFormat =
    FileFormat { magic: b"yoriknow", writes: 1, reads: 1..=1, what: "a session's known devices" };

/// The file, in the session's folder.
const KNOWN_FILE: &str = "known";

/// The devices this home knows in a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Known {
    /// The chat this home was last in, by its id.
    pub(crate) chat: Vec<u8>,
    /// The devices it saw there.
    pub(crate) devices: Vec<[u8; 32]>,
    /// The devices a person here accepted, each for the chat its welcome
    /// was to.
    pub(crate) accepted: Vec<Accepted>,
}

/// A device a person here accepted, for the chat its welcome was to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Accepted {
    pub(crate) chat: Vec<u8>,
    pub(crate) device: [u8; 32],
}

impl Known {
    /// What `files` keep; none known before the home was in a chat there.
    pub(crate) fn read(locked: &Locked, files: &SessionFiles) -> Result<Known, Failure> {
        let path = known_file(files);
        let Some(bytes) = locked.read(&path)? else { return Ok(Known::default()) };
        let decoded = FORMAT.unframe(&bytes).and_then(|framed| {
            postcard::from_bytes(framed.body).map_err(|e| NotThisFormat::Unreadable(format!("it doesn't decode: {e}")))
        });
        match decoded {
            Ok(known) => Ok(known),
            Err(NotThisFormat::Newer(format)) => Err(Failure::Folder(format!(
                "this session's known devices were written by a newer yori (format {format}): update yori to open them"
            ))),
            Err(NotThisFormat::Unreadable(why)) => {
                locked.set_aside(&path, &why)?;
                Ok(Known::default())
            }
        }
    }

    /// Whether a person here accepted `device` for the chat `chat`.
    pub(crate) fn accepted(&self, chat: &[u8], device: &[u8; 32]) -> bool {
        self.accepted.iter().any(|accepted| accepted.chat == chat && accepted.device == *device)
    }

    fn write(&self, locked: &Locked, files: &SessionFiles) -> Result<(), Failure> {
        let body = postcard::to_stdvec(self).map_err(|e| Failure::Folder(e.to_string()))?;
        locked.write(&known_file(files), &FORMAT.frame(&body))
    }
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
    let mut known = Known::read(locked, files)?;
    known.accepted.retain(|accepted| accepted.chat == chat);
    let known = Known { chat: chat.to_vec(), devices, accepted: known.accepted };
    known.write(locked, files)
}

/// A commit this home took in the chat `chat` put `added` in and took
/// `removed` out: known accordingly, when it is the chat it knows.
pub(crate) fn known_changed(
    locked: &Locked,
    files: &SessionFiles,
    chat: &[u8],
    (added, removed): (&[[u8; 32]], &[[u8; 32]]),
) -> Result<(), Failure> {
    let mut known = Known::read(locked, files)?;
    if known.chat != chat || (added.is_empty() && removed.is_empty()) {
        return Ok(());
    }
    known.devices.retain(|device| !removed.contains(device));
    known.devices.extend(added.iter().filter(|device| !known.devices.contains(device)).copied().collect::<Vec<_>>());
    known.write(locked, files)
}

/// A person here accepted `device`'s welcome into the chat `chat`.
pub(crate) fn known_accepted(
    locked: &Locked,
    files: &SessionFiles,
    chat: &[u8],
    device: [u8; 32],
) -> Result<(), Failure> {
    let mut known = Known::read(locked, files)?;
    if known.accepted(chat, &device) {
        return Ok(());
    }
    known.accepted.push(Accepted { chat: chat.to_vec(), device });
    known.write(locked, files)
}

fn known_file(files: &SessionFiles) -> PathBuf {
    files.folder().join(KNOWN_FILE)
}
