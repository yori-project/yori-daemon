//! What a session's chat tells its caller ([`super::SessionChat::next`]):
//! the chat as this home keeps it, where this home stands in it, and what
//! this client refused of what the machine passed on.

use super::status::{ChatStatus, LetInBy};
use crate::chat::{DeviceKey, End};
use yori_proto::keeping::NotUnderstood;

/// What happens in a session's chat, as this client sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatEvent {
    /// Where this home stands and who is in the chat, as the session's
    /// machine told it last: whenever it changes.
    Status(ChatStatus),
    /// Something this home keeps of the chat: first everything kept
    /// already, then each as it is kept, by this client or another of
    /// this home. Each says its place ([`Entry::placed`]): one may come
    /// a little before an entry placed ahead of it.
    Kept(Entry),
    /// Something the machine passed that this client refused: nothing of
    /// it was kept.
    Refused(Refused),
    /// This home gave up adding `device`: it no longer waits to be let in
    /// and isn't in the chat, or its add couldn't be built again. (One
    /// another device added first is kept as joined, added by that one.)
    AddGivenUp {
        /// The device it was adding.
        device: DeviceKey,
    },
    /// Everything the session's machine held for this home when it last
    /// answered is taken, kept and told, and so is where this home stands:
    /// what comes after is new. Told again each time the machine answers
    /// after it was away.
    UpToDate,
    /// The session's machine isn't answering: nothing comes until it
    /// does, and then [`ChatEvent::Status`] first.
    Away,
    /// The chat's watch is over, and why: nothing follows but a
    /// [`ChatEvent::Failed`] should the kept chat fail to be read as the
    /// rest is told. What this home keeps of it stays.
    Ended(End),
    /// A step of this client's wrote an item of its own at the key of an
    /// item a later release of the file's major wrote, which this release
    /// kept whole without understanding it: that item is gone. Told once
    /// the step is done, structured: what it says to a person isn't
    /// decided.
    Replaced(Replaced),
    /// A step of this client's failed beneath (the home's chat folder,
    /// or the chat's cryptography): nothing follows. What the machine
    /// passed and wasn't taken comes again to the next client.
    Failed(Failure),
}

/// One thing this home keeps of a session's chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Where it is in the chat.
    pub placed: Placed,
    /// What happened.
    pub what: Happened,
}

impl Entry {
    /// The number of the message it tells, when it tells one: an entry
    /// told later with the same number takes this one's place.
    pub fn number(&self) -> Option<&MessageNumber> {
        match &self.what {
            Happened::Message { number, .. }
            | Happened::NotSent { number, .. }
            | Happened::MaybeNotSent { number, .. } => Some(number),
            Happened::Joined { .. }
            | Happened::Left { .. }
            | Happened::Restarted { .. }
            | Happened::LetInAgain { .. }
            | Happened::NotPassedOn { .. }
            | Happened::OlderChatsLetGo { .. } => None,
        }
    }
}

/// What tells one chat message from every other, whichever way it came: its
/// chat, the device that sent it, and the counter its sender signed with it,
/// which it never signs twice in a chat. An entry told with a number told
/// before takes that entry's place: only a message this home kept as maybe not
/// sent ([`Happened::MaybeNotSent`]) is ever told again, once what became of it
/// is known.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MessageNumber {
    /// The chat it was sent in, by its id.
    pub chat: Vec<u8>,
    /// The device that sent it, which signed it.
    pub sender: DeviceKey,
    /// The counter its sender signed with it.
    pub counter: u64,
}

