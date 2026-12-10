//! A device that can't follow the chat: its home says so,
//! naming the epoch it was told and why (`Commit`: the commit made in
//! that epoch doesn't open for it; `Missed`: it was passed something of a
//! later epoch than its state is in; `NoState`: it holds nothing of the
//! chat; `Welcome`: its welcome can't be joined). It is believed of the
//! device its connection's transport proved alone (D3), and acted on only
//! for an epoch at or after the one the device was last let in at and at
//! or before the chat's, and only once: the device is taken as behind,
//! asked out, and held back from being let in again ([`super::holds`]). A
//! report from before a re-add names an epoch before the new one, and
//! changes nothing. A `Commit` report naming an epoch for which no commit
//! is remembered among the latest 64 is refused `CommitUnknown`, so no
//! report claims the undo of a commit the relay can't name; its home
//! reports the same epoch again as `Missed`.
//!
//! When two or more devices report the same commit, the relay notes who
//! signed it and how many reported it (counts, never what it holds, and
//! only as good as the reports, which their devices could make up), and
//! each reporter's hold for that commit is undone. Reports of the other
//! kinds are counted by kind, never naming a signer.

mod file;

use super::holds::Holds;
use super::{Roles, SessionChat};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use yori_proto::{CannotFollow, ChatDevice, ChatRefusal};

/// How many of a chat's latest commits are remembered, by the epoch they
/// were made in.
const REMEMBERED: usize = 64;

/// From how many devices reporting one commit its signer is named.
const NOTED_FROM: usize = 2;

/// The latest commits a chat ordered, oldest first, with the devices that
/// reported each; where each device in the chat was last let in; what each
/// last reported; and each device's re-add hold.
#[derive(Debug, Clone, Default)]
pub(super) struct Unfollowable {
    commits: VecDeque<Reported>,
    /// Where each device was last let in: none for the device that opened
    /// the chat (epoch 0, no welcome).
    let_in: BTreeMap<ChatDevice, LetIn>,
    /// What each device last said it couldn't follow, and the epoch.
    reported: BTreeMap<ChatDevice, (CannotFollow, u64)>,
    /// Each device's re-add hold.
    pub holds: Holds,
}

#[derive(Debug, Clone)]
struct Reported {
    /// The epoch it was made in: it moved the chat to the next.
    epoch: u64,
    order: u64,
    /// The device whose chat key signed it.
    by: ChatDevice,
    /// The devices that reported it, in the chat still or not.
    devices: BTreeSet<ChatDevice>,
}

/// Where a device was let in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LetIn {
    /// The epoch its welcome put it in.
    pub epoch: u64,
    /// The order of its welcome.
    pub welcome: u64,
}

/// What a report that is acted on comes to, for the caller to say.
pub(super) enum Acted {
    /// Counted by kind.
    Kind(CannotFollow),
    /// A `Commit` report: once two or more devices reported that commit,
    /// who signed it and how many reported it.
    Commit(Option<(ChatDevice, usize)>),
}

impl Unfollowable {
    /// The commit at `order`, made in `epoch` and signed by `by`'s chat
    /// key, was ordered.
    pub fn ordered(&mut self, epoch: u64, order: u64, by: ChatDevice) {
        // A list a later release kept longer is cut to this one's length.
        while self.commits.len() >= REMEMBERED {
            self.commits.pop_front();
        }
        self.commits.push_back(Reported { epoch, order, by, devices: BTreeSet::new() });
    }

    /// `device` was let in, by a welcome at `welcome` into `epoch`: what it
    /// reported before is of its last membership.
    pub fn let_in(&mut self, device: ChatDevice, let_in: LetIn) {
        self.let_in.insert(device, let_in);
        self.reported.remove(&device);
    }

    /// Where `device` was last let in, if a welcome let it in.
    pub fn let_in_of(&self, device: &ChatDevice) -> Option<LetIn> {
        self.let_in.get(device).copied()
    }

    /// What is kept of where devices were let in, and of what each last
    /// reported, for those in the chat, `devices`, alone. Who reported a
    /// commit stays until it leaves the latest remembered: a device that
    /// reports one is asked out for it, and still counts.
    pub fn keep_only(&mut self, devices: &[ChatDevice]) {
        self.let_in.retain(|device, _| devices.contains(device));
        self.reported.retain(|device, _| devices.contains(device));
    }

    /// Whether [`Unfollowable::keep_only`] would let go of anything.
    pub fn holds_others_than(&self, devices: &[ChatDevice]) -> bool {
        self.let_in.keys().chain(self.reported.keys()).any(|device| !devices.contains(device))
    }

    /// Whether `device` could report `epoch` now, the chat in `now`: at or
    /// after where it was last let in, and at or before the chat's.
    fn may_report(&self, device: &ChatDevice, epoch: u64, now: u64) -> bool {
        let let_in = self.let_in.get(device).map_or(0, |let_in| let_in.epoch);
        let_in <= epoch && epoch <= now
    }

    fn knows_commit(&self, epoch: u64) -> bool {
        self.commits.iter().any(|reported| reported.epoch == epoch)
    }

    /// `device` reports `why` at `epoch`: what that comes to. For a
    /// `Commit` report, the devices that reported that commit too.
    fn reported(&mut self, device: ChatDevice, why: CannotFollow, epoch: u64) -> (Acted, BTreeSet<ChatDevice>) {
        self.reported.insert(device, (why, epoch));
        if why != CannotFollow::Commit {
            return (Acted::Kind(why), BTreeSet::new());
        }
        let Some(reported) = self.commits.iter_mut().find(|reported| reported.epoch == epoch) else {
            return (Acted::Commit(None), BTreeSet::new());
        };
        let new = reported.devices.insert(device);
        let noted = (new && reported.devices.len() >= NOTED_FROM).then_some((reported.by, reported.devices.len()));
        (Acted::Commit(noted), reported.devices.clone())
    }

