//! Which client messages are requests, and their ids.

use crate::ClientMsg;

impl ClientMsg {
    /// The request's id, for those that have one.
    pub fn id(&self) -> Option<u64> {
        match self {
            ClientMsg::Subscribe { id, .. }
            | ClientMsg::Create { id, .. }
            | ClientMsg::Start { id, .. }
            | ClientMsg::Join { id, .. }
            | ClientMsg::Leave { id, .. }
            | ClientMsg::Attach { id, .. }
            | ClientMsg::Kill { id, .. }
            | ClientMsg::EndChecked { id, .. }
            | ClientMsg::KillAll { id, .. }
            | ClientMsg::Status { id }
            | ClientMsg::LegacyHandover { id, .. }
            | ClientMsg::Resize { id, .. }
            | ClientMsg::TakeControl { id }
            | ClientMsg::ReleaseControl { id }
            | ClientMsg::GiveControl { id, .. }
            | ClientMsg::Remove { id, .. }
            | ClientMsg::Keep { id, .. }
            | ClientMsg::Exec { id, .. }
            | ClientMsg::ReadFile { id, .. }
            | ClientMsg::WriteFile { id, .. }
            | ClientMsg::EditFile { id, .. }
            | ClientMsg::ListFolder { id, .. }
            | ClientMsg::Put { id, .. }
            | ClientMsg::Key { id, .. }
            | ClientMsg::Net { id }
            | ClientMsg::Trust { id }
            | ClientMsg::Untrust { id, .. }
            | ClientMsg::TrustName { id, .. }
            | ClientMsg::TrustAdd { id, .. }
            | ClientMsg::Machines { id }
            | ClientMsg::MachineAdd { id, .. }
            | ClientMsg::MachineRemove { id, .. }
            | ClientMsg::MachineName { id, .. }
            | ClientMsg::PairOpen { id }
            | ClientMsg::PairDial { id, .. }
            | ClientMsg::Nearby { id }
            | ClientMsg::Invite { id, .. }
            | ClientMsg::InviteWait { id, .. }
            | ClientMsg::Invites { id }
            | ClientMsg::InviteRemove { id, .. }
            | ClientMsg::ConfirmJoin { id, .. }
            | ClientMsg::LegacyHandoverInPlace { id, .. }
            | ClientMsg::Arrange { id, .. }
            | ClientMsg::EditPins { id, .. }
            | ClientMsg::LeaveForGood { id, .. }
            | ClientMsg::AttachWithHistory { id, .. }
            | ClientMsg::MachineReached { id, .. }
            | ClientMsg::MachineSsh { id, .. }
            | ClientMsg::Update { id, .. }
            | ClientMsg::LastUpdate { id }
            | ClientMsg::TurnDown { id, .. }
            | ClientMsg::CancelAsk { id }
            | ClientMsg::AskControl { id }
            | ClientMsg::MemberRole { id, .. }
            | ClientMsg::HandBack { id }
            | ClientMsg::SessionHistory { id, .. }
            | ClientMsg::SessionsEnded { id } => Some(*id),
            ClientMsg::Run { id, .. }
            | ClientMsg::Send { id, .. }
            | ClientMsg::Keys { id, .. }
            | ClientMsg::Read { id, .. }
            | ClientMsg::Caller { id } => Some(*id),
            ClientMsg::MovePrivate { id, .. } | ClientMsg::ReachedMachine { id, .. } => Some(*id),
            ClientMsg::WatchNearby { id } => Some(*id),
            ClientMsg::Worktrees { id } | ClientMsg::RemoveWorktree { id, .. } => Some(*id),
            ClientMsg::Relay(ask) => Some(ask.id()),
            ClientMsg::Forwarding(ask) => Some(ask.id()),
            ClientMsg::ChatWatch { id, .. }
            | ClientMsg::ChatOpen { id, .. }
            | ClientMsg::ChatPost { id, .. }
            | ClientMsg::ChatKeyPackages { id, .. }
            | ClientMsg::ChatKeyPackage { id, .. }
            | ClientMsg::ChatTaken { id, .. }
            | ClientMsg::ChatCannotFollow { id, .. }
            | ClientMsg::ChatDrop { id, .. }
            | ClientMsg::ChatRead { id, .. }
            | ClientMsg::Handover { id, .. }
            | ClientMsg::HandoverInPlace { id, .. }
            | ClientMsg::Ports { id }
            | ClientMsg::UsageId { id } => Some(*id),
            ClientMsg::Input(_)
            | ClientMsg::Credit { .. }
            | ClientMsg::Close
            | ClientMsg::Data(_)
            | ClientMsg::PairConfirm { .. }
            | ClientMsg::Instance { .. }
            | ClientMsg::Looking { .. }
            | ClientMsg::Seen { .. } => None,
        }
    }

