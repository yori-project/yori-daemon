//! The chat's rules for changes: only a device in the chat
//! may add one, so no device joins on a relay's word or its own. The
//! library's own rules would commit any add it was handed.

use mls_rs::error::IntoAnyError;
use mls_rs::group::proposal::BorrowedProposal;
use mls_rs::group::{GroupContext, Roster, Sender};
use mls_rs::mls_rules::{
    CommitDirection, CommitOptions, CommitSource, EncryptionOptions, ProposalBundle, ProposalInfo,
};

/// What a commit may carry: adds and key updates proposed by devices in
/// the chat, and removals proposed by them or by the relay. Nothing else:
/// no commit from outside the chat, and no change of the chat's relay.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ChatRules;

impl mls_rs::MlsRules for ChatRules {
    type Error = RuleBreak;

    /// This device's own commit leaves out what the rules don't allow;
    /// another's commit that carries any of it is refused whole.
    fn filter_proposals(
        &self,
        direction: CommitDirection,
        source: CommitSource,
        _current_roster: &Roster,
        _current_context: &GroupContext,
        mut proposals: ProposalBundle,
    ) -> Result<ProposalBundle, RuleBreak> {
        if matches!(source, CommitSource::NewMember(_)) {
            return Err(RuleBreak::CommitFromOutside);
        }
        match direction {
            CommitDirection::Send => proposals.retain(|proposal| Ok::<_, RuleBreak>(allowed(proposal).is_ok()))?,
            CommitDirection::Receive => proposals.iter_proposals().try_for_each(|proposal| allowed(&proposal))?,
        }
        Ok(proposals)
    }

    fn commit_options(&self, _: &Roster, _: &GroupContext, _: &ProposalBundle) -> Result<CommitOptions, RuleBreak> {
        Ok(CommitOptions::default())
    }

    /// Changes go unsealed, so the relay can check and order them; messages are
    /// always sealed.
    fn encryption_options(&self, _: &Roster, _: &GroupContext) -> Result<EncryptionOptions, RuleBreak> {
        Ok(EncryptionOptions::default())
    }
}

fn allowed(proposal: &ProposalInfo<BorrowedProposal<'_>>) -> Result<(), RuleBreak> {
    match (&proposal.proposal, &proposal.sender) {
        (BorrowedProposal::Add(_), Sender::Member(_)) => Ok(()),
        (BorrowedProposal::Add(_), _) => Err(RuleBreak::AddNotByMember),
        (BorrowedProposal::Update(_), Sender::Member(_)) => Ok(()),
        (BorrowedProposal::Remove(_), Sender::Member(_) | Sender::External(_)) => Ok(()),
        _ => Err(RuleBreak::NotAChatChange),
    }
}

/// Which rule a commit broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleBreak {
    /// It adds a device no device in the chat proposed: the relay's add,
    /// or a newcomer's own.
    AddNotByMember,
    /// It was made by a device that isn't in the chat.
    CommitFromOutside,
    /// It carries a change chats don't make, such as another relay.
    NotAChatChange,
}

impl std::fmt::Display for RuleBreak {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RuleBreak::AddNotByMember => "an add no device in the chat proposed",
            RuleBreak::CommitFromOutside => "a commit from a device that isn't in the chat",
            RuleBreak::NotAChatChange => "a change chats don't make",
        })
    }
}

impl std::error::Error for RuleBreak {}

impl IntoAnyError for RuleBreak {
    /// Handed to the library as itself, so `error::known` finds it again.
    fn into_dyn_error(self) -> Result<Box<dyn std::error::Error + Send + Sync>, Self> {
        Ok(Box::new(self))
    }
}
