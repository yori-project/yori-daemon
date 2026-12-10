//! Why a chat request was refused, each way: a value the client words
//! (D27), never sentences. The reasons fall in groups, as the chat's rules
//! do (who asks, the chat as it stands, epochs and key packages, the
//! changes posted, and bounds), each read and said by its own function.

use super::areas::Taken;
use super::chat_status::{device_of, why_waits_of, wire_why_waits};
use super::checked::required;
use crate::wire::yori::client::m1 as wire;
use crate::{ChatDevice, ChatRefusal};
use anyhow::{Result, bail};
use wire::chat_refused::{Device, Epoch, Invalid, Most, MostBytes, Remaining, Waits, Why};

/// Each group's reader, tried in turn: each takes its own reasons and
/// gives the rest back. Every reason is one group's: the golden tests
/// sample each, each way.
const READERS: [fn(Why) -> Taken<ChatRefusal, Why>; 5] = [whose_of, chats_of, turns_of, changes_of, bounds_of];

/// Each group's sayer: the one whose reason it is says it.
const SAYERS: [fn(&ChatRefusal) -> Option<Why>; 5] = [wire_whose, wire_chats, wire_turns, wire_changes, wire_bounds];

/// A refusal, read: a reason this build doesn't know (a later release's)
/// refuses the answer, which then answers its request as an error.
pub(super) fn refusal_of(refused: wire::ChatRefused) -> Result<ChatRefusal> {
    let mut why = required("why it was refused", refused.why)?;
    for read in READERS {
        match read(why) {
            Taken::Mine(refusal) => return refusal,
            Taken::Not(other) => why = other,
        }
    }
    bail!("a refusal no group of this release reads: {why:?}")
}

/// A refusal, said by the group whose reason it is.
pub(super) fn wire_refusal(refusal: &ChatRefusal) -> wire::ChatRefused {
    wire::ChatRefused { why: SAYERS.iter().find_map(|say| say(refusal)) }
}

