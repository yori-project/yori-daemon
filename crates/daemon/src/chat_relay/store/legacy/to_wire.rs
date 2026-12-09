//! 0.1.1's chat relay files as this release's file messages, value for
//! value: what 0.1.1 kept, nothing more and nothing guessed.

use super::{
    Cold, ColdFile, Follower, Held, Hold, Holds, HotFile, LetIn, Mark, Posted, ReAdd, Reader, Reads, Recent, Reported,
    To, Undo, Unfollowable, wire,
};
use std::collections::BTreeMap;
use yori_proto::legacy::chat::{CannotFollow, ChatDevice, ChatPassed};

impl HotFile {
    pub(super) fn into_wire(self) -> wire::ChatRelayHot {
        wire::ChatRelayHot {
            required: Vec::new(),
            id: self.id,
            generation: self.generation,
            next_order: self.next_order,
            followers: self.followers.into_iter().map(|(device, follower)| follower.into_wire(device)).collect(),
            recent: self.recent.into_wire(),
            reads: Some(self.reads.into_wire()),
        }
    }
}

impl Follower {
    fn into_wire(self, device: ChatDevice) -> wire::chat_relay_hot::Follower {
        let Follower { taken, until, again_from, behind } = self;
        wire::chat_relay_hot::Follower { device: device.to_vec(), taken, until, again_from, behind }
    }
}

impl Recent {
    fn into_wire(self) -> Vec<wire::chat_relay_hot::Taken> {
        let taken = |(message, Posted { order, at }): ([u8; 32], Posted)| wire::chat_relay_hot::Taken {
            order,
            message: message.to_vec(),
            at,
        };
        self.0.into_iter().map(taken).collect()
    }
}

impl Reads {
    fn into_wire(mut self) -> wire::chat_relay_hot::Reads {
        let mark = |Mark { through, unread }: Mark| wire::chat_relay_hot::reads::ReadMark { through, unread };
        let owners = self.marks.remove(&Reader::Owners).map(mark);
        let members = self.marks.into_iter().filter_map(|(reader, Mark { through, unread })| match reader {
            Reader::Member(device) => {
                Some(wire::chat_relay_hot::reads::MemberMark { device: device.to_vec(), through, unread })
            }
            Reader::Owners => None,
        });
        let sent =
            |(order, from): (u64, Reader)| wire::chat_relay_hot::reads::Sent { order, from: Some(from.into_wire()) };
        wire::chat_relay_hot::Reads {
            owners,
            members: members.collect(),
            lately: self.lately.into_iter().map(sent).collect(),
            forgotten_through: self.forgotten_through,
        }
    }
}

impl Reader {
    fn into_wire(self) -> wire::chat_relay_hot::reads::sent::Reader {
        use wire::chat_relay_hot::reads::sent::reader::Reader as Case;
        let reader = match self {
            Reader::Owners => Case::Owners(wire::chat_relay_hot::reads::sent::reader::Owners {}),
            Reader::Member(device) => Case::Member(device.to_vec()),
        };
        wire::chat_relay_hot::reads::sent::Reader { reader: Some(reader) }
    }
}

impl ColdFile {
    pub(super) fn into_wire(self) -> wire::ChatRelayCold {
        let ColdFile { id, relay_identity, cold } = self;
        let Cold { relay_state, key_packages, fetched, asked, unfollowable } = cold;
        let key_packages = key_packages.into_iter().map(|(device, packages)| wire::chat_relay_cold::KeyPackages {
            device: device.to_vec(),
            packages: packages.into_iter().map(Vec::from).collect(),
        });
        wire::ChatRelayCold {
            required: Vec::new(),
            id,
            relay_identity,
            relay_state,
            key_packages: key_packages.collect(),
            fetched: fetched_into_wire(fetched),
            asked: asked.into_iter().map(|device| device.to_vec()).collect(),
            unfollowable: Some(unfollowable.into_wire()),
        }
    }
}

