//! What each person has read of a chat: "read" is per person, as "seen" is
//! (D26: this machine's owners, its own socket among them, are one person; a
//! member is their key). A person's **read mark** is set at the commit that
//! first let one of their devices in (what came before isn't theirs to read),
//! raised by any of their devices (`ChatRead`), never lowered and never past
//! the chat's last order; their **unread** count is the messages ordered
//! after it that devices not theirs sent. Kept in the chat's hot file: a
//! few bytes a person. Deciding only.
//!
//! Counted as messages come, so nothing is kept of a message once it is
//! taken: each message by someone else raises a person's count, and a
//! read counts again what came after the new mark from the latest
//! messages remembered ([`LATELY`]). One read further back than those
//! counts only what they show, never more than there were: a person
//! reads where the chat is, so the newest few always cover it.

use super::Roles;
use crate::chat_relay::file_values::{device, present};
use crate::wire::yori::files::m1 as wire;
use std::collections::{BTreeMap, VecDeque};
use wire::chat_relay_hot::reads::sent::reader::Reader as ReaderCase;
use yori_proto::ChatDevice;

/// How many of a chat's latest messages are remembered, with who sent
/// each, to count again after a read.
const LATELY: usize = 256;

/// Whose read mark: a person, as D26 tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::chat_relay) enum Reader {
    /// This machine's owners: its own socket and every device it trusts.
    Owners,
    /// A member, by their key.
    Member(ChatDevice),
}

impl Reader {
    /// Who `device` is, by `roles`.
    pub fn of(device: &ChatDevice, roles: &Roles) -> Reader {
        if roles.owns_the_machine(device) { Reader::Owners } else { Reader::Member(*device) }
    }
}

/// A person's read mark, and what they haven't read past it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Mark {
    through: u64,
    unread: u64,
}

/// What each person has read of a chat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::chat_relay) struct Reads {
    marks: BTreeMap<Reader, Mark>,
    /// The latest messages: each one's order and who sent it, oldest first.
    lately: VecDeque<(u64, Reader)>,
    /// The order of the newest message no longer in `lately` (0: none).
    forgotten_through: u64,
}

impl Reads {
    /// `reader` was let in by the commit at `order`: their mark starts
    /// there, unless they had one.
    pub fn let_in(&mut self, reader: Reader, order: u64) {
        self.marks.entry(reader).or_insert(Mark { through: order, unread: 0 });
    }

    /// `from` sent the message ordered `order`: everyone else has one more
    /// to read.
    pub fn message(&mut self, order: u64, from: Reader) {
        for (reader, mark) in &mut self.marks {
            if *reader != from {
                mark.unread += 1;
            }
        }
        // A list a later release kept longer is cut to this one's length.
        while self.lately.len() >= LATELY
            && let Some((forgotten, _)) = self.lately.pop_front()
        {
            self.forgotten_through = forgotten;
        }
        self.lately.push_back((order, from));
    }

    /// `reader` read through `through`, held to `last`, the chat's newest
    /// order: whether their count or mark changed.
    pub fn read(&mut self, reader: Reader, through: u64, last: u64) -> bool {
        let through = through.min(last);
        let mark = self.marks.entry(reader).or_default();
        if through <= mark.through {
            return false;
        }
        let since = self.lately.iter().filter(|(order, from)| *order > through && *from != reader).count();
        let since = u64::try_from(since).unwrap_or(u64::MAX);
        // Further back than remembered: what is remembered after it, never
        // more than it was.
        mark.unread = if self.forgotten_through <= through { since } else { since.min(mark.unread) };
        mark.through = through;
        true
    }

    /// What `reader` hasn't read.
    pub fn unread(&self, reader: Reader) -> u64 {
        self.marks.get(&reader).map_or(0, |mark| mark.unread)
    }

    /// Only the readers `roles` still gives a role: a member without one is
    /// forgotten. Whether any was.
    pub fn keep_only(&mut self, roles: &Roles) -> bool {
        let before = self.marks.len();
        self.marks.retain(|reader, _| match reader {
            Reader::Owners => true,
            Reader::Member(key) => roles.has_role(key),
        });
        self.marks.len() != before
    }

    /// Its hot file's part.
    pub fn to_wire(&self) -> wire::chat_relay_hot::Reads {
        let owners = self
            .marks
            .get(&Reader::Owners)
            .map(|mark| wire::chat_relay_hot::reads::ReadMark { through: mark.through, unread: mark.unread });
        let members = self.marks.iter().filter_map(|(reader, mark)| match reader {
            Reader::Member(device) => Some(wire::chat_relay_hot::reads::MemberMark {
                device: device.to_vec(),
                through: mark.through,
                unread: mark.unread,
            }),
            Reader::Owners => None,
        });
        let sent = |(order, from): &(u64, Reader)| wire::chat_relay_hot::reads::Sent {
            order: *order,
            from: Some(from.to_wire()),
        };
        wire::chat_relay_hot::Reads {
            owners,
            members: members.collect(),
            lately: self.lately.iter().map(sent).collect(),
            forgotten_through: self.forgotten_through,
        }
    }

