//! What this client reads, as its hello in major 1 lists it.

use yori_proto::capability::*;

/// The client protocol's capabilities whose messages this crate reads:
/// what its hello lists, so a daemon sends it a later release's case only
/// once a release of this crate lists the capability it came with. This
/// crate's own list, never the daemon's (`yori_proto::CAPABILITIES`, all
/// that are registered): a capability goes here with the code that reads
/// what it brings. `in-place` isn't here, since only `yori restart`'s own
/// connection asks a daemon to restart in place and reads its answer.
pub const CAPABILITIES_READ: &[&str] = &[
    SESSIONS,
    EVENTS,
    KEEP,
    EXEC,
    FILES,
    PUT,
    TRUST,
    MACHINES,
    PAIRING,
    INVITES,
    STRUCTURE,
    PROGRAM,
    LEAVE_FOR_GOOD,
    HISTORY,
    UPDATE,
    ASKS,
    ROLES,
    CONTROL_NEWS,
    ACCESS_NEWS,
    AGENT_STATUS,
    SESSION_HISTORY,
    AGENT_LIST,
    SEEN,
    ORCHESTRATE,
    SHARED,
    PRIVATE_MOVE,
    MACHINE_SEEN,
    REACH_KIND,
    NEARBY_PUSHED,
    RESTARTING,
    RELEASE,
    WORKTREES,
    WORKTREE_SIZES,
    CONVERSATION,
    RELAY,
    CHAT,
    FILES_NOT_READ_NEWS,
    CHECKED_END,
    NOT_THERE,
    FORWARD,
    PORTS,
    AGENT_TOOLS,
    HOME_RELAY_SETTING,
    INPUT_MODE,
    USAGE_ID,
    FORK_CONVERSATION,
    CHECKED_AGENT_HANDOVER,
    CHECKED_HANDOVER_PASTE,
    MIC,
    FILE_OPS,
    SETUP,
    APP_BRIDGE,
    SANDBOX,
];
