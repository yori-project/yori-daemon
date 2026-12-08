//! What a change to a chat was, in this crate's words: what a device and
//! a relay both read from a proposal and from a commit.

use crate::device::Device;
use crate::error::{Error, mls_failed};
use crate::roster::{device_at, device_of};
use mls_rs::group::proposal::Proposal as MlsProposal;
use mls_rs::group::{CommitEffect, CommitMessageDescription, ProposalMessageDescription, ProposalSender};
use mls_rs::group::{Roster, Sender};
use mls_rs::mls_rules::ProposalInfo;

/// A change someone asked for. It happens only if a commit carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub by: Proposer,
    pub change: ProposedChange,
}

/// Who asked for a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Proposer {
    /// A device in the chat.
    Device(Device),
    /// The chat's relay, with its relay key.
    Relay,
    /// Someone outside the chat, asking to be added.
    Newcomer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProposedChange {
    Add(Device),
    Remove(Device),
    /// A change chats don't make, or one that names no device: no
    /// commit of this crate's carries it.
    Other,
}

/// A commit that was applied: the chat's next epoch and who it changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// The epoch the chat is in now.
    pub epoch: u64,
    /// The device that committed.
    pub by: Device,
    pub added: Vec<Device>,
    pub removed: Vec<Removal>,
}

/// A device that a commit removed, and who asked for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removal {
    pub device: Device,
    pub asked_by: Proposer,
}

/// A proposal as the library gave it, with the devices its indexes name
/// in `roster`: the chat's members when it was made.
pub(crate) fn proposal(sender: Sender, proposal: &MlsProposal, roster: &Roster<'_>) -> Result<Proposal, Error> {
    let by = match sender {
        Sender::Member(index) => Proposer::Device(device_at(roster, index)?),
        Sender::External(_) => Proposer::Relay,
        _ => Proposer::Newcomer,
    };
    let change = match proposal {
        // An add whose key isn't bound names no device.
        MlsProposal::Add(add) => device_of(add.signing_identity()).map_or(ProposedChange::Other, ProposedChange::Add),
        // As is a removal of a leaf that holds no device.
        MlsProposal::Remove(remove) => {
            device_at(roster, remove.to_remove()).map_or(ProposedChange::Other, ProposedChange::Remove)
        }
        _ => ProposedChange::Other,
    };
    Ok(Proposal { by, change })
}

/// A proposal that came as a message of its own.
pub(crate) fn proposal_taken(description: &ProposalMessageDescription, roster: &Roster<'_>) -> Result<Proposal, Error> {
    let sender = match description.sender {
        ProposalSender::Member(index) => Sender::Member(index),
        ProposalSender::External(index) => Sender::External(index),
        ProposalSender::NewMember => Sender::NewMemberProposal,
    };
    proposal(sender, &description.proposal, roster)
}

pub(crate) fn proposals(infos: &[ProposalInfo<MlsProposal>], roster: &Roster<'_>) -> Result<Vec<Proposal>, Error> {
    infos.iter().map(|info| proposal(info.sender, &info.proposal, roster)).collect()
}

/// A commit the library applied.
pub(crate) fn commit(description: &CommitMessageDescription) -> Result<Commit, Error> {
    let new_epoch = match &description.effect {
        CommitEffect::NewEpoch(new_epoch) | CommitEffect::Removed { new_epoch, .. } => new_epoch,
        CommitEffect::ReInit(_) => return Err(mls_failed("a chat is never started again")),
    };
    let before = new_epoch.prior_state.roster();
    let mut commit = Commit {
        epoch: new_epoch.epoch,
        by: device_at(&before, description.committer)?,
        added: vec![],
        removed: vec![],
    };
    for applied in proposals(&new_epoch.applied_proposals, &before)? {
        match applied.change {
            ProposedChange::Add(device) => commit.added.push(device),
            ProposedChange::Remove(device) => commit.removed.push(Removal { device, asked_by: applied.by }),
            ProposedChange::Other => {}
        }
    }
    Ok(commit)
}