/// The key package each asker took of whom, by asker.
fn fetched_into_wire(fetched: BTreeMap<(ChatDevice, ChatDevice), bytes::Bytes>) -> Vec<wire::chat_relay_cold::Fetched> {
    let mut by_asker: BTreeMap<ChatDevice, Vec<wire::chat_relay_cold::fetched::Of>> = BTreeMap::new();
    for ((asker, device), package) in fetched {
        let took = wire::chat_relay_cold::fetched::Of { device: device.to_vec(), package: package.into() };
        by_asker.entry(asker).or_default().push(took);
    }
    let fetched = |(asker, took): (ChatDevice, _)| wire::chat_relay_cold::Fetched { asker: asker.to_vec(), took };
    by_asker.into_iter().map(fetched).collect()
}

impl Unfollowable {
    fn into_wire(self) -> wire::chat_relay_cold::Unfollowable {
        let Unfollowable { commits, let_in, reported, holds } = self;
        let as_commit =
            |Reported { epoch, order, by, devices }: Reported| wire::chat_relay_cold::unfollowable::Commit {
                order,
                epoch,
                by: by.to_vec(),
                reporters: devices.into_iter().map(|device| device.to_vec()).collect(),
            };
        let as_let_in = |(device, LetIn { epoch, welcome }): (ChatDevice, LetIn)| {
            wire::chat_relay_cold::unfollowable::LetIn { device: device.to_vec(), epoch, welcome }
        };
        let as_report =
            |(device, (why, epoch)): (ChatDevice, (CannotFollow, u64))| wire::chat_relay_cold::unfollowable::Report {
                device: device.to_vec(),
                why: cannot_follow_into_wire(why).into(),
                epoch,
            };
        wire::chat_relay_cold::Unfollowable {
            commits: commits.into_iter().map(as_commit).collect(),
            let_in: let_in.into_iter().map(as_let_in).collect(),
            reported: reported.into_iter().map(as_report).collect(),
            holds: holds.into_wire(),
        }
    }
}

fn cannot_follow_into_wire(why: CannotFollow) -> wire::chat_relay_cold::unfollowable::report::CannotFollow {
    match why {
        CannotFollow::Commit => wire::chat_relay_cold::unfollowable::report::CannotFollow::Commit,
        CannotFollow::Missed => wire::chat_relay_cold::unfollowable::report::CannotFollow::Missed,
        CannotFollow::NoState => wire::chat_relay_cold::unfollowable::report::CannotFollow::NoState,
        CannotFollow::Welcome => wire::chat_relay_cold::unfollowable::report::CannotFollow::Welcome,
    }
}

impl Holds {
    fn into_wire(self) -> Vec<wire::chat_relay_cold::unfollowable::ReAdd> {
        let readd = |(device, ReAdd { next_wait, hold, undo }): (ChatDevice, ReAdd)| {
            wire::chat_relay_cold::unfollowable::ReAdd {
                device: device.to_vec(),
                next_wait,
                hold: hold.map(|Hold { ends_at, length }| wire::chat_relay_cold::unfollowable::re_add::Hold {
                    ends_at,
                    length,
                }),
                undo: undo.map(|Undo { epoch, wait_before }| wire::chat_relay_cold::unfollowable::re_add::Undo {
                    epoch,
                    wait_before,
                }),
            }
        };
        self.0.into_iter().map(readd).collect()
    }
}

impl Held {
    pub(super) fn into_wire(self) -> wire::ChatRelayItem {
        use wire::chat_relay_item::passed::What;
        use wire::chat_relay_item::to::To as Case;
        let Held { order, at, from, to, what } = self;
        let to = match to {
            To::Everyone => Case::Everyone(wire::chat_relay_item::to::Everyone {}),
            To::Device(device) => Case::Device(device.to_vec()),
        };
        let what = match what {
            ChatPassed::ToChat(bytes) => What::ToChat(bytes.into()),
            ChatPassed::Welcome(bytes) => What::Welcome(bytes.into()),
            ChatPassed::History(bytes) => What::History(bytes.into()),
        };
        wire::ChatRelayItem {
            required: Vec::new(),
            order,
            at,
            from: from.map(|device| device.to_vec()),
            to: Some(wire::chat_relay_item::To { to: Some(to) }),
            what: Some(wire::chat_relay_item::Passed { what: Some(what) }),
        }
    }
}
