//! Why the session's machine refused a chat request, as the
//! value it sent, and what a refusal asks of a message sent.

use super::{DeviceKey, WhyWaits};

/// Why the machine refused a chat request, as the value it sent: nothing
/// changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The session has no chat: open one.
    NoChat,
    /// The session has a chat already: give key packages and wait to be
    /// let in.
    AlreadyOpen,
    /// That device isn't in the chat.
    NotInChat(DeviceKey),
    /// Another commit was ordered first: the chat is in this epoch now.
    /// Take what is held, then build the change again.
    StaleEpoch(u64),
    /// That device has no role in the session.
    NoRole(DeviceKey),
    /// A commit that adds a device came without its welcome.
    WelcomeMissing,
    /// An add whose commit adds no device.
    NothingAdded,
    /// A key package added is outside its lifetime by the machine's clock.
    OutsideLifetime,
    /// The machine holds no key package of that device.
    NoKeyPackage,
    /// That device's re-add is held back (it said it couldn't follow the
    /// chat): this many milliseconds more.
    HeldBack(u64),
    /// A report that this device couldn't take a commit, naming an epoch
    /// the machine records no commit of: report the same epoch as missed.
    CommitUnknown,
    /// It is over its bound: this many bytes, or key packages at once.
    TooBig(u32),
    /// A call from inside a terminal this machine's own user didn't start.
    NotThisHome,
    /// It isn't valid for this chat, in the machine's words.
    Invalid(String),
    /// A commit removes that device, which still has a role: only the
    /// machine's own requests are committed, or an owner's device removes.
    NotYoursToRemove(DeviceKey),
    /// The chat already holds this many bytes this device posted that
    /// not every device has taken: more once they have.
    HoldingTooMuch(u32),
    /// Only a device of an owner of the session's machine opens a
    /// session's chat, adds a device to it, or takes a key package to add
    /// one with: any other waits to be let in.
    OwnersOnly,
    /// A device posted a proposal: a chat is changed by a commit, and the
    /// only proposals are the machine's own requests to remove a device.
    ProposalPosted,
    /// A change to the chat came sealed: changes go unsealed, so the
    /// machine can check and order them.
    SealedChange,
    /// The chat is full: this many devices wait to be let in already. A
    /// session's chat refused so gives up ([`crate::session_chat`]): open
    /// it again later, once some are let in or go.
    TooManyWaiting(u32),
    /// The chat this home opened doesn't begin with the session's
    /// `next`: nothing changed, and the next status names the one to
    /// open with.
    NotNext,
    /// The machine's disk didn't write the change, and it didn't happen:
    /// ask again once the machine says so ([`super::Again::Kept`]).
    NotKept,
    /// The session's chat waits on its machine, for this reason: nothing
    /// changed, and nothing is asked until its status changes.
    Waits(WhyWaits),
    /// A drop of a chat that isn't stuck: nothing healthy is dropped.
    NotStuck,
    /// No role in a session of that name: it ended, the role went, or
    /// there never was one.
    NoSession,
    /// The machine's daemon is handing over: nothing changed. The
    /// connection ends with the handover, or [`super::Again::Unsealed`] comes.
    Restarting,
    /// A message sealed in this epoch while the machine's request to
    /// remove a device waits for a commit there: seal it again once this
    /// home's state is past it.
    CommitFirst(u64),
    /// The machine has no room for the message or piece of history: the
    /// other chats alone hold this many bytes past their floors. Ask again
    /// once it says it has room ([`super::Again::Room`]).
    MachineFull(u64),
    /// A commit that adds, removes and carries nothing.
    EmptyCommit,
}

impl Refusal {
    /// The epoch the machine said a message is to be sealed again in, once
    /// this home's state reaches it: the chat's own for one sealed in an
    /// epoch past, the one after for one sealed while a removal waits.
    pub fn seal_again_in(&self) -> Option<u64> {
        match self {
            Refusal::StaleEpoch(epoch) => Some(*epoch),
            Refusal::CommitFirst(epoch) => Some(epoch + 1),
            _ => None,
        }
    }
}
