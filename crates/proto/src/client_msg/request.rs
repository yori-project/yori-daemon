//! Which client messages are requests, and their ids.

use crate::ClientMsg;

impl ClientMsg {
    /// The request's id, for those that have one.
    pub fn id(&self) -> Option<u64> {
        match self {
            ClientMsg::Relay(ask) => Some(ask.id()),
            ClientMsg::Forwarding(ask) => Some(ask.id()),
            ClientMsg::Browser(b) => Some(b.id()),
            ClientMsg::AppBridge(b) => Some(b.id()),
            ClientMsg::FileOp(op) => Some(op.id()),
            _ => self.session_id().or_else(|| self.machine_id()),
        }
    }

    fn session_id(&self) -> Option<u64> {
        match self {
            ClientMsg::AgentHandover { id, .. }
            | ClientMsg::Create { id, .. }
            | ClientMsg::ForkConversation { id, .. }
            | ClientMsg::Subscribe { id, .. }
            | ClientMsg::Start { id, .. }
            | ClientMsg::Join { id, .. }
            | ClientMsg::Leave { id, .. }
            | ClientMsg::Attach { id, .. }
            | ClientMsg::AttachWithHistory { id, .. }
            | ClientMsg::Kill { id, .. }
            | ClientMsg::EndChecked { id, .. }
            | ClientMsg::KillAll { id, .. }
            | ClientMsg::Status { id }
            | ClientMsg::Resize { id, .. }
            | ClientMsg::TakeControl { id }
            | ClientMsg::ReleaseControl { id }
            | ClientMsg::GiveControl { id, .. }
            | ClientMsg::Remove { id, .. }
            | ClientMsg::Keep { id, .. }
            | ClientMsg::Arrange { id, .. }
            | ClientMsg::EditPins { id, .. }
            | ClientMsg::LeaveForGood { id, .. }
            | ClientMsg::TurnDown { id, .. }
            | ClientMsg::CancelAsk { id }
            | ClientMsg::AskControl { id }
            | ClientMsg::MemberRole { id, .. }
            | ClientMsg::HandBack { id }
            | ClientMsg::SessionHistory { id, .. }
            | ClientMsg::SessionsEnded { id }
            | ClientMsg::Run { id, .. }
            | ClientMsg::Send { id, .. }
            | ClientMsg::Keys { id, .. }
            | ClientMsg::Read { id, .. }
            | ClientMsg::Caller { id }
            | ClientMsg::MovePrivate { id, .. }
            | ClientMsg::ChatWatch { id, .. }
            | ClientMsg::ChatOpen { id, .. }
            | ClientMsg::ChatPost { id, .. }
            | ClientMsg::ChatKeyPackages { id, .. }
            | ClientMsg::ChatKeyPackage { id, .. }
            | ClientMsg::ChatTaken { id, .. }
            | ClientMsg::ChatCannotFollow { id, .. }
            | ClientMsg::ChatDrop { id, .. }
            | ClientMsg::ChatRead { id, .. }
            | ClientMsg::MicStart { id, .. }
            | ClientMsg::MicStop { id } => Some(*id),
            _ => None,
        }
    }

    fn machine_id(&self) -> Option<u64> {
        match self {
            ClientMsg::LegacyHandover { id, .. }
            | ClientMsg::LegacyHandoverInPlace { id, .. }
            | ClientMsg::Handover { id, .. }
            | ClientMsg::HandoverInPlace { id, .. }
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
            | ClientMsg::MachineReached { id, .. }
            | ClientMsg::MachineSsh { id, .. }
            | ClientMsg::ReachedMachine { id, .. }
            | ClientMsg::PairOpen { id }
            | ClientMsg::PairDial { id, .. }
            | ClientMsg::Nearby { id }
            | ClientMsg::WatchNearby { id }
            | ClientMsg::Invite { id, .. }
            | ClientMsg::InviteWait { id, .. }
            | ClientMsg::Invites { id }
            | ClientMsg::InviteRemove { id, .. }
            | ClientMsg::ConfirmJoin { id, .. }
            | ClientMsg::Update { id, .. }
            | ClientMsg::LastUpdate { id }
            | ClientMsg::Worktrees { id }
            | ClientMsg::RemoveWorktree { id, .. }
            | ClientMsg::Ports { id }
            | ClientMsg::OpenInApp { id, .. }
            | ClientMsg::WatchAppActions { id }
            | ClientMsg::Setup { id, .. }
            | ClientMsg::Sandbox { id, .. }
            | ClientMsg::UsageId { id } => Some(*id),
            _ => None,
        }
    }

    /// It goes on channel 0 (a request), not on a terminal's channel.
    pub fn is_request(&self) -> bool {
        // Only these requests with an id use a channel already open.
        self.id().is_some()
            && !matches!(
                self,
                Self::Resize { .. }
                    | Self::TakeControl { .. }
                    | Self::ReleaseControl { .. }
                    | Self::GiveControl { .. }
                    | Self::ConfirmJoin { .. }
                    | Self::TurnDown { .. }
                    | Self::CancelAsk { .. }
                    | Self::AskControl { .. }
                    | Self::HandBack { .. }
                    | Self::MicStart { .. }
                    | Self::MicStop { .. }
            )
    }
}
