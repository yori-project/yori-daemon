//! Which capability of its daemon each of this crate's features needs.

use super::Core;
use super::link::Link;
use super::speech::Speech;
use crate::Feature;
use yori_proto::capability;

impl Core {
    /// The daemon of the connection now (as its last `Welcome` listed)
    /// offers `feature`.
    pub fn can(&self, feature: Feature) -> bool {
        if feature == Feature::AgentTools {
            return self.current().is_ok_and(|link| link.can_open());
        }
        if feature == Feature::ForkConversation {
            return self.current().is_ok_and(|link| link.can_fork_conversation());
        }
        if feature == Feature::AgentHandover {
            return self.current().is_ok_and(|link| link.can_agent_handover());
        }
        if feature == Feature::Mic {
            return self.current().is_ok_and(|link| link.can_mic());
        }
        if feature == Feature::FileOps {
            return self.current().is_ok_and(|link| link.can_file_ops());
        }
        let Some(&(_, name)) = WELCOME_FEATURES.iter().find(|(offered, _)| *offered == feature) else {
            return false;
        };
        self.capabilities.lock().unwrap().iter().any(|c| c == name)
    }
}

impl Link {
    pub(super) fn can_fork_conversation(&self) -> bool {
        matches!(self.speech, Speech::One) && self.capabilities.iter().any(|c| c == capability::FORK_CONVERSATION)
    }

    pub(super) fn can_agent_handover(&self) -> bool {
        matches!(self.speech, Speech::One)
            && self.capabilities.iter().any(|c| c == capability::CHECKED_AGENT_HANDOVER)
            && self.capabilities.iter().any(|c| c == capability::CHECKED_HANDOVER_PASTE)
    }

    pub(super) fn can_mic(&self) -> bool {
        matches!(self.speech, Speech::One) && self.capabilities.iter().any(|c| c == capability::MIC)
    }

    pub(super) fn can_file_ops(&self) -> bool {
        matches!(self.speech, Speech::One) && self.capabilities.iter().any(|c| c == capability::FILE_OPS)
    }
}

/// Features determined by the last welcome alone. Forking also needs a live major-one link.
const WELCOME_FEATURES: &[(Feature, &str)] = &[
    (Feature::Sessions, capability::SESSIONS),
    (Feature::Keep, capability::KEEP),
    (Feature::Pairing, capability::PAIRING),
    (Feature::Structure, capability::STRUCTURE),
    (Feature::Program, capability::PROGRAM),
    (Feature::LeaveForGood, capability::LEAVE_FOR_GOOD),
    (Feature::History, capability::HISTORY),
    (Feature::Exec, capability::EXEC),
    (Feature::Update, capability::UPDATE),
    (Feature::Asks, capability::ASKS),
    (Feature::Roles, capability::ROLES),
    (Feature::ControlNews, capability::CONTROL_NEWS),
    (Feature::AccessNews, capability::ACCESS_NEWS),
    (Feature::SessionHistory, capability::SESSION_HISTORY),
    (Feature::AgentList, capability::AGENT_LIST),
    (Feature::Seen, capability::SEEN),
    (Feature::Orchestrate, capability::ORCHESTRATE),
    (Feature::Shared, capability::SHARED),
    (Feature::PrivateMove, capability::PRIVATE_MOVE),
    (Feature::MachineSeen, capability::MACHINE_SEEN),
    (Feature::NearbyPushed, capability::NEARBY_PUSHED),
    (Feature::Release, capability::RELEASE),
    (Feature::Worktrees, capability::WORKTREE_SIZES),
    (Feature::Conversation, capability::CONVERSATION),
    (Feature::Relays, capability::RELAY),
    (Feature::Chat, capability::CHAT),
    (Feature::CheckedEnd, capability::CHECKED_END),
    (Feature::UsageId, capability::USAGE_ID),
];
