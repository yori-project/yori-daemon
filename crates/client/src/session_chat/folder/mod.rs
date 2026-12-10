//! The home's chat folder, `YORI_HOME/chat/`: a 0700
//! folder of 0600 files that only clients open, never a daemon.
//!
//! - [`chat_folder`]: the folder and its lock; [`clients`], the clients
//!   working it now; [`chat_file`], each kind of file it holds as bytes.
//! - [`chat`]: this home's side of its chats, as the chat crate's stores:
//!   the chat key, each chat's MLS state and what this crate must not lose
//!   between two steps, key packages, sent counters.
//! - [`kept_chat`]: the chat as this home keeps it of each session, how
//!   it is read, the messages it gave up with a chat's state, and how long
//!   it is kept.
//! - [`sessions`]: what belongs to one session of one machine, and the
//!   devices this home's clients let in, which they add.

pub(crate) mod chat;
pub(crate) mod chat_file;
pub(crate) mod chat_folder;
pub(crate) mod clients;
pub(crate) mod kept_chat;
pub(crate) mod sessions;

use yori_proto::keeping::FileKind;

/// The chat folder's kinds of file as they lie on disk, for a daemon's
/// hand-over to check, which never opens them otherwise.
pub(crate) fn file_kinds() -> Vec<FileKind> {
    vec![
        chat::chat_state::file::file_kind(),
        sessions::let_in::file::file_kind(),
        sessions::chats_record::file::file_kind(),
        sessions::known::file::file_kind(),
        sessions::session_files::cannot_follow::file_kind(),
        kept_chat::kept::file::file_kind(),
        kept_chat::stillborn::file::file_kind(),
    ]
}
