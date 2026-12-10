//! Chat in a session, as its machine relays it:
//! what the chat requests carry and what their answers and a watch tell.
//!
//! The session's daemon is the chat's **chat relay**: it orders the chat's
//! changes, passes what devices post to every device in the chat, and holds
//! it for those away. Everything it is given and gives here is bytes the
//! devices made with MLS (RFC 9420): it opens none of them, and no message
//! here carries a key that could. Who may post and be told is decided by
//! the connection's grant and key, as its transport proved them, never by
//! anything in a message.

use crate::chat_id::Next;
use bytes::Bytes;
use serde::{Deserialize, Serialize};

/// The most bytes of one sealed message (a text of 4 KiB, padded and
/// sealed).
pub const MAX_CHAT_MESSAGE: usize = 8 << 10;

/// The most bytes of one change to who is in a chat: a commit, a proposal,
/// a welcome (which carries every device's public keys) or the public
/// state a chat is opened with.
pub const MAX_CHAT_CHANGE: usize = 256 << 10;

/// The most bytes of one sealed piece of history.
pub const MAX_CHAT_HISTORY_PIECE: usize = 96 << 10;

/// The most key packages the chat relay keeps for one device in one
/// session.
pub const MAX_KEY_PACKAGES: usize = 8;

/// Why `count` key packages, given at once, are refused, if they are:
/// more than [`MAX_KEY_PACKAGES`].
pub fn too_many_key_packages(count: usize) -> Option<ChatRefusal> {
    let most = u32::try_from(MAX_KEY_PACKAGES).expect("a handful");
    (count > MAX_KEY_PACKAGES).then_some(ChatRefusal::TooBig { most })
}

/// The most bytes of one key package.
pub const MAX_KEY_PACKAGE: usize = 4 << 10;

/// A device by its device key: the key its connection proved.
pub type ChatDevice = [u8; 32];

/// A session's chat as its chat relay knows it, for the device asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatStatus {
    /// The session's chat now: one status never says two of these.
    pub chat: ChatNow,
}

impl ChatStatus {
    /// The session's chat, if one is open.
    pub fn open(&self) -> Option<&ChatInfo> {
        match &self.chat {
            ChatNow::Open { info, .. } => Some(info),
            ChatNow::None { .. } | ChatNow::Waits { .. } => None,
        }
    }

    /// The chat relay's identity, where the status names one: a chat is
    /// open, or none is (to open one naming it). A chat that waits names
    /// none, since nothing is asked of it.
    pub fn relay(&self) -> Option<&Bytes> {
        match &self.chat {
            ChatNow::Open { relay, .. } | ChatNow::None { relay, .. } => Some(relay),
            ChatNow::Waits { .. } => None,
        }
    }
}

/// What a session's chat is now, on its machine. `relay`, where it is
/// given, is the chat relay's identity: its machine's device key, its
/// relay key and the device key's signature of it, as the chat crate reads
/// them; a chat is opened naming it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatNow {
    /// The session's chat.
    Open { relay: Bytes, info: ChatInfo },
    /// It has none: open one (`ChatOpen`), its id `next` and 16 random
    /// bytes of the opening device's own ([`crate::chat_id`]).
    None { relay: Bytes, next: Next },
    /// A chat is kept and can't be had back now, or this machine relays
    /// no chat now, for `why`: nothing of it changes until it can, which
    /// every watch is told (`ChatNews`). `waited`: the milliseconds since
    /// this daemon first found it so (a restart counts again), so a chat
    /// is offered to be dropped only once it has waited long enough.
    Waits { why: WhyWaits, waited: u64 },
}

/// Why a session's chat waits on its machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WhyWaits {
    /// Its files can't be read now (the disk failed to read them): read
    /// again at each ask, and at each tending.
    Unreadable,
    /// A later release kept it, or keeps its session: this machine's yori
    /// must be updated.
    NewerBuild,
    /// Who has a role in the session can't be read now (the trust store is
    /// a later release's).
    Roles,
    /// This machine's relay keys can't be loaded (its device key or its
    /// relay key can't be read): it relays no chat until they can.
    RelayKeys,
}

