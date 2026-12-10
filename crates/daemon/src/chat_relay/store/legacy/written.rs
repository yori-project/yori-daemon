//! For tests: 0.1.1's files as it wrote them, of the samples its golden
//! files hold and of a chat this release keeps, so the legacy readers and
//! a chat's conversion are tried on what 0.1.1 would have left.

use super::{
    Cold, ColdFile, FORMAT, Follower, Held, Hold, Holds, HotFile, LetIn, Mark, Posted, ReAdd, Reader, Reads, Recent,
    Reported, To, Undo, Unfollowable, wire,
};
use std::collections::BTreeMap;
use yori_golden::samples as samples_of;
use yori_proto::legacy::chat::{CannotFollow, ChatDevice, ChatPassed};

/// The samples 0.1.1's golden files hold, of each kind between them every
/// variant of every enum inside it. The first of each is an opened chat's:
/// its hot file, its first cold file (which each hot file names) and its
/// first item (which each hot file counts).
pub(in crate::chat_relay) struct Samples {
    pub hots: Vec<HotFile>,
    pub colds: Vec<ColdFile>,
    pub items: Vec<Held>,
}

pub(in crate::chat_relay) fn samples() -> Samples {
    let mut hots: Vec<HotFile> = samples_of();
    hots.iter_mut().for_each(|hot| hot.generation = 1);
    let mut items: Vec<Held> = samples_of();
    items.iter_mut().for_each(|item| item.order = 1);
    assert!(hots.iter().all(|hot| hot.next_order > 1), "an item each hot file counts");
    Samples { hots, colds: samples_of(), items }
}

/// A hot file's bytes as 0.1.1 wrote them.
pub(in crate::chat_relay) fn hot_bytes(hot: &HotFile) -> Vec<u8> {
    framed(b"yorichat", postcard::to_stdvec(hot).unwrap())
}

/// A cold file's bytes as 0.1.1 wrote them.
pub(in crate::chat_relay) fn cold_bytes(cold: &ColdFile) -> Vec<u8> {
    framed(b"yorichgr", postcard::to_stdvec(cold).unwrap())
}

/// An item's bytes as 0.1.1 wrote them: no header.
pub(in crate::chat_relay) fn item_bytes(item: &Held) -> Vec<u8> {
    postcard::to_stdvec(item).unwrap()
}

fn framed(magic: &[u8; 8], body: Vec<u8>) -> Vec<u8> {
    [&magic[..], &FORMAT.to_be_bytes(), &body].concat()
}

fn device(bytes: &[u8]) -> ChatDevice {
    bytes.try_into().unwrap()
}

/// What 0.1.1 kept of the chat this release's hot file holds.
pub(in crate::chat_relay) fn hot_of(hot: &wire::ChatRelayHot) -> HotFile {
    let follower = |follower: &wire::chat_relay_hot::Follower| {
        let wire::chat_relay_hot::Follower { taken, until, again_from, behind, .. } = *follower;
        (device(&follower.device), Follower { taken, until, again_from, behind })
    };
    let taken = |taken: &wire::chat_relay_hot::Taken| {
        (taken.message.as_slice().try_into().unwrap(), Posted { order: taken.order, at: taken.at })
    };
    HotFile {
        id: hot.id.clone(),
        generation: hot.generation,
        next_order: hot.next_order,
        followers: hot.followers.iter().map(follower).collect(),
        recent: Recent(hot.recent.iter().map(taken).collect()),
        reads: reads_of(hot.reads.as_ref().unwrap()),
    }
}

fn reads_of(reads: &wire::chat_relay_hot::Reads) -> Reads {
    use wire::chat_relay_hot::reads::sent::reader::Reader as Case;
    let owners =
        reads.owners.as_ref().map(|mark| (Reader::Owners, Mark { through: mark.through, unread: mark.unread }));
    let members = reads
        .members
        .iter()
        .map(|mark| (Reader::Member(device(&mark.device)), Mark { through: mark.through, unread: mark.unread }));
    let reader = |sent: &wire::chat_relay_hot::reads::Sent| match sent.from.as_ref().unwrap().reader.as_ref().unwrap() {
        Case::Owners(_) => Reader::Owners,
        Case::Member(key) => Reader::Member(device(key)),
    };
    Reads {
        marks: owners.into_iter().chain(members).collect(),
        lately: reads.lately.iter().map(|sent| (sent.order, reader(sent))).collect(),
        forgotten_through: reads.forgotten_through,
    }
}

