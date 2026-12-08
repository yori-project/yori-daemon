//! What each daemon message answers, which version added it, and what it costs of credit.

use crate::{
    AGENT_STATUS_SINCE, ASKING_SINCE, CHAT_SINCE, HISTORY_SINCE, NEARBY_PUSHED_SINCE, ORCHESTRATE_SINCE,
    PRIVATE_MOVE_SINCE, RELAY_SINCE, RELEASE_SINCE, ServerMsg, TELLS_SINCE, WORKTREES_SINCE, credit_for,
};

impl ServerMsg {
    /// The id of the request it answers, if it answers one.
    pub fn id(&self) -> Option<u64> {
        match self {
            ServerMsg::Resumed { id, .. }
            | ServerMsg::Created { id, .. }
            | ServerMsg::Joined { id, .. }
            | ServerMsg::Status { id, .. }
            | ServerMsg::HandoverOk { id, .. }
            | ServerMsg::Done { id }
            | ServerMsg::Attached { id, .. }
            | ServerMsg::Edited { id, .. }
            | ServerMsg::Listing { id, .. }
            | ServerMsg::ExecStarted { id }
            | ServerMsg::Reading { id, .. }
            | ServerMsg::Ready { id }
            | ServerMsg::Key { id, .. }
            | ServerMsg::Net { id, .. }
            | ServerMsg::Trust { id, .. }
            | ServerMsg::Untrusted { id, .. }
            | ServerMsg::Trusted { id, .. }
            | ServerMsg::Machines { id, .. }
            | ServerMsg::MachineAdded { id, .. }
            | ServerMsg::Pairing { id, .. }
            | ServerMsg::Nearby { id, .. }
            | ServerMsg::Invites { id, .. }
            | ServerMsg::Inviting { id, .. }
            | ServerMsg::HandingOverInPlace { id, .. }
            | ServerMsg::LastUpdate { id, .. }
            | ServerMsg::Refused { id, .. }
            | ServerMsg::SessionHistory { id, .. }
            | ServerMsg::SessionsEnded { id, .. } => Some(*id),
            ServerMsg::Ran { id, .. } | ServerMsg::Text { id, .. } | ServerMsg::Caller { id, .. } => Some(*id),
            ServerMsg::MovedPrivate { id, .. } | ServerMsg::WatchingNearby { id } => Some(*id),
            ServerMsg::WorktreeList { id, .. } | ServerMsg::WorktreeRemoved { id, .. } => Some(*id),
            ServerMsg::ChatWatching { id, .. }
            | ServerMsg::ChatPosted { id, .. }
            | ServerMsg::ChatKeyPackage { id, .. }
            | ServerMsg::ChatRefused { id, .. } => Some(*id),
            ServerMsg::Error { id, .. } | ServerMsg::Snapshot { id, .. } => *id,
            ServerMsg::Event { .. }
            | ServerMsg::Missed
            | ServerMsg::Output(_)
            | ServerMsg::Screen(_)
            | ServerMsg::Presence(_)
            | ServerMsg::ControlRequested { .. }
            | ServerMsg::ScreenApproximate
            | ServerMsg::Exited { .. }
            | ServerMsg::Lost
            | ServerMsg::Closed
            | ServerMsg::ExecOutput { .. }
            | ServerMsg::Data(_)
            | ServerMsg::Credit { .. }
            | ServerMsg::ExecEnded(_)
            | ServerMsg::ReadEnded { .. }
            | ServerMsg::Written { .. }
            | ServerMsg::Failed { .. }
            | ServerMsg::PairCode(_)
            | ServerMsg::PairConfirmed
            | ServerMsg::PairEnded(_)
            | ServerMsg::PairClosed { .. }
            | ServerMsg::PairNotice { .. }
            | ServerMsg::JoinAsked { .. }
            | ServerMsg::JoinEnded { .. }
            | ServerMsg::InviteEnded { .. }
            | ServerMsg::History { .. }
            | ServerMsg::AskEnded { .. }
            | ServerMsg::AskWithdrawn { .. }
            | ServerMsg::ControlMoved(_)
            | ServerMsg::Notice(_)
            | ServerMsg::InviteOver { .. }
            | ServerMsg::AccessChanged
            | ServerMsg::AgentStatus(_)
            | ServerMsg::HistoryAdded { .. }
            | ServerMsg::TakenPrivate { .. }
            | ServerMsg::NearbyFound(_)
            | ServerMsg::NearbyGone { .. }
            | ServerMsg::NearbyEnded { .. }
            | ServerMsg::Release { .. }
            | ServerMsg::HomeRelay { .. }
            | ServerMsg::ChatItem(_)
            | ServerMsg::ChatNews(_)
            | ServerMsg::ChatEnded(_)
            | ServerMsg::ChatAgain(_)
            | ServerMsg::LetInNoMore { .. }
            | ServerMsg::DirectPaths { .. } => None,
        }
    }