    /// The commit made in `epoch`, in words: who signed it, once enough
    /// devices reported it and it is remembered, else its epoch alone.
    fn commit_words(&self, epoch: u64) -> String {
        let noted = self.commits.iter().find(|reported| reported.epoch == epoch);
        match noted.filter(|reported| reported.devices.len() >= NOTED_FROM) {
            Some(reported) => {
                let maker = yori_net::key::fingerprint(&reported.by);
                let count = reported.devices.len();
                format!(
                    "the commit of epoch {epoch} (item {}), which device {maker} made and {count} devices said they couldn't take",
                    reported.order
                )
            }
            None => format!("the commit of epoch {epoch}"),
        }
    }
}

impl SessionChat {
    /// `device`, the asking connection's own, can't follow the chat, as
    /// `why` says, at `epoch`: behind from here, asked out, and held back
    /// from being let in again. Changes nothing for an epoch it couldn't
    /// report, or once it is behind.
    pub fn cannot_follow(
        &mut self,
        device: &ChatDevice,
        epoch: u64,
        why: CannotFollow,
        roles: &Roles,
    ) -> Result<(), ChatRefusal> {
        self.in_chat(device)?;
        let unfollowable = &self.cold.unfollowable;
        if !unfollowable.may_report(device, epoch, self.relay.epoch()) || self.holding.is_behind(device) {
            return Ok(());
        }
        if why == CannotFollow::Commit && !unfollowable.knows_commit(epoch) {
            return Err(ChatRefusal::CommitUnknown);
        }
        let now = self.clock.now().unix_millis();
        let unfollowable = &mut self.cold.change().unfollowable;
        unfollowable.holds.hold(*device, now, (why == CannotFollow::Commit).then_some(epoch));
        let (acted, reporters) = unfollowable.reported(*device, why, epoch);
        match acted {
            Acted::Commit(Some((by, count))) => {
                unfollowable.holds.undo(epoch, &reporters, now);
                let maker = yori_net::key::fingerprint(&by);
                self.unsaved.said.push(format!(
                    "{count} devices couldn't take the commit of epoch {epoch}, which device {maker} made: it may be misbehaving"
                ));
            }
            Acted::Commit(None) => {}
            Acted::Kind(kind) => {
                self.unsaved.said.push(format!("a device said it can't follow ({})", kind_words(kind)))
            }
        }
        self.holding.mark_behind(device, self.next_order - 1);
        self.ask_removals(roles);
        Ok(())
    }

    /// Why no owner's device in the chat follows it, in words, as seen:
    /// how many owners' devices said they couldn't follow it (the last
    /// named, and who signed a commit only once enough devices reported
    /// it), how many fell behind, and that no other device in it is an
    /// owner's. Every owner's device in a chat nobody follows is behind,
    /// by its own report or by what it missed.
    pub fn why_unfollowed(&self, roles: &Roles) -> String {
        let owners: Vec<&ChatDevice> = self.devices.iter().filter(|device| roles.owns_the_machine(device)).collect();
        let unfollowable = &self.cold.unfollowable;
        let reports: Vec<(CannotFollow, u64)> =
            owners.iter().filter_map(|device| unfollowable.reported.get(*device).copied()).collect();
        let mut seen = Vec::new();
        if let Some((why, epoch)) = reports.iter().max_by_key(|(_, epoch)| *epoch) {
            let what = match why {
                CannotFollow::Commit => unfollowable.commit_words(*epoch),
                other => kind_words(*other).to_string(),
            };
            seen.push(match reports.len() {
                1 => format!("an owner's device said it couldn't follow it ({what})"),
                n => format!("{n} owners' devices said they couldn't follow it, the last ({what})"),
            });
        }
        match owners.len() - reports.len() {
            0 => {}
            1 => seen.push("an owner's device fell behind".into()),
            n => seen.push(format!("{n} owners' devices fell behind")),
        }
        seen.push(match owners.is_empty() {
            true => "no device in it is an owner's".into(),
            false => "no other device in it is an owner's".into(),
        });
        seen.join("; ")
    }
}

fn kind_words(why: CannotFollow) -> &'static str {
    match why {
        CannotFollow::Commit => "a commit it couldn't take",
        CannotFollow::Missed => "it missed something",
        CannotFollow::NoState => "it holds nothing of the chat",
        CannotFollow::Welcome => "its welcome couldn't be joined",
    }
}

#[cfg(test)]
mod tests {
    use super::{REMEMBERED, Reported, Unfollowable};
    use std::collections::BTreeSet;

    #[test]
    fn a_list_longer_than_this_release_remembers_is_cut_to_its_length_by_the_next_commit() {
        let mut longer = Unfollowable::default();
        let commit = |epoch: u64| Reported { epoch, order: epoch + 1, by: [1; 32], devices: BTreeSet::new() };
        longer.commits.extend((0..REMEMBERED as u64 + 5).map(commit));
        let mut unfollowable = Unfollowable::from_wire(longer.to_wire()).unwrap();
        unfollowable.ordered(999, 1000, [1; 32]);
        assert_eq!(unfollowable.commits.len(), REMEMBERED);
        assert!(!unfollowable.knows_commit(5), "the oldest went");
        assert!(unfollowable.knows_commit(6));
        assert!(unfollowable.knows_commit(999));
    }
}
