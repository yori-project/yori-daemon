//! A session's chat's messages as the protocol carries them and as the
//! client crate gives them: each way, nothing decided.

use crate::chat::{
    Again, CannotFollow, End, HeldBack, Info, Item, Now, Passed, Post, Refusal, Standing, Status, WhyWaits,
};
use yori_proto as proto;

pub(super) fn wire_post(post: Post) -> proto::ChatPost {
    match post {
        Post::ToChat(bytes) => proto::ChatPost::ToChat(bytes.into()),
        Post::Add { commit, welcome } => proto::ChatPost::Add { commit: commit.into(), welcome: welcome.into() },
        Post::History { to, piece } => proto::ChatPost::History { to, piece: piece.into() },
    }
}

pub(super) fn status_of(status: proto::ChatStatus) -> Status {
    let info = |chat: proto::ChatInfo| Info {
        id: chat.id.to_vec(),
        epoch: chat.epoch,
        devices: chat.devices,
        waiting: chat.waiting,
        held_back: chat
            .held_back
            .into_iter()
            .map(|held| HeldBack { device: held.device, remaining: held.remaining })
            .collect(),
        you: match chat.you {
            proto::ChatStanding::Outside { key_packages } => Standing::Outside { key_packages },
            proto::ChatStanding::Inside => Standing::Inside,
            proto::ChatStanding::Behind => Standing::Behind,
            proto::ChatStanding::Joining { epoch } => Standing::Joining { epoch },
        },
        roles: chat.roles.into_iter().map(|(device, role)| (device, super::role(role))).collect(),
        unread: chat.unread,
    };
    let chat = match status.chat {
        proto::ChatNow::Open { relay, info: chat } => Now::Open { relay: relay.to_vec(), info: info(chat) },
        proto::ChatNow::None { relay, next } => Now::None { relay: relay.to_vec(), next },
        proto::ChatNow::Waits { why, waited } => Now::Waits { why: why_of(why), waited },
    };
    Status { chat }
}

pub(super) fn wire_why(why: CannotFollow) -> proto::CannotFollow {
    match why {
        CannotFollow::Commit => proto::CannotFollow::Commit,
        CannotFollow::Missed => proto::CannotFollow::Missed,
        CannotFollow::NoState => proto::CannotFollow::NoState,
        CannotFollow::Welcome => proto::CannotFollow::Welcome,
    }
}

pub(super) fn why_of(why: proto::WhyWaits) -> WhyWaits {
    match why {
        proto::WhyWaits::Unreadable => WhyWaits::Unreadable,
        proto::WhyWaits::NewerBuild => WhyWaits::NewerBuild,
        proto::WhyWaits::Roles => WhyWaits::Roles,
        proto::WhyWaits::RelayKeys => WhyWaits::RelayKeys,
    }
}

pub(super) fn again_of(again: proto::Again) -> Again {
    match again {
        proto::Again::Kept => Again::Kept,
        proto::Again::Unsealed => Again::Unsealed,
        proto::Again::Room => Again::Room,
    }
}

pub(super) fn item_of(item: proto::ChatItem) -> Item {
    let what = match item.what {
        proto::ChatPassed::ToChat(bytes) => Passed::ToChat(bytes.to_vec()),
        proto::ChatPassed::Welcome(bytes) => Passed::Welcome(bytes.to_vec()),
        proto::ChatPassed::History(bytes) => Passed::History(bytes.to_vec()),
    };
    Item { order: item.order, at: item.at, what }
}

pub(super) fn end_of(end: proto::ChatEnd) -> End {
    match end {
        proto::ChatEnd::NoRole => End::NoRole,
        proto::ChatEnd::SessionEnded => End::SessionEnded,
        proto::ChatEnd::NewKey => End::NewKey,
    }
}

pub(super) fn refusal_of(refusal: proto::ChatRefusal) -> Refusal {
    match refusal {
        proto::ChatRefusal::NoChat => Refusal::NoChat,
        proto::ChatRefusal::AlreadyOpen => Refusal::AlreadyOpen,
        proto::ChatRefusal::NotInChat { device } => Refusal::NotInChat(device),
        proto::ChatRefusal::StaleEpoch { epoch } => Refusal::StaleEpoch(epoch),
        proto::ChatRefusal::NoRole { device } => Refusal::NoRole(device),
        proto::ChatRefusal::WelcomeMissing => Refusal::WelcomeMissing,
        proto::ChatRefusal::NothingAdded => Refusal::NothingAdded,
        proto::ChatRefusal::OutsideLifetime => Refusal::OutsideLifetime,
        proto::ChatRefusal::NoKeyPackage => Refusal::NoKeyPackage,
        proto::ChatRefusal::HeldBack { remaining } => Refusal::HeldBack(remaining),
        proto::ChatRefusal::CommitUnknown => Refusal::CommitUnknown,
        proto::ChatRefusal::TooBig { most } => Refusal::TooBig(most),
        proto::ChatRefusal::NotThisHome => Refusal::NotThisHome,
        proto::ChatRefusal::Invalid { why } => Refusal::Invalid(why),
        proto::ChatRefusal::NotYoursToRemove { device } => Refusal::NotYoursToRemove(device),
        proto::ChatRefusal::HoldingTooMuch { most } => Refusal::HoldingTooMuch(most),
        proto::ChatRefusal::OwnersOnly => Refusal::OwnersOnly,
        proto::ChatRefusal::ProposalPosted => Refusal::ProposalPosted,
        proto::ChatRefusal::SealedChange => Refusal::SealedChange,
        proto::ChatRefusal::TooManyWaiting { most } => Refusal::TooManyWaiting(most),
        proto::ChatRefusal::NotNext => Refusal::NotNext,
        proto::ChatRefusal::NotKept => Refusal::NotKept,
        proto::ChatRefusal::Waits { why } => Refusal::Waits(why_of(why)),
        proto::ChatRefusal::NotStuck => Refusal::NotStuck,
        proto::ChatRefusal::NoSession => Refusal::NoSession,
        proto::ChatRefusal::Restarting => Refusal::Restarting,
        proto::ChatRefusal::CommitFirst { epoch } => Refusal::CommitFirst(epoch),
        proto::ChatRefusal::MachineFull { most } => Refusal::MachineFull(most),
        proto::ChatRefusal::EmptyCommit => Refusal::EmptyCommit,
    }
}