/// Who asks, or the device it is about: a session it has no role in, a
/// terminal of another starter's, an owner's to do, a device not in the
/// chat or without a role, a removal not theirs.
fn whose_of(why: Why) -> Taken<ChatRefusal, Why> {
    let read = match why {
        Why::NoSession(_) => Ok(ChatRefusal::NoSession),
        Why::NotThisHome(_) => Ok(ChatRefusal::NotThisHome),
        Why::OwnersOnly(_) => Ok(ChatRefusal::OwnersOnly),
        Why::NotInChat(d) => device_of(d.device).map(|device| ChatRefusal::NotInChat { device }),
        Why::NoRole(d) => device_of(d.device).map(|device| ChatRefusal::NoRole { device }),
        Why::NotYoursToRemove(d) => device_of(d.device).map(|device| ChatRefusal::NotYoursToRemove { device }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn wire_whose(refusal: &ChatRefusal) -> Option<Why> {
    let device = |device: &ChatDevice| Device { device: device.to_vec() };
    Some(match refusal {
        ChatRefusal::NoSession => Why::NoSession(wire::Nothing {}),
        ChatRefusal::NotThisHome => Why::NotThisHome(wire::Nothing {}),
        ChatRefusal::OwnersOnly => Why::OwnersOnly(wire::Nothing {}),
        ChatRefusal::NotInChat { device: d } => Why::NotInChat(device(d)),
        ChatRefusal::NoRole { device: d } => Why::NoRole(device(d)),
        ChatRefusal::NotYoursToRemove { device: d } => Why::NotYoursToRemove(device(d)),
        _ => return None,
    })
}

/// The session's chat as it stands: none open, one open already, not the
/// `next` to open, one that isn't stuck, one that waits, a write the disk
/// failed, a daemon handing over.
fn chats_of(why: Why) -> Taken<ChatRefusal, Why> {
    let read = match why {
        Why::NoChat(_) => Ok(ChatRefusal::NoChat),
        Why::AlreadyOpen(_) => Ok(ChatRefusal::AlreadyOpen),
        Why::NotNext(_) => Ok(ChatRefusal::NotNext),
        Why::NotStuck(_) => Ok(ChatRefusal::NotStuck),
        Why::Waits(w) => why_waits_of(w.why).map(|why| ChatRefusal::Waits { why }),
        Why::NotKept(_) => Ok(ChatRefusal::NotKept),
        Why::Restarting(_) => Ok(ChatRefusal::Restarting),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn wire_chats(refusal: &ChatRefusal) -> Option<Why> {
    let nothing = wire::Nothing {};
    Some(match refusal {
        ChatRefusal::NoChat => Why::NoChat(nothing),
        ChatRefusal::AlreadyOpen => Why::AlreadyOpen(nothing),
        ChatRefusal::NotNext => Why::NotNext(nothing),
        ChatRefusal::NotStuck => Why::NotStuck(nothing),
        ChatRefusal::Waits { why } => Why::Waits(Waits { why: wire_why_waits(*why).into() }),
        ChatRefusal::NotKept => Why::NotKept(nothing),
        ChatRefusal::Restarting => Why::Restarting(nothing),
        _ => return None,
    })
}

/// Out of its turn: a change or message of an epoch that isn't the chat's,
/// a report of a commit not recorded, a key package out of its lifetime,
/// none left, or one held back.
fn turns_of(why: Why) -> Taken<ChatRefusal, Why> {
    let read = match why {
        Why::StaleEpoch(e) => ChatRefusal::StaleEpoch { epoch: e.epoch },
        Why::CommitFirst(e) => ChatRefusal::CommitFirst { epoch: e.epoch },
        Why::CommitUnknown(_) => ChatRefusal::CommitUnknown,
        Why::OutsideLifetime(_) => ChatRefusal::OutsideLifetime,
        Why::NoKeyPackage(_) => ChatRefusal::NoKeyPackage,
        Why::HeldBack(r) => ChatRefusal::HeldBack { remaining: r.remaining },
        other => return Taken::Not(other),
    };
    Taken::Mine(Ok(read))
}

fn wire_turns(refusal: &ChatRefusal) -> Option<Why> {
    Some(match refusal {
        ChatRefusal::StaleEpoch { epoch } => Why::StaleEpoch(Epoch { epoch: *epoch }),
        ChatRefusal::CommitFirst { epoch } => Why::CommitFirst(Epoch { epoch: *epoch }),
        ChatRefusal::CommitUnknown => Why::CommitUnknown(wire::Nothing {}),
        ChatRefusal::OutsideLifetime => Why::OutsideLifetime(wire::Nothing {}),
        ChatRefusal::NoKeyPackage => Why::NoKeyPackage(wire::Nothing {}),
        ChatRefusal::HeldBack { remaining } => Why::HeldBack(Remaining { remaining: *remaining }),
        _ => return None,
    })
}

/// A change posted that the chat's rules don't take.
fn changes_of(why: Why) -> Taken<ChatRefusal, Why> {
    let read = match why {
        Why::WelcomeMissing(_) => ChatRefusal::WelcomeMissing,
        Why::NothingAdded(_) => ChatRefusal::NothingAdded,
        Why::ProposalPosted(_) => ChatRefusal::ProposalPosted,
        Why::SealedChange(_) => ChatRefusal::SealedChange,
        Why::EmptyCommit(_) => ChatRefusal::EmptyCommit,
        Why::Invalid(i) => ChatRefusal::Invalid { why: i.why },
        other => return Taken::Not(other),
    };
    Taken::Mine(Ok(read))
}

fn wire_changes(refusal: &ChatRefusal) -> Option<Why> {
    let nothing = wire::Nothing {};
    Some(match refusal {
        ChatRefusal::WelcomeMissing => Why::WelcomeMissing(nothing),
        ChatRefusal::NothingAdded => Why::NothingAdded(nothing),
        ChatRefusal::ProposalPosted => Why::ProposalPosted(nothing),
        ChatRefusal::SealedChange => Why::SealedChange(nothing),
        ChatRefusal::EmptyCommit => Why::EmptyCommit(nothing),
        ChatRefusal::Invalid { why } => Why::Invalid(Invalid { why: why.clone() }),
        _ => return None,
    })
}

/// Over a bound, which each names.
fn bounds_of(why: Why) -> Taken<ChatRefusal, Why> {
    let read = match why {
        Why::TooBig(m) => ChatRefusal::TooBig { most: m.most },
        Why::HoldingTooMuch(m) => ChatRefusal::HoldingTooMuch { most: m.most },
        Why::TooManyWaiting(m) => ChatRefusal::TooManyWaiting { most: m.most },
        Why::MachineFull(m) => ChatRefusal::MachineFull { most: m.most },
        other => return Taken::Not(other),
    };
    Taken::Mine(Ok(read))
}

fn wire_bounds(refusal: &ChatRefusal) -> Option<Why> {
    Some(match refusal {
        ChatRefusal::TooBig { most } => Why::TooBig(Most { most: *most }),
        ChatRefusal::HoldingTooMuch { most } => Why::HoldingTooMuch(Most { most: *most }),
        ChatRefusal::TooManyWaiting { most } => Why::TooManyWaiting(Most { most: *most }),
        ChatRefusal::MachineFull { most } => Why::MachineFull(MostBytes { most: *most }),
        _ => return None,
    })
}
