//! The clients of a home working its chats now: each
//! holds a lock on a file of its own, `chat/clients/<id>`, for as long as
//! it runs, which the system lets go of however it ends. A message one
//! sealed and hasn't seen ordered is that client's to post, seal again or
//! give up while it runs; once it has ended, any client's of the home. A
//! client deletes its file as it ends, and one starting deletes those of
//! clients that died, so the folder holds the running clients' alone.

use super::chat_folder::{ChatFolder, Locked, hex, unhex};
use crate::session_chat::events::Failure;
use std::fs::File;
use std::path::{Path, PathBuf};

const CLIENTS: &str = "clients";

/// A client's id: 16 random bytes, its file named by their hex, so no id
/// read from a chat's state names a path anywhere else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ClientId([u8; 16]);

impl ClientId {
    /// The id made of `bytes`, as a chat's state keeps it.
    pub(crate) fn from_bytes(bytes: [u8; 16]) -> ClientId {
        ClientId(bytes)
    }

    /// Its bytes, as a chat's state keeps them.
    pub(crate) fn bytes(self) -> [u8; 16] {
        self.0
    }

    fn mark(self) -> PathBuf {
        Path::new(CLIENTS).join(hex(&self.0))
    }

    /// Tests only: the id made of `byte`, sixteen times.
    #[cfg(test)]
    pub(crate) fn for_tests(byte: u8) -> ClientId {
        ClientId([byte; 16])
    }

    /// The id a mark's file is named by, if it is one.
    fn of_mark(name: &str) -> Option<ClientId> {
        unhex(name).and_then(|bytes| bytes.try_into().ok()).map(ClientId)
    }
}

/// This client's mark: held for as long as it lives, deleted as it ends.
pub(crate) struct ClientMark {
    id: ClientId,
    home: PathBuf,
    _held: File,
    /// [`ClientMark::end`] deleted it, or tried.
    ended: bool,
}

impl ClientMark {
    /// A new client of the chats of `home`, marked as running; the marks
    /// of clients that ended without deleting theirs (they died) go. Blocks
    /// on the chat folder's lock.
    pub(crate) fn take(home: &Path) -> Result<ClientMark, Failure> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| Failure::Folder(format!("no random numbers for a client: {e}")))?;
        let id = ClientId(bytes);
        let locked = ChatFolder::open(home)?.lock()?;
        sweep(&locked)?;
        let held = locked.hold_mark(&id.mark())?;
        Ok(ClientMark { id, home: home.to_path_buf(), _held: held, ended: false })
    }

    pub(crate) fn id(&self) -> ClientId {
        self.id
    }

    /// The client ends: its file goes, under the folder's lock and before
    /// the file's own lock is let go of, so no client takes it for one
    /// that died while it is still there. Blocks on the folder's lock
    /// (another client's for a moment), so it is called off the async
    /// threads. One that can't be deleted is the next starting client's to
    /// sweep.
    pub(crate) fn end(mut self) {
        if let Ok(locked) = ChatFolder::open(&self.home).and_then(|folder| folder.lock()) {
            let _ = locked.remove(&self.id.mark());
        }
        self.ended = true;
    }
}

impl Drop for ClientMark {
    /// A client that ends without [`ClientMark::end`] (its runner
    /// panicked, or the runtime is shutting down, on an async thread)
    /// never waits for the folder: its file goes if nobody works the folder
    /// now, and is otherwise the next starting client's to sweep.
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        if let Ok(Some(locked)) = ChatFolder::open(&self.home).and_then(|folder| folder.lock_now()) {
            let _ = locked.remove(&self.id.mark());
        }
    }
}

/// Whether the client `id` of this home still runs.
pub(crate) fn is_running(locked: &Locked, id: ClientId) -> Result<bool, Failure> {
    locked.mark_held(&id.mark())
}

/// Deletes every mark nobody holds: of a client that died, or no client's.
fn sweep(locked: &Locked) -> Result<(), Failure> {
    for name in locked.names(CLIENTS.as_ref())? {
        let running = match ClientId::of_mark(&name) {
            Some(id) => is_running(locked, id)?,
            None => false,
        };
        if !running {
            locked.remove(&Path::new(CLIENTS).join(name))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CLIENTS, ClientMark};
    use crate::session_chat::folder::chat_folder::ChatFolder;
    use crate::session_chat::scratch::ScratchHome;

    fn marks(home: &std::path::Path) -> usize {
        std::fs::read_dir(home.join("chat").join(CLIENTS)).map_or(0, |entries| entries.count())
    }

    #[test]
    fn a_clients_mark_goes_as_it_ends_and_one_a_dead_client_left_goes_as_the_next_starts() {
        let home = ScratchHome::new();
        for _ in 0..50 {
            drop(ClientMark::take(&home.0).unwrap());
        }
        assert_eq!(marks(&home.0), 0, "every client that ended took its mark with it");
        // A client that died: its mark is there, held by nobody.
        std::fs::write(home.0.join("chat").join(CLIENTS).join("00112233445566778899aabbccddeeff"), b"").unwrap();
        std::fs::write(home.0.join("chat").join(CLIENTS).join("not a client"), b"").unwrap();
        let running = ClientMark::take(&home.0).unwrap();
        assert_eq!(marks(&home.0), 1, "only the running client's is left");
        drop(running);
        assert_eq!(marks(&home.0), 0);
    }

    #[test]
    fn a_mark_dropped_while_another_client_holds_the_folder_never_waits_and_goes_as_the_next_starts() {
        let home = ScratchHome::new();
        let mark = ClientMark::take(&home.0).unwrap();
        let other = ChatFolder::open(&home.0).unwrap().lock().unwrap();
        // Dropped unended (its runner panicked, or the runtime is going),
        // perhaps on an async thread: it never waits for the folder.
        let (dropped, dropping) = std::sync::mpsc::channel();
        let dropper = std::thread::spawn(move || {
            drop(mark);
            dropped.send(()).unwrap();
        });
        let waited = dropping.recv_timeout(std::time::Duration::from_secs(5));
        drop(other);
        dropper.join().unwrap();
        assert!(waited.is_ok(), "the drop waited for the folder's lock");
        assert_eq!(marks(&home.0), 1, "its mark is left, held by nobody");
        let running = ClientMark::take(&home.0).unwrap();
        assert_eq!(marks(&home.0), 1, "only the running client's is left");
        drop(running);
    }

    #[test]
    fn a_mark_named_in_upper_case_is_no_clients_and_goes() {
        let home = ScratchHome::new();
        drop(ClientMark::take(&home.0).unwrap());
        std::fs::write(home.0.join("chat").join(CLIENTS).join("00112233445566778899AABBCCDDEEFF"), b"").unwrap();
        let running = ClientMark::take(&home.0).unwrap();
        assert_eq!(marks(&home.0), 1, "only the running client's is left");
        drop(running);
    }
}