    /// It goes on channel 0 (a request), not on a terminal's channel.
    pub fn is_request(&self) -> bool {
        matches!(
            self,
            ClientMsg::Subscribe { .. }
                | ClientMsg::Create { .. }
                | ClientMsg::Start { .. }
                | ClientMsg::Join { .. }
                | ClientMsg::Leave { .. }
                | ClientMsg::Attach { .. }
                | ClientMsg::Kill { .. }
                | ClientMsg::EndChecked { .. }
                | ClientMsg::KillAll { .. }
                | ClientMsg::Status { .. }
                | ClientMsg::LegacyHandover { .. }
                | ClientMsg::LegacyHandoverInPlace { .. }
                | ClientMsg::Remove { .. }
                | ClientMsg::Keep { .. }
                | ClientMsg::Exec { .. }
                | ClientMsg::ReadFile { .. }
                | ClientMsg::WriteFile { .. }
                | ClientMsg::EditFile { .. }
                | ClientMsg::ListFolder { .. }
                | ClientMsg::Put { .. }
                | ClientMsg::Key { .. }
                | ClientMsg::Net { .. }
                | ClientMsg::Trust { .. }
                | ClientMsg::Untrust { .. }
                | ClientMsg::TrustName { .. }
                | ClientMsg::TrustAdd { .. }
                | ClientMsg::Machines { .. }
                | ClientMsg::MachineAdd { .. }
                | ClientMsg::MachineRemove { .. }
                | ClientMsg::MachineName { .. }
                | ClientMsg::Invite { .. }
                | ClientMsg::InviteWait { .. }
                | ClientMsg::Invites { .. }
                | ClientMsg::InviteRemove { .. }
                | ClientMsg::PairOpen { .. }
                | ClientMsg::PairDial { .. }
                | ClientMsg::Nearby { .. }
                | ClientMsg::Arrange { .. }
                | ClientMsg::EditPins { .. }
                | ClientMsg::LeaveForGood { .. }
                | ClientMsg::AttachWithHistory { .. }
                | ClientMsg::MachineReached { .. }
                | ClientMsg::MachineSsh { .. }
                | ClientMsg::Update { .. }
                | ClientMsg::LastUpdate { .. }
                | ClientMsg::MemberRole { .. }
                | ClientMsg::SessionHistory { .. }
                | ClientMsg::SessionsEnded { .. }
                | ClientMsg::Run { .. }
                | ClientMsg::Send { .. }
                | ClientMsg::Keys { .. }
                | ClientMsg::Read { .. }
                | ClientMsg::Caller { .. }
                | ClientMsg::MovePrivate { .. }
                | ClientMsg::ReachedMachine { .. }
                | ClientMsg::WatchNearby { .. }
                | ClientMsg::Worktrees { .. }
                | ClientMsg::RemoveWorktree { .. }
                | ClientMsg::Relay(_)
                | ClientMsg::Forwarding(_)
                | ClientMsg::ChatWatch { .. }
                | ClientMsg::ChatOpen { .. }
                | ClientMsg::ChatPost { .. }
                | ClientMsg::ChatKeyPackages { .. }
                | ClientMsg::ChatKeyPackage { .. }
                | ClientMsg::ChatTaken { .. }
                | ClientMsg::ChatCannotFollow { .. }
                | ClientMsg::ChatDrop { .. }
                | ClientMsg::ChatRead { .. }
                | ClientMsg::Handover { .. }
                | ClientMsg::HandoverInPlace { .. }
                | ClientMsg::Ports { .. }
                | ClientMsg::UsageId { .. }
        )
    }
}
