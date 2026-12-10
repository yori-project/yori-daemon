//! Where this home stands in a session's chat and who is in it, as a
//! session's chat tells its caller ([`super::ChatEvent::Status`]).

use crate::chat::{DeviceKey, HeldBack, WhyWaits};

/// Where this home stands in a session's chat, and who is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatStatus {
    /// Where this home stands.
    pub standing: Standing,
    /// The devices in the chat, by device key.
    pub devices: Vec<DeviceKey>,
    /// The devices that wait to be let in: each has a role in the session
    /// and gave key packages. One a client of this home let in (an invite
    /// it confirmed) is added by that client by itself; any other waits
    /// until a person adds it ([`super::SessionChat::add`]).
    pub waiting: Vec<DeviceKey>,
    /// The devices held back from being let in again (each said it
    /// couldn't follow the chat), with what was left of each one's hold
    /// when the machine said so: nobody adds one until its hold ends.
    pub held_back: Vec<HeldBack>,
    /// The chat this home is in, or waits for, isn't the first of the
    /// session's it had: a restart, always shown.
    pub restarted: Option<Restart>,
    /// The role in the session of each device in `devices`, `waiting` and
    /// `held_back`, as the session's machine says:
    /// [`Role::Owner`](crate::Role::Owner) for every device of an owner of that
    /// machine (one person, D26), a member's own key their role there. Empty
    /// when the machine names no chat.
    pub roles: Vec<(DeviceKey, crate::Role)>,
    /// What this home's person hasn't read of the chat: the messages
    /// ordered after their read mark from devices not theirs, as the
    /// session's machine counts them; 0 when it
    /// names no chat. Raised and lowered by every client of the person
    /// ([`super::SessionChat::read`]).
    pub unread: u64,
    /// The devices of `waiting` that this home's client adds by itself:
    /// its let-in record names them for this session (an invite or a
    /// pairing a client of this home confirmed).
    /// Any other waits for a person's Add.
    pub adding: Vec<DeviceKey>,
}

impl ChatStatus {
    /// No chat named: no device, nobody waiting, nothing unread.
    pub(crate) fn none() -> ChatStatus {
        ChatStatus {
            standing: Standing::Unopened,
            devices: Vec::new(),
            waiting: Vec::new(),
            held_back: Vec::new(),
            restarted: None,
            roles: Vec::new(),
            unread: 0,
            adding: Vec::new(),
        }
    }
}

/// That the session's chat this home is in, or waits to be let into, isn't
/// the first it had, by its own record of the session's
/// chats, never the machine's times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    /// It waits to be let into the session's new chat.
    Waiting,
    /// It is in the new chat, let in so.
    LetIn(LetInBy),
}

/// Who let this home into a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetInBy {
    /// It opened it.
    ThisHome,
    /// A device's commit let it in.
    Device(DeviceKey),
    /// The session's machine's own device let it in.
    TheMachine,
}

/// Where this home stands in a session's chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// In the chat: it reads and writes.
    Inside,
    /// Not in the chat yet: it gave key packages, and waits for a device
    /// in the chat to add it.
    Waiting,
    /// In the chat, but something held for it went before it took it, or
    /// it couldn't take a change the machine ordered and said so: it can't
    /// follow the chat from where it is. The machine asks the chat to remove
    /// it; once it is out, this client starts afresh and waits to be let in
    /// again.
    Behind,
    /// The session has no chat yet, and only a device of an owner of the
    /// session's machine opens one: this home
    /// waits for one to, then for a device in it to let it in.
    Unopened,
    /// A commit added this home, as the machine says, and it hasn't taken
    /// its welcome yet: it takes it as it comes.
    Joining,
    /// A welcome waits for a person here: from `by`, a
    /// device the continuity rule doesn't join from by itself. Shown with
    /// its name and whole fingerprint; `the_machine` when it is the
    /// session's machine's own device ("the machine that relays this
    /// chat: accepting lets it read"). Joined only once a person accepts
    /// it ([`super::SessionChat::accept`]).
    Offered {
        /// The device whose commit added this home.
        by: DeviceKey,
        /// It is the session's machine's own device.
        the_machine: bool,
    },
    /// A later release wrote this home's state of the chat: nothing is
    /// reported or asked of it here, since a newer client of this home may
    /// be following it. Update yori.
    NeedsUpdate,
    /// The session's machine keeps a chat it can't have back now, or
    /// relays no chat now, for this reason (`waited`: for how many
    /// milliseconds it has found it so): nothing is asked of it until it
    /// can. One stuck ([`WhyWaits::is_stuck`]) an owner's device may drop
    /// ([`super::SessionChat::drop_stuck`]).
    MachineWaits {
        /// Why it waits.
        why: WhyWaits,
        /// For how many milliseconds the machine has found it so.
        waited: u64,
    },
}
