//! Where the chat folder keeps what belongs to one session of one
//! machine: `machines/<machine's device key>/<session id>/`, both in
//! hex. In it: `kept/` (the chat as this home keeps it,
//! [`crate::session_chat::folder::kept_chat::kept`]), `chat` (the id of the chat this home holds state for
//! there), `waiting` (this home gave key packages and hasn't been let in
//! since; never read to guess that a welcome comes: the machine says
//! `Joining`), `cannot-follow` (what this home can't follow, until the
//! machine took it out of the chat) and
//! `gone` (when the session was
//! first known to have ended, [`crate::session_chat::folder::kept_chat::retention`]).

use crate::chat::CannotFollow;
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat_folder::{ChatFolder, Locked, hex, unhex};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use yori_net::file_format::FileFormat;

/// What the mark that this home can't follow a chat starts with: format
/// 1, the only one there has been.
const MARK_FORMAT: FileFormat =
    FileFormat { magic: b"yoricant", writes: 1, reads: 1..=1, what: "what this home can't follow" };

/// That this home can't follow a chat: which, the epoch it tells the
/// machine, why, and the order of the item it gave the chat up at (what
/// it set aside is shown after it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CannotFollowMark {
    pub(crate) chat: Vec<u8>,
    pub(crate) epoch: u64,
    pub(crate) why: CannotFollow,
    pub(crate) at: u64,
}

/// The folder of every machine's sessions.
pub(crate) const MACHINES: &str = "machines";

/// A session's files in the chat folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionFiles {
    folder: PathBuf,
}

impl SessionFiles {
    /// The files of `session` on the machine with the device key `machine`.
    pub(crate) fn of(machine: &[u8; 32], session: &str) -> SessionFiles {
        SessionFiles { folder: machine_folder(machine).join(hex(session.as_bytes())) }
    }

    /// The files in `folder`, a session's folder found in the chat folder.
    pub(crate) fn in_folder(folder: PathBuf) -> SessionFiles {
        SessionFiles { folder }
    }

    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }

    pub(crate) fn kept(&self) -> PathBuf {
        self.folder.join("kept")
    }

    pub(crate) fn gone(&self) -> PathBuf {
        self.folder.join("gone")
    }

    fn chat(&self) -> PathBuf {
        self.folder.join("chat")
    }

    fn waiting(&self) -> PathBuf {
        self.folder.join("waiting")
    }

    fn cannot_follow(&self) -> PathBuf {
        self.folder.join("cannot-follow")
    }

    /// The id of the chat this home holds state for in the session.
    pub(crate) fn held_chat(&self, locked: &Locked) -> Result<Option<Vec<u8>>, Failure> {
        locked.read(&self.chat())
    }

    pub(crate) fn hold_chat(&self, locked: &Locked, id: &[u8]) -> Result<(), Failure> {
        locked.write(&self.chat(), id)
    }

    pub(crate) fn hold_no_chat(&self, locked: &Locked) -> Result<(), Failure> {
        locked.remove(&self.chat())
    }

    /// Whether this home gave key packages for the session's chat and
    /// hasn't been let in since.
    pub(crate) fn is_waiting(&self, locked: &Locked) -> Result<bool, Failure> {
        Ok(locked.read(&self.waiting())?.is_some())
    }

    pub(crate) fn wait(&self, locked: &Locked) -> Result<(), Failure> {
        locked.write(&self.waiting(), &[])
    }

    pub(crate) fn wait_no_more(&self, locked: &Locked) -> Result<(), Failure> {
        locked.remove(&self.waiting())
    }

    /// This home can't follow the chat `mark` names, and gave it up as it
    /// says: the machine is to be told, until it has taken this home out
    /// of the chat. Written before anything else of the give-up.
    pub(crate) fn mark_cannot_follow(&self, locked: &Locked, mark: &CannotFollowMark) -> Result<(), Failure> {
        let body = postcard::to_stdvec(mark).map_err(|e| Failure::Folder(e.to_string()))?;
        locked.write(&self.cannot_follow(), &MARK_FORMAT.frame(&body))
    }

    /// What this home can't follow, while the machine is to be told.
    pub(crate) fn cannot_follow_mark(&self, locked: &Locked) -> Result<Option<CannotFollowMark>, Failure> {
        let Some(bytes) = locked.read(&self.cannot_follow())? else { return Ok(None) };
        let unreadable =
            |why: &dyn std::fmt::Display| Failure::Folder(format!("what this home can't follow can't be read: {why}"));
        let body = MARK_FORMAT.unframe(&bytes).map_err(|e| unreadable(&format!("{e:?}")))?.body;
        postcard::from_bytes(body).map(Some).map_err(|e| unreadable(&e))
    }

    /// What this home can't follow of the chat `chat`, while the machine
    /// is to be told.
    pub(crate) fn cannot_follow_of(&self, locked: &Locked, chat: &[u8]) -> Result<Option<CannotFollowMark>, Failure> {
        Ok(self.cannot_follow_mark(locked)?.filter(|mark| mark.chat == chat))
    }

    /// The machine took this home out of the chat, or the chat is gone:
    /// nothing more to tell.
    pub(crate) fn followed_again(&self, locked: &Locked) -> Result<(), Failure> {
        locked.remove(&self.cannot_follow())
    }
}

/// The folder of the sessions of one machine.
pub(crate) fn machine_folder(machine: &[u8; 32]) -> PathBuf {
    PathBuf::from(MACHINES).join(hex(machine))
}

/// The files of every session of `machine` the chat folder holds.
pub(crate) fn sessions_of(locked: &Locked, machine: &[u8; 32]) -> Result<Vec<SessionFiles>, Failure> {
    let folder = machine_folder(machine);
    Ok(locked.names(&folder)?.into_iter().map(|name| SessionFiles::in_folder(folder.join(name))).collect())
}

/// The sessions of `machine` whose chat `home` holds: every session it
/// keeps files of (a client of the home opened its chat there) whose end
/// it hasn't learned. By id, as kept.
pub(crate) fn sessions_held(home: &Path, machine: &[u8; 32]) -> Result<Vec<String>, Failure> {
    if !ChatFolder::exists(home) {
        return Ok(Vec::new());
    }
    let locked = ChatFolder::open(home)?.lock()?;
    let folder = machine_folder(machine);
    let mut held = Vec::new();
    for name in locked.names(&folder)? {
        let Some(session) = unhex(&name).and_then(|id| String::from_utf8(id).ok()) else { continue };
        if locked.read(&SessionFiles::in_folder(folder.join(&name)).gone())?.is_none() {
            held.push(session);
        }
    }
    Ok(held)
}

/// A session's files, with the machine and session they are of.
pub(crate) struct KeptSession {
    pub(crate) machine: [u8; 32],
    pub(crate) session: String,
    pub(crate) files: SessionFiles,
}

/// Every session the chat folder keeps files of.
pub(crate) fn every_session(locked: &Locked) -> Result<Vec<KeptSession>, Failure> {
    let mut all = Vec::new();
    for machine_name in locked.names(MACHINES.as_ref())? {
        let Some(machine) = unhex(&machine_name).and_then(|key| <[u8; 32]>::try_from(key).ok()) else { continue };
        let folder = Path::new(MACHINES).join(&machine_name);
        for name in locked.names(&folder)? {
            let Some(session) = unhex(&name).and_then(|id| String::from_utf8(id).ok()) else { continue };
            all.push(KeptSession { machine, session, files: SessionFiles::in_folder(folder.join(name)) });
        }
    }
    Ok(all)
}
