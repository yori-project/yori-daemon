//! What can go wrong, as the app needs to tell it apart.

use std::fmt;
use std::path::PathBuf;

/// Why a request didn't happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No daemon runs and `yori`, which starts one, isn't where the app
    /// looks.
    NotInstalled,
    /// No daemon could be reached or started, and why.
    NoDaemon(String),
    /// Another machine answered nothing at any of its addresses, each dial
    /// timing out: it is off, asleep or out of reach, not failing. What each
    /// address did.
    NoAnswer(String),
    /// The daemon refused, in its words (or the machine's git did, run
    /// there for a git call). Nothing changed. Only ever an answer from
    /// the machine: what this crate finds wrong before it sends, and an
    /// answer it can't read, is [`Error::NotAnswered`].
    Refused(String),
    /// The daemon said nothing is at the path a folder listing or a file
    /// read named, as a value, never read from its words: the system found
    /// no file or folder at it (absolute, a relative path joined to the
    /// daemon's home). Only from [`crate::Client::list_folder`] and
    /// [`crate::Client::read_file`], and only from a daemon that lists
    /// `not-there`: an older one's refusal of the same is
    /// [`Error::Refused`], in its words. A caller marks missing what the
    /// request it sent was about, never by comparing this path with its
    /// own: the daemon's may be joined to home or resolved otherwise.
    NotThere(PathBuf),
    /// The daemon gave nothing to go on, and why: it was never asked (it
    /// is too old for the request, the request isn't one that can be
    /// made or put on the wire, the machine isn't answering), or what it
    /// sent back wasn't an answer to it. Never the daemon's own refusal:
    /// a caller that offers something only after the daemon said no
    /// (forcing a worktree's removal) doesn't offer it after this.
    NotAnswered(String),
    /// The connection to the daemon ended before the answer came (it is
    /// restarting): whether it happened isn't known. Ask again.
    Disconnected,
    /// Too much is already waiting to be sent to the daemon (an
    /// attachment's calls queue at most [`crate::Attachment::QUEUE`]):
    /// nothing was queued. Try again once events have been read.
    Busy,
    /// The client has shut down, or the attachment has ended.
    Closed,
    /// Another machine refused this home's key, saying why: it no longer
    /// trusts it (or never did). The client stops trying to reach it.
    NotTrusted(String),
    /// Another machine isn't answering, and this terminal has been given
    /// as many keys since as it takes then (64 KiB): these weren't sent. The
    /// pane says so.
    KeysNotSent,
    /// This client holds a daemonless home directly (no local `yori daemon`
    /// runs on this device), so local-daemon-only actions are unavailable.
    NoLocalDaemon,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotInstalled => f.write_str("`yori` isn't installed: run `just install`"),
            Error::NoDaemon(why) | Error::NoAnswer(why) => write!(f, "can't reach the daemon: {why}"),
            Error::Refused(why) | Error::NotAnswered(why) => f.write_str(why),
            Error::NotThere(path) => write!(f, "there is nothing at {}", path.display()),
            Error::Disconnected => f.write_str("the daemon went away before it answered"),
            Error::Busy => f.write_str("too much is waiting to be sent to the daemon"),
            Error::Closed => f.write_str("the client has shut down"),
            Error::NotTrusted(why) => f.write_str(why),
            Error::KeysNotSent => f.write_str("not connected: keys not sent"),
            Error::NoLocalDaemon => f.write_str("this device runs no local daemon"),
        }
    }
}

impl std::error::Error for Error {}