/// What a chat's devices were refused as passing, and may ask again now
/// (`ChatAgain`, on a watch).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Again {
    /// A write of the chat succeeded after one was refused `NotKept`.
    Kept,
    /// A handover failed and this daemon carries on: what was refused
    /// `Restarting` may be asked again.
    Unsealed,
    /// The machine has room again after it refused something
    /// `MachineFull`.
    Room,
}

/// A chat's public facts: nothing here opens a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatInfo {
    /// The chat's id, made by the session's machine, its number last
    /// ([`crate::chat_id`]).
    pub id: Bytes,
    /// The epoch the next commit must be made for.
    pub epoch: u64,
    /// The devices in the chat.
    pub devices: Vec<ChatDevice>,
    /// The devices that wait to be let in: each has a role in the session
    /// and gave key packages, and isn't in the chat. A device whose re-add
    /// is held back isn't listed until its hold ends.
    pub waiting: Vec<ChatDevice>,
    /// Each device whose re-add is held back, with what is left of its
    /// hold: it said it couldn't follow the chat.
    pub held_back: Vec<HeldBack>,
    /// Where the asking device stands.
    pub you: ChatStanding,
    /// The role in the session of each device in `devices`, `waiting` and
    /// `held_back`, as this machine knows it:
    /// [`Role::Owner`](crate::Role::Owner) for every device of an owner of the
    /// machine (one person, D26), a member's own key their role in the session.
    pub roles: Vec<(ChatDevice, crate::Role)>,
    /// The messages ordered after the asking device's person's read mark
    /// that devices not theirs sent: what
    /// that person hasn't read, as the chat relay counts it.
    pub unread: u64,
}

/// A device held back from being let in again, and for how long still.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldBack {
    pub device: ChatDevice,
    /// How many milliseconds of its hold were left when the status was
    /// made: no two machines' clocks are compared.
    pub remaining: u64,
}

/// Why a device can't follow a session's chat, as it says so itself
/// (`ChatCannotFollow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatStanding {
    /// Not in the chat. `key_packages`: how many of its key packages the
    /// chat relay holds; with at least one it waits to be let in.
    Outside { key_packages: u32 },
    /// In the chat: what is posted is held for it until it takes it.
    Inside,
    /// In the chat, but something held for it went before it took it (30
    /// days passed, or the bounds were reached): it can't follow the chat
    /// from where it is, and nothing more is held for it.
    Behind,
    /// A commit in `epoch` added this device, and it hasn't taken its
    /// welcome: its welcome is held after that commit. A client takes a
    /// welcome only while told this, never guessing from its own files.
    Joining { epoch: u64 },
}

/// What a device posts to a session's chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatPost {
    /// For every device in the chat: a sealed message, a proposal, or a
    /// commit that adds no device.
    ToChat(Bytes),
    /// A commit that adds one device, and the welcome that device joins
    /// with: the welcome is passed to it alone, once the commit is ordered.
    Add { commit: Bytes, welcome: Bytes },
    /// A sealed piece of the chat's history, for the device `to` alone.
    History { to: ChatDevice, piece: Bytes },
}

/// Something held for a device, as its watch passes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatItem {
    /// Where it comes among everything the chat relay took for this chat:
    /// greater than every item before it. What a device has taken is told
    /// by it (`ChatTaken`).
    pub order: u64,
    /// When the chat relay took it, in milliseconds since 1970 by its
    /// machine's clock.
    pub at: u64,
    pub what: ChatPassed,
}

/// What an item is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatPassed {
    /// Passed to every device in the chat, its poster too: a sealed
    /// message, a proposal (a device's, or the chat relay's own request to
    /// remove a device) or the commit of its epoch.
    ToChat(Bytes),
    /// The welcome this device joins the chat with.
    Welcome(Bytes),
    /// A piece of the chat's history, sealed to this device.
    History(Bytes),
}

/// Why a watch of a session's chat ended: its last message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatEnd {
    /// The connection has no role in the session any more.
    NoRole,
    /// The session ended, and its chat with it.
    SessionEnded,
    /// The machine has a new device key: this connection on its socket
    /// watched as the old one's device. Watch again, as the new one.
    NewKey,
}