    /// Something the daemon tells an Owner of the machine by itself, right
    /// after its `Welcome` and as it changes, never an answer to anything
    /// asked: the latest release, its home relay, and on its own socket
    /// whether it goes direct.
    pub fn is_owners_news(&self) -> bool {
        matches!(self, ServerMsg::Release { .. } | ServerMsg::HomeRelay { .. } | ServerMsg::DirectPaths { .. })
    }

    /// The version that added it: a peer that said hello in an older one
    /// can't read it, and is never sent it (the daemon's writer drops one
    /// that would be, as a last guard).
    pub fn since(&self) -> u32 {
        match self {
            ServerMsg::Refused { refusal, .. } => refusal.since(),
            ServerMsg::Ran { .. } | ServerMsg::Text { .. } | ServerMsg::Caller { .. } => ORCHESTRATE_SINCE,
            ServerMsg::MovedPrivate { .. } | ServerMsg::TakenPrivate { .. } => PRIVATE_MOVE_SINCE,
            ServerMsg::WatchingNearby { .. }
            | ServerMsg::NearbyFound(_)
            | ServerMsg::NearbyGone { .. }
            | ServerMsg::NearbyEnded { .. } => NEARBY_PUSHED_SINCE,
            ServerMsg::Release { .. } => RELEASE_SINCE,
            ServerMsg::WorktreeList { .. } | ServerMsg::WorktreeRemoved { .. } => WORKTREES_SINCE,
            ServerMsg::HomeRelay { .. } => RELAY_SINCE,
            ServerMsg::ChatWatching { .. }
            | ServerMsg::ChatItem(_)
            | ServerMsg::ChatNews(_)
            | ServerMsg::ChatEnded(_)
            | ServerMsg::ChatAgain(_)
            | ServerMsg::ChatPosted { .. }
            | ServerMsg::ChatKeyPackage { .. }
            | ServerMsg::ChatRefused { .. }
            | ServerMsg::LetInNoMore { .. }
            | ServerMsg::DirectPaths { .. } => CHAT_SINCE,
            ServerMsg::ControlMoved(moved) => moved.how.since(),
            ServerMsg::Notice(_) | ServerMsg::InviteOver { .. } | ServerMsg::AccessChanged => TELLS_SINCE,
            ServerMsg::Event { change, .. } => change.since(),
            ServerMsg::AskEnded { .. } | ServerMsg::AskWithdrawn { .. } => ASKING_SINCE,
            ServerMsg::LastUpdate { .. } => 17,
            ServerMsg::AgentStatus(_) => AGENT_STATUS_SINCE,
            // An entry of orchestration's is 25's.
            ServerMsg::HistoryAdded { entry, .. } => entry.what.since(),
            ServerMsg::SessionHistory { entries, .. } => {
                entries.iter().map(|e| e.what.since()).max().unwrap_or(HISTORY_SINCE)
            }
            ServerMsg::SessionsEnded { .. } => HISTORY_SINCE,
            _ => 0,
        }
    }

    /// It ends a transfer's channel: nothing more comes on it but `Closed`,
    /// once the client closes it.
    pub fn ends_transfer(&self) -> bool {
        matches!(
            self,
            ServerMsg::ExecEnded(_)
                | ServerMsg::ReadEnded { .. }
                | ServerMsg::Written { .. }
                | ServerMsg::Failed { .. }
        )
    }

    /// What it takes of its channel's credit, which the client grants back
    /// once it has fed it to its screen (or taken it, on a transfer's
    /// channel): for a redraw (`Attached`, `Screen`), output, a piece of
    /// history, an exec's output or a file's bytes, its bytes and
    /// [`MESSAGE_CREDIT`](crate::MESSAGE_CREDIT) ([`credit_for`]); nothing for any other message.
    pub fn credited(&self) -> usize {
        match self {
            ServerMsg::Attached { screen: b, .. }
            | ServerMsg::History { bytes: b, .. }
            | ServerMsg::Output(b)
            | ServerMsg::Screen(b)
            | ServerMsg::ExecOutput { bytes: b, .. }
            | ServerMsg::Data(b) => credit_for(b.len()),
            _ => 0,
        }
    }
}
