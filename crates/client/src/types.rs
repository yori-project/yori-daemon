//! The client's own types: what the app sees of sessions, terminals,
//! members and an attachment's events. None of them is `yori-proto`'s, so
//! a protocol change stays inside this crate.

mod checked_end;
mod control;
mod event;
mod exec;
mod feature;
mod machine;
mod machine_state;
mod nearby;
mod pairing;
mod terminal;

pub use checked_end::{CheckedEnd, PersonId, Watcher};
pub use control::{ControlHow, ControlMove, Person};
pub use event::{AskEnd, Event};
pub use exec::{Exec, ExecOutput};
pub use feature::Feature;
pub use machine::{
    GivenSession, Gives, MAX_SSH_ADDRESS, Machine, MachineRelay, SshAddress, ThisMachine, seen_changes, seen_words,
};
pub use machine_state::{DirectPaths, MachineState, Path};
pub use nearby::{Nearby, NearbyEvent};
pub use pairing::{Code, PairPeer, PairWith, PairingEvent};
pub use terminal::{Agent, Program, Terminal, TerminalState};

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use yori_proto::Conversation;

/// A terminal's size in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Size {
    /// Columns, across.
    pub cols: u16,
    /// Rows, down.
    pub rows: u16,
}

impl Size {
    /// `cols` × `rows`.
    pub fn new(cols: u16, rows: u16) -> Size {
        Size { cols, rows }
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}×{}", self.cols, self.rows)
    }
}

/// Which session, stable for its life on its machine. Opaque: compare it,
/// show it, keep it (`as_str`, `new`), never take it apart.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(Arc<str>);

/// Which terminal, stable for its life on its machine. Opaque, as
/// [`SessionId`]: the app keeps it in `layout.json` with
/// [`TerminalId::as_str`] and reads it back with [`TerminalId::new`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TerminalId(Arc<str>);

macro_rules! text_id {
    ($id:ident) => {
        impl $id {
            /// An id from what [`Self::as_str`] gave, say read back from a file.
            pub fn new(text: impl Into<String>) -> $id {
                $id(Arc::from(text.into()))
            }

            /// The id as text, to keep and give back to [`Self::new`].
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $id {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

text_id!(SessionId);
text_id!(TerminalId);

/// A member of a session, as one of its connections is known to the
/// daemon. Opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MemberId(pub(crate) u64);

#[cfg(feature = "test-hooks")]
impl MemberId {
    /// Tests only: a member id, for a [`Member`] a test lists itself.
    pub fn for_tests(id: u64) -> MemberId {
        MemberId(id)
    }
}

/// What a member may do in a session (product.md, Role).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    /// Watch.
    Viewer,
    /// Watch, and drive when given control.
    Editor,
    /// Everything.
    Owner,
}

/// The fingerprint of a member's device key: a label to
/// tell two members of one name apart, never what proves who anyone is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint(pub(crate) [u8; 8]);

impl Fingerprint {
    /// The fingerprint `text` writes as 16 hex digits, spaces anywhere
    /// (`4f2c 91d0 77ab a91e`, as [`fmt::Display`] writes it); anything
    /// else is `None`.
    pub fn parse(text: &str) -> Option<Fingerprint> {
        let digits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        if digits.len() != 16 || !digits.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        let mut bytes = [0u8; 8];
        for (i, pair) in digits.chunks(2).enumerate() {
            bytes[i] = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        }
        Some(Fingerprint(bytes))
    }

    /// Its first and last four hex digits: `4f2c…a91e`.
    pub fn short(&self) -> String {
        let hex = self.hex();
        format!("{}…{}", &hex[..4], &hex[12..])
    }

    /// Its 16 hex digits, without spaces: `4f2c91d077aba91e`.
    pub fn hex(&self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

impl fmt::Display for Fingerprint {
    /// `4f2c 91d0 77ab a91e`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, pair) in self.0.chunks(2).enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{:02x}{:02x}", pair[0], pair[1])?;
        }
        Ok(())
    }
}

/// A person (or device) in a session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Member {
    /// Which member, while their connection lasts.
    pub id: MemberId,
    /// Their name: the one they said hello with on this machine's own
    /// socket; over the network, the name their key has in this machine's
    /// trust store, never what they say.
    pub name: String,
    /// The fingerprint of the key their connection proved; `None` on this
    /// machine's own socket.
    pub fingerprint: Option<Fingerprint>,
    /// What they may do in the session.
    pub role: Role,
    /// You: this client's own person (D26), as the daemon says from
    /// protocol 20: every window of this machine's owners
    /// to one of them, a member's own key's windows to that member. From
    /// an older daemon, as this crate can tell: this connection, or both
    /// owners.
    pub is_you: bool,
    /// Whom a checked end from this connection counts them as, and what
    /// it calls them, as the daemon sent it in this listing: `None` from a
    /// daemon before [`Feature::CheckedEnd`], and in a terminal's presence.
    pub counted_as: Option<Watcher>,
    /// It is this very connection, as this listing says.
    pub this_connection: bool,
}

/// One session and its terminals, in the order they were started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// Which session; never changes.
    pub id: SessionId,
    /// Its name, set once when it is made.
    pub name: String,
    /// Its terminals, in the order they were started.
    pub terminals: Vec<Terminal>,
    /// Its tabs and splits, as its machine's daemon keeps them: none yet for
    /// one no app has opened. Empty, too, from a daemon without
    /// [`Feature::Structure`], and for a solo session (`shared` is
    /// `false`), whose tabs are each device's own.
    pub structure: crate::Structure,
    /// The role this client's grant gives it here now, as its daemon says
    /// and keeps current. Every daemon able to connect says it; a session
    /// sent without one is left out of the listing, and logged.
    pub role: Role,
    /// Whether it is **shared**, as its daemon says and keeps current: a
    /// person other than its machine's owners has a role in it. Shared, its
    /// tabs and splits are its machine's (`structure`); solo, its machine
    /// keeps none, and each device keeps its own.
    pub shared: bool,
}

/// What [`crate::Client::start`] starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartTerminal {
    /// The session it joins, or `None` for a new session of its own,
    /// named after its folder.
    pub session: Option<SessionId>,
    /// The folder it starts in (the daemon's choice when `None`).
    pub folder: Option<PathBuf>,
    /// The program and its arguments (the user's shell when `None`).
    pub command: Option<Vec<String>>,
    /// The size of the window it starts in.
    pub size: Size,
    /// Keep it ([`Terminal::keep`]), where [`crate::Feature::Keep`] is
    /// offered: `Some(true)` or `Some(false)`, or `None` for the daemon's
    /// `keep_by_default`.
    pub keep: Option<bool>,
    /// The agent's conversation its command runs, its id one whole
    /// argument of `command`: only where
    /// [`Feature::Conversation`] is offered, else the start is refused.
    /// The machine refuses it while that conversation runs there.
    pub conversation: Option<Conversation>,
}

/// The terminal and session listed after [`crate::Client::start`] or [`crate::Client::fork_conversation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    /// The session it is in.
    pub session: SessionId,
    /// The terminal started.
    pub terminal: TerminalId,
}
