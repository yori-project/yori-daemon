//! Chat in a session, as its machine relays it: what
//! [`crate::Client::watch_chat`] tells and the other chat calls take and
//! give. Plumbing only: everything here is bytes a device made or will
//! read with the chat crate (MLS), which this crate neither makes nor
//! opens, and facts only the session's daemon knows, as it sent them (D27).
//! The daemon decides who may use a session's chat: anyone with a role in
//! it, as the device their connection's key proved.

mod refusal;
mod requests;

pub use refusal::Refusal;

/// A device by its device key.
pub type DeviceKey = [u8; 32];

/// A session's chat as its machine knows it, for this client's device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The session's chat now.
    pub chat: Now,
}

impl Status {
    /// The session's chat, if it has one open.
    pub fn open(&self) -> Option<&Info> {
        match &self.chat {
            Now::Open { info, .. } => Some(info),
            Now::None { .. } | Now::Waits { .. } => None,
        }
    }

    /// The machine's relay identity, where the status names one: a chat
    /// is open, or none is. A chat that waits names none.
    pub fn relay(&self) -> Option<&[u8]> {
        match &self.chat {
            Now::Open { relay, .. } | Now::None { relay, .. } => Some(relay),
            Now::Waits { .. } => None,
        }
    }
}

/// What a session's chat is now, on its machine. `relay`, where it is
/// given, is the machine's relay identity, as the chat crate reads it
/// (`RelayIdentity::from_bytes`): a chat is created naming it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Now {
    /// The session's chat.
    Open {
        /// The machine's relay identity.
        relay: Vec<u8>,
        /// The chat.
        info: Info,
    },
    /// None: a device opens one ([`crate::Client::open_chat`]).
    None {
        /// The machine's relay identity.
        relay: Vec<u8>,
        /// What the id of the chat to open begins with: 16 random bytes
        /// the machine chose; the opening device draws the other 16
        /// (`yori_proto::chat_id`).
        next: yori_proto::chat_id::Next,
    },
    /// A chat is kept and the machine can't have it back now, or relays
    /// no chat now, for this reason: nothing of it changes, and nothing is
    /// asked of it, until the status says otherwise.
    Waits {
        /// Why.
        why: WhyWaits,
        /// For how many milliseconds the machine has found it so (a
        /// restart of its daemon counts again).
        waited: u64,
    },
}

/// Why a session's chat waits on its machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhyWaits {
    /// Its files can't be read now on the machine's disk.
    Unreadable,
    /// A later release kept it, or keeps its session: the machine's yori must
    /// be updated.
    NewerBuild,
    /// Who has a role in the session can't be read on the machine now.
    Roles,
    /// The machine's relay keys can't be loaded: it relays no chat until
    /// they can.
    RelayKeys,
}

impl WhyWaits {
    /// Whether a chat that waits so is stuck: one only a person can end,
    /// which an owner's device may drop
    /// ([`crate::session_chat::SessionChat::drop_stuck`]):
    /// its files can't be read, or the relay keys can't be loaded. One a
    /// later release kept, or whose roles can't be read, an update ends.
    pub fn is_stuck(self) -> bool {
        matches!(self, WhyWaits::Unreadable | WhyWaits::RelayKeys)
    }
}

/// What the machine says may be asked again, having been refused as
/// passing ([`Event::Again`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Again {
    /// A write of the chat succeeded after one was refused
    /// [`Refusal::NotKept`].
    Kept,
    /// A handover failed and the machine's daemon carries on: what was
    /// refused [`Refusal::Restarting`] may be asked again.
    Unsealed,
    /// The machine has room again after it refused something
    /// [`Refusal::MachineFull`].
    Room,
}

/// A chat's public facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// The chat's id.
    pub id: Vec<u8>,
    /// The epoch the next commit must be made for.
    pub epoch: u64,
    /// The devices in the chat.
    pub devices: Vec<DeviceKey>,
    /// The devices that wait to be let in: each has a role in the session
    /// and gave key packages.
    pub waiting: Vec<DeviceKey>,
    /// The devices held back from being let in again (each said it
    /// couldn't follow the chat), with what is left of each one's hold.
    pub held_back: Vec<HeldBack>,
    /// Where this client's device stands.
    pub you: Standing,
    /// The role in the session of each device in `devices`, `waiting` and
    /// `held_back`, as the machine says:
    /// [`crate::Role::Owner`] for every device of an owner of the machine
    /// (one person, D26), a member's own key their role.
    pub roles: Vec<(DeviceKey, crate::Role)>,
    /// What this device's person hasn't read: the messages ordered after
    /// their read mark from devices not theirs, as the machine counts them.
    pub unread: u64,
}

/// A device held back from being let in again, and for how long still.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldBack {
    /// The device.
    pub device: DeviceKey,
    /// How many milliseconds of its hold were left when the machine said
    /// so: no two machines' clocks are compared.
    pub remaining: u64,
}