    /// What its hot file's part holds.
    pub fn from_wire(reads: wire::chat_relay_hot::Reads) -> Result<Reads, String> {
        let owners = reads.owners.map(|mark| (Reader::Owners, Mark { through: mark.through, unread: mark.unread }));
        let member = |mark: wire::chat_relay_hot::reads::MemberMark| {
            Ok((Reader::Member(device(mark.device, "reader")?), Mark { through: mark.through, unread: mark.unread }))
        };
        let members = reads.members.into_iter().map(member).collect::<Result<Vec<_>, String>>()?;
        let sent = |sent: wire::chat_relay_hot::reads::Sent| {
            Ok((sent.order, Reader::from_wire(present(sent.from, "sender")?)?))
        };
        Ok(Reads {
            marks: owners.into_iter().chain(members).collect(),
            lately: reads.lately.into_iter().map(sent).collect::<Result<_, String>>()?,
            forgotten_through: reads.forgotten_through,
        })
    }
}

impl Reader {
    fn to_wire(self) -> wire::chat_relay_hot::reads::sent::Reader {
        let reader = match self {
            Reader::Owners => ReaderCase::Owners(wire::chat_relay_hot::reads::sent::reader::Owners {}),
            Reader::Member(device) => ReaderCase::Member(device.to_vec()),
        };
        wire::chat_relay_hot::reads::sent::Reader { reader: Some(reader) }
    }

    fn from_wire(reader: wire::chat_relay_hot::reads::sent::Reader) -> Result<Reader, String> {
        match present(reader.reader, "sender")? {
            ReaderCase::Owners(_) => Ok(Reader::Owners),
            ReaderCase::Member(key) => Ok(Reader::Member(device(key, "sender")?)),
        }
    }
}

impl super::SessionChat {
    /// `device`'s person read the chat through `through`: their mark raised,
    /// held to the chat's newest order.
    pub fn read(&mut self, device: &ChatDevice, through: u64, roles: &Roles) {
        self.reads.read(Reader::of(device, roles), through, self.next_order.saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::{LATELY, Reader, Reads};

    const KAI: Reader = Reader::Member([1; 32]);

    #[test]
    fn a_mark_starts_at_the_add_and_counts_only_others_messages() {
        let mut reads = Reads::default();
        reads.let_in(Reader::Owners, 0);
        reads.message(1, Reader::Owners);
        reads.let_in(KAI, 2);
        reads.message(3, KAI);
        reads.message(4, Reader::Owners);
        reads.message(5, Reader::Owners);
        assert_eq!(reads.unread(KAI), 2, "what came before the add isn't theirs to read, nor their own");
        assert_eq!(reads.unread(Reader::Owners), 1);
        reads.let_in(KAI, 9);
        assert_eq!(reads.unread(KAI), 2, "let in again keeps the mark");
    }

    #[test]
    fn a_read_counts_what_came_after_it_never_lowers_the_mark_and_stops_at_the_last() {
        let mut reads = Reads::default();
        reads.let_in(KAI, 0);
        (1..=5).for_each(|order| reads.message(order, Reader::Owners));
        assert!(reads.read(KAI, 3, 5));
        assert_eq!(reads.unread(KAI), 2);
        assert!(!reads.read(KAI, 2, 5), "never lowered");
        assert_eq!(reads.unread(KAI), 2);
        assert!(reads.read(KAI, 99, 5), "held to the last order");
        assert_eq!(reads.unread(KAI), 0);
        reads.message(6, Reader::Owners);
        assert!(!reads.read(KAI, 5, 6), "the mark was held at 5, not 99");
        assert_eq!(reads.unread(KAI), 1);
    }

    #[test]
    fn a_read_further_back_than_remembered_never_counts_more_than_there_were() {
        let mut reads = Reads::default();
        reads.let_in(KAI, 0);
        let many = LATELY as u64 + 10;
        (1..=many).for_each(|order| reads.message(order, Reader::Owners));
        assert_eq!(reads.unread(KAI), many);
        assert!(reads.read(KAI, 2, many));
        assert_eq!(reads.unread(KAI), LATELY as u64, "what is remembered after the mark");
        assert!(reads.read(KAI, many - 3, many));
        assert_eq!(reads.unread(KAI), 3);
    }

    #[test]
    fn a_list_longer_than_this_release_keeps_is_cut_to_its_length_by_the_next_message() {
        let mut longer = Reads::default();
        let many = LATELY as u64 + 5;
        longer.lately.extend((1..=many).map(|order| (order, Reader::Owners)));
        let mut reads = Reads::from_wire(longer.to_wire()).unwrap();
        reads.message(many + 1, Reader::Owners);
        assert_eq!(reads.lately.len(), LATELY);
        assert_eq!(reads.lately.front(), Some(&(7, Reader::Owners)));
        assert_eq!(reads.forgotten_through, 6, "the newest of those cut");
    }
}