/// Why a chat request was refused, as a value: nothing changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatRefusal {
    /// The session has no chat: open one (`ChatOpen`).
    NoChat,
    /// The session has a chat already: give key packages and wait to be
    /// let in.
    AlreadyOpen,
    /// That device isn't in the chat: the one that posted, or the one a
    /// piece of history is for.
    NotInChat { device: ChatDevice },
    /// A commit made for an epoch that isn't the chat's (another was
    /// ordered first), or a message sealed in one. `epoch` is the chat's
    /// now, for either: take what is held, then build the change again,
    /// or seal the message again once this device's state is in it.
    StaleEpoch { epoch: u64 },
    /// The device a commit adds, a piece of history is for or a key
    /// package is asked of has no role in the session.
    NoRole { device: ChatDevice },
    /// A commit that adds a device came without its welcome (`ToChat`),
    /// or adds more than one.
    WelcomeMissing,
    /// An `Add` whose commit adds no device, or that is no commit.
    NothingAdded,
    /// A key package added is outside its lifetime by the chat relay's
    /// clock.
    OutsideLifetime,
    /// The chat relay holds no key package of that device.
    NoKeyPackage,
    /// That device's re-add is held back (it said it couldn't follow the
    /// chat): no key package of it is given for `remaining` milliseconds
    /// more.
    HeldBack { remaining: u64 },
    /// A `Commit` report naming an epoch for which the relay records no
    /// commit among its latest 64: nothing changed. Report the same epoch
    /// as `Missed`.
    CommitUnknown,
    /// It is over its bound of `most` bytes, or (key packages) of `most`
    /// at once.
    TooBig { most: u32 },
    /// A call from inside a terminal that this machine's own user didn't
    /// start: the keys of that terminal's starter aren't on this machine.
    NotThisHome,
    /// It isn't valid for this chat, in the chat relay's words.
    Invalid { why: String },
    /// A commit removes `device`, which still has a role in the session:
    /// only the chat relay's own requests are committed, or a removal by
    /// a device of an owner of the session's machine.
    NotYoursToRemove { device: ChatDevice },
    /// The chat already holds `most` bytes this device posted that not
    /// every device has taken: more once they have, or 30 days on.
    HoldingTooMuch { most: u32 },
    /// Only a device of an owner of the session's machine opens a session's
    /// chat, adds a device to it, or takes a key package to add one with: any
    /// other waits to be let in.
    OwnersOnly,
    /// A device posted a proposal: a chat is changed by a commit, and the
    /// only proposals passed on are the chat relay's own requests to
    /// remove a device (one nobody may commit would stop the chat).
    ProposalPosted,
    /// A change to the chat came sealed: changes go unsealed, so the chat
    /// relay can check and order them.
    SealedChange,
    /// The chat already has `most` devices waiting to be let in: a device
    /// not waiting yet gives no key packages until some are let in or go.
    TooManyWaiting { most: u32 },
    /// A `ChatOpen` of a chat whose id isn't 32 bytes beginning with the
    /// session's `next`: nothing changed. The next status names the `next`
    /// to open with.
    NotNext,
    /// The change wasn't written, and didn't happen: the machine's disk
    /// failed it. `ChatAgain(Kept)` comes on the chat's watches once a write
    /// of the chat succeeds: ask again then.
    NotKept,
    /// The session's chat waits on its machine, for `why` (its status says
    /// so too): nothing changed, and nothing is asked until it changes.
    Waits { why: WhyWaits },
    /// A `ChatDrop` of a chat that isn't stuck (its status isn't `Waits`
    /// for files that can't be read or relay keys that can't be loaded,
    /// read again first): nothing healthy is dropped.
    NotStuck,
    /// Any chat request, a watch among them, from a connection with no
    /// role in a session of that name: it ended, the role went, or there
    /// never was one (one value, so nothing tells them apart).
    NoSession,
    /// The daemon is handing over: nothing changed. The connection ends
    /// with the handover, or `ChatAgain(Unsealed)` comes when it failed.
    Restarting,
    /// A message sealed in `epoch` while the chat relay's request to remove
    /// a device waits for a commit there: nothing sealed in it is taken any
    /// more. Seal it again once this device's state is past `epoch`.
    CommitFirst { epoch: u64 },
    /// A message or piece of history the machine has no room for, even
    /// after a message pushes out its own chat's oldest items: the other
    /// chats alone hold `most` bytes past their floors. `ChatAgain(Room)`
    /// comes once there is room.
    MachineFull { most: u64 },
    /// A commit that adds, removes and carries nothing.
    EmptyCommit,
}

#[cfg(test)]
pub(crate) mod tests;