/// Where an entry is in the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placed {
    /// Where the session's machine put it among everything it took for
    /// the chat (`order`), and when by its clock (`at`, milliseconds
    /// since 1970): what everyone shows.
    Ordered {
        /// Its place among everything the machine took for the chat.
        order: u64,
        /// When the machine took it.
        at: u64,
    },
    /// From before this home joined: passed on by the device that added
    /// it, with every message signed by its sender. Which messages
    /// and in what order are that device's word.
    PassedOn {
        /// The device that added this home, and passed it on.
        by: DeviceKey,
    },
    /// Never placed by the session's machine, as this home knows: its own
    /// message that wasn't sent ([`Happened::NotSent`]), shown after the
    /// item `after`, the change that put it out of reach; or that may not
    /// have been ([`Happened::MaybeNotSent`]), after the last item this
    /// home took of the chat.
    NotOrdered {
        /// The order of the item it comes after.
        after: u64,
    },
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happened {
    /// A message: its number (its sender's device among it), when
    /// by the sender's clock (milliseconds since 1970), its text, and the
    /// terminal it was sent from, if it was. The text and the
    /// terminal's title are as they were sent, control characters and
    /// all: not safe to print as they are.
    Message {
        /// Which message it is, and the device that sent it.
        number: MessageNumber,
        /// When, by the sender's clock.
        sent_at: u64,
        /// What it says.
        text: String,
        /// The terminal it was sent from, by its title (its address when
        /// it has none), as its sender's client marked it and signed.
        terminal: Option<String>,
    },
    /// A message this home sealed that was never sent: the client that
    /// sealed it stopped, or never heard back, and the chat moved on too
    /// far for anyone to read it before the session's machine took it
    /// (this home removed from the chat among it); or the machine refused
    /// it, or never had the chat. Shown to this home alone, so its people
    /// can say it again.
    NotSent {
        /// Which message it is: this home's device was its sender.
        number: MessageNumber,
        /// When it was written, by this machine's clock.
        sent_at: u64,
        /// What it said, as it was written: not safe to print as it is.
        text: String,
        /// The terminal it was written from, if it was.
        terminal: Option<String>,
    },
    /// A message this home sealed and hadn't seen ordered when it lost
    /// the chat's state (told it is out of the chat, its session or its
    /// role there gone, or this machine given a new device key): it may
    /// have missed the message's echo, so the others may have it, or not.
    /// Shown to this home alone, so its people can say it again if nobody
    /// saw it. Once a client of the home learns what became of it, it is
    /// told again, with the same number, as that.
    MaybeNotSent {
        /// Which message it is: this home's device was its sender.
        number: MessageNumber,
        /// When it was written, by this machine's clock.
        sent_at: u64,
        /// What it said, as it was written: not safe to print as it is.
        text: String,
        /// The terminal it was written from, if it was.
        terminal: Option<String>,
    },
    /// `device` joined the chat, added by `added_by`.
    Joined {
        /// The device that joined.
        device: DeviceKey,
        /// The device whose commit added it.
        added_by: DeviceKey,
    },
    /// `device` left the chat: removed at the session's machine's request
    /// (its role was taken away, or it fell behind), or by a device of an
    /// owner of the machine (`by`).
    Left {
        /// The device that left.
        device: DeviceKey,
        /// Who took it out.
        by: Remover,
    },
    /// The session's chat started over: told before the
    /// first entry of each chat after the first, by this home's own
    /// record of the session's chats, with who let it into this one.
    /// Placed as the entry it comes before.
    Restarted {
        /// Who let this home into the chat after it.
        let_in_by: LetInBy,
    },
    /// This home was let into the same chat again, as `by` says: told
    /// before the first entry after each rejoin. Placed as the entry it
    /// comes before.
    LetInAgain {
        /// Who let it in again.
        by: LetInBy,
    },
    /// A hole in the chat history passed on to this home: `sender` sent
    /// `missing` messages between two of its messages that were passed on, and
    /// none of them is here. Told right after the passed-on message before the
    /// hole, placed as it is. Which messages were passed on is the adding
    /// device's word; a hole before a sender's first or after its last doesn't
    /// show.
    NotPassedOn {
        /// The device whose messages are missing.
        sender: DeviceKey,
        /// How many.
        missing: u64,
    },
    /// Older chats of the session were let go: a home
    /// keeps the last 64 of a session. Told first, before the first entry
    /// of the oldest kept, and placed as that entry.
    OlderChatsLetGo {
        /// How many.
        count: u64,
    },
}

/// Who took a device out of a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remover {
    /// The session's machine asked for it, and a device in the chat
    /// committed it.
    Machine,
    /// A device in the chat removed it.
    Device(DeviceKey),
    /// Someone outside the chat asked for it, as MLS lets a newcomer:
    /// no chat's rules take such a request, so it is shown as it is.
    Newcomer,
}

/// Something the machine passed that this client refused ("What the caller must
/// check").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// A welcome this home didn't wait for: it gave no key packages for
    /// this session's chat, or holds the chat already, or the welcome is
    /// to another chat than the session's.
    WelcomeNotExpected {
        /// Its place among what the machine took for the chat.
        order: u64,
    },
    /// It didn't prove itself, in the chat crate's words: a message that
    /// isn't signed by its sender, a piece of history from another device
    /// than the one that added this home, a change the chat's rules don't
    /// allow.
    Item {
        /// Its place among what the machine took for the chat.
        order: u64,
        /// Why, in the chat crate's words.
        why: String,
    },
    /// More were refused, as those told before, while the caller didn't
    /// read: how many. Counted rather than told one by one, so what waits
    /// for a caller that doesn't read stays a few events.
    More {
        /// How many.
        count: u64,
    },
}

/// What failed beneath a chat step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The home's chat folder couldn't be read or written, in its words.
    Folder(String),
    /// The chat's cryptography failed, in the chat crate's words (never a
    /// secret, never what anyone wrote).
    Chat(String),
    /// This home forgot the session's machine (it no longer dials it)
    /// after this client began: what it kept of the machine's chats was
    /// deleted, and nothing more is kept of them.
    MachineForgotten,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Folder(why) => write!(f, "the home's chat folder: {why}"),
            Failure::Chat(why) => write!(f, "the chat: {why}"),
            Failure::MachineForgotten => {
                write!(f, "this home no longer dials the session's machine: what it kept of its chats was deleted")
            }
        }
    }
}

/// Items a later release wrote that writes of this client's replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replaced {
    /// In one file of the home's chat folder, by one write.
    Items {
        /// The kind of file.
        file: ChatFileKind,
        /// Each item replaced: its list, its key there, and the keys of the
        /// items it is inside.
        items: Vec<NotUnderstood>,
    },
    /// More writes replaced items, as those told before, while the caller
    /// didn't read: how many writes, and how many items they replaced in
    /// all. Counted rather than told one by one, so what waits for a
    /// caller that doesn't read stays a few events.
    More {
        /// How many writes.
        writes: u64,
        /// How many items those writes replaced, together.
        items: u64,
    },
}

/// A kind of file of the home's chat folder that holds items a later
/// release may write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatFileKind {
    /// A chat's state.
    State,
    /// The devices this home's clients let in.
    LetIn,
    /// A session's record of its chats.
    Chats,
    /// The devices this home knows in a session.
    Known,
    /// What this home can't follow in a session.
    CannotFollow,
    /// What a step kept of a chat.
    Kept,
    /// A message set aside in a chat never opened.
    Stillborn,
}