/// What 0.1.1 kept of the chat this release's cold file holds.
pub(in crate::chat_relay) fn cold_of(cold: &wire::ChatRelayCold) -> ColdFile {
    let key_packages = cold
        .key_packages
        .iter()
        .map(|given| (device(&given.device), given.packages.iter().map(|package| package.clone().into()).collect()));
    let fetched = cold.fetched.iter().flat_map(|by| {
        by.took.iter().map(|took| ((device(&by.asker), device(&took.device)), took.package.clone().into()))
    });
    ColdFile {
        id: cold.id.clone(),
        relay_identity: cold.relay_identity.clone(),
        cold: Cold {
            relay_state: cold.relay_state.clone(),
            key_packages: key_packages.collect(),
            fetched: fetched.collect(),
            asked: cold.asked.iter().map(|key| device(key)).collect(),
            unfollowable: unfollowable_of(cold.unfollowable.as_ref().unwrap()),
        },
    }
}

fn unfollowable_of(unfollowable: &wire::chat_relay_cold::Unfollowable) -> Unfollowable {
    let commit = |commit: &wire::chat_relay_cold::unfollowable::Commit| Reported {
        epoch: commit.epoch,
        order: commit.order,
        by: device(&commit.by),
        devices: commit.reporters.iter().map(|key| device(key)).collect(),
    };
    let kinds = [CannotFollow::Commit, CannotFollow::Missed, CannotFollow::NoState, CannotFollow::Welcome];
    let report = |report: &wire::chat_relay_cold::unfollowable::Report| {
        (device(&report.device), (kinds[usize::try_from(report.why - 1).unwrap()], report.epoch))
    };
    let readd = |readd: &wire::chat_relay_cold::unfollowable::ReAdd| {
        let hold = readd
            .hold
            .map(|wire::chat_relay_cold::unfollowable::re_add::Hold { ends_at, length }| Hold { ends_at, length });
        let undo = readd.undo.map(|wire::chat_relay_cold::unfollowable::re_add::Undo { epoch, wait_before }| Undo {
            epoch,
            wait_before,
        });
        (device(&readd.device), ReAdd { next_wait: readd.next_wait, hold, undo })
    };
    Unfollowable {
        commits: unfollowable.commits.iter().map(commit).collect(),
        let_in: unfollowable
            .let_in
            .iter()
            .map(|let_in| (device(&let_in.device), LetIn { epoch: let_in.epoch, welcome: let_in.welcome }))
            .collect(),
        reported: unfollowable.reported.iter().map(report).collect(),
        holds: Holds(unfollowable.holds.iter().map(readd).collect::<BTreeMap<_, _>>()),
    }
}

/// What 0.1.1 kept of the item this release's item file holds.
pub(in crate::chat_relay) fn item_of(item: &wire::ChatRelayItem) -> Held {
    use wire::chat_relay_item::passed::What;
    use wire::chat_relay_item::to::To as Case;
    let to = match item.to.as_ref().unwrap().to.as_ref().unwrap() {
        Case::Everyone(_) => To::Everyone,
        Case::Device(key) => To::Device(device(key)),
    };
    let what = match item.what.as_ref().unwrap().what.as_ref().unwrap() {
        What::ToChat(bytes) => ChatPassed::ToChat(bytes.clone().into()),
        What::Welcome(bytes) => ChatPassed::Welcome(bytes.clone().into()),
        What::History(bytes) => ChatPassed::History(bytes.clone().into()),
    };
    Held { order: item.order, at: item.at, from: item.from.as_deref().map(device), to, what }
}