/// Why this device can't follow a session's chat, as it tells the machine
/// ([`crate::v17`]'s `ChatCannotFollow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CannotFollow {
    /// The commit made in the epoch named doesn't open for it.
    Commit,
    /// It was passed something of a later epoch than its state is in.
    Missed,
    /// It holds nothing of the chat.
    NoState,
    /// Its welcome can't be joined.
    Welcome,
}

/// Where a device stands in a session's chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Not in the chat; the machine holds this many of its key packages
    /// (with at least one, it waits to be let in).
    Outside {
        /// How many of its key packages the machine holds.
        key_packages: u32,
    },
    /// In the chat.
    Inside,
    /// A commit in this epoch added this device, and it hasn't taken its
    /// welcome yet: the welcome is held after that commit.
    Joining {
        /// The epoch the welcome puts it in.
        epoch: u64,
    },
    /// In the chat, but something held for it went before it took it: it
    /// can't follow the chat from where it is.
    Behind,
}

/// What a device posts ([`crate::Client::post_chat`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Post {
    /// For every device in the chat: a sealed message, a proposal, or a
    /// commit that adds no device.
    ToChat(Vec<u8>),
    /// A commit that adds one device, with the welcome it joins with.
    Add {
        /// The commit.
        commit: Vec<u8>,
        /// The welcome, passed to the device added alone.
        welcome: Vec<u8>,
    },
    /// A sealed piece of the chat's history, for one device alone.
    History {
        /// The newcomer it was sealed to.
        to: DeviceKey,
        /// The piece.
        piece: Vec<u8>,
    },
}

/// Where the machine put a post, and when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Posted {
    /// Its place among everything the machine took for the chat.
    pub order: u64,
    /// When the machine took it, in milliseconds since 1970 by its clock.
    pub at: u64,
}

/// Something the machine held for this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Its place among everything the machine took for the chat: what
    /// [`crate::Client::chat_taken`] names.
    pub order: u64,
    /// When the machine took it, in milliseconds since 1970 by its clock.
    pub at: u64,
    /// What it is.
    pub what: Passed,
}

/// What an item is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Passed {
    /// Passed to every device in the chat, its poster too: a sealed
    /// message, a proposal or the commit of its epoch.
    ToChat(Vec<u8>),
    /// The welcome this device joins the chat with.
    Welcome(Vec<u8>),
    /// A piece of the chat's history, sealed to this device.
    History(Vec<u8>),
}

/// What a watch of a session's chat tells ([`Watch::next`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The machine watches for this device, on the connection now: the
    /// chat as it is, and the session's id as the machine resolved it
    /// (what a client keeps the chat by, however it named the session).
    /// What the device hadn't said it took follows again.
    Watching {
        /// The session, by its id.
        session: crate::SessionId,
        /// The chat as it is.
        status: Status,
        /// The newest item held for this device that it hasn't taken (its
        /// order; 0 for none): once it is taken, so is everything that
        /// waited for it.
        held: u64,
    },
    /// Something held for this device.
    Item(Item),
    /// The chat's status changed.
    News(Status),
    /// What this device was refused as passing may be asked again now.
    Again(Again),
    /// The connection ended: nothing is told until the machine answers
    /// again, and then [`Event::Watching`] comes first.
    Away,
    /// The watch is over, and why: nothing follows.
    Ended(End),
}

/// Why a watch ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// This client has no role in the session any more.
    NoRole,
    /// The session ended, and its chat with it.
    SessionEnded,
    /// The machine has a new device key, and this client on its socket
    /// watched as the old one's device: watch again, as the new one.
    NewKey,
    /// The machine refused the watch, as a value, as it was first asked
    /// for (by the session's name, as the caller gave it).
    Refused(Refusal),
    /// The machine refused the watch asked again by the session's id
    /// (`NoSession`): this home's role in it is over (it ended, or the
    /// role went), as surely as the session's end or the role's loss
    /// told on a watch.
    NoSession,
    /// The machine lets this home in no more (`LetInNoMore`, or it refused
    /// this home's key as it dialed), and why, in its words: this home's
    /// role in every session there is over, and it is dialed no more.
    CutOff {
        /// Why, in the machine's or the client's words.
        why: String,
    },
    /// The watch couldn't be asked for, or the machine refused in words.
    Failed(crate::Error),
}

/// A watch of a session's chat ([`crate::Client::watch_chat`]). Dropping
/// it ends it.
pub struct Watch {
    pub(crate) events: tokio::sync::mpsc::Receiver<Event>,
    pub(crate) _runtime: std::sync::Arc<crate::Runtime>,
}

impl Watch {
    /// What the machine tells next; `None` once nothing more comes (after
    /// [`Event::Ended`], or the client has gone).
    pub async fn next(&mut self) -> Option<Event> {
        self.events.recv().await
    }
}
