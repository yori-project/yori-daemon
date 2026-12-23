//! Which capability of its daemon each of this crate's features needs.

use super::Core;
use crate::Feature;
use yori_proto as proto;

impl Core {
    /// The daemon of the connection now (as its last `Welcome` listed)
    /// offers `feature`.
    pub fn can(&self, feature: Feature) -> bool {
        let has = |name: &str| self.capabilities.lock().unwrap().iter().any(|c| c == name);
        match feature {
            Feature::Sessions => has("sessions"),
            Feature::Keep => has("keep"),
            Feature::Pairing => has("pairing"),
            Feature::Structure => has("structure"),
            Feature::Program => has("program"),
            Feature::LeaveForGood => has("leave-for-good"),
            Feature::History => has("history"),
            Feature::Exec => has("exec"),
            Feature::Update => has("update"),
            Feature::Asks => has("asks"),
            Feature::Roles => has("roles"),
            Feature::ControlNews => has("control-news"),
            Feature::AccessNews => has("access-news"),
            Feature::SessionHistory => has("session-history"),
            Feature::AgentList => has("agent-list"),
            Feature::Seen => has("seen"),
            Feature::Orchestrate => has("orchestrate"),
            Feature::Shared => has("shared"),
            Feature::PrivateMove => has("private-move"),
            Feature::MachineSeen => has("machine-seen"),
            Feature::NearbyPushed => has("nearby-pushed"),
            Feature::Release => has("release"),
            Feature::Worktrees => has("worktree-sizes"),
            Feature::Conversation => has("conversation"),
            Feature::Relays => has("relay"),
            Feature::Chat => has("chat"),
            Feature::CheckedEnd => has(proto::capability::CHECKED_END),
            Feature::UsageId => has(proto::capability::USAGE_ID),
        }
    }
}
