//! The daemon's scenarios (every one but those of app people, which are
//! the app's end's), one file per area. Each is listed in [`all`]: one that
//! isn't would be dead code, which `just check` refuses.

use yori_scenario::Scenario;

mod agent_handover;
mod agent_tools;
mod agents;
mod chat;
mod chat_kept;
mod chat_writers;
mod checked_end;
mod control;
mod events;
mod file_ops;
mod fixture_shell;
mod fork_conversation;
mod forwards;
mod going_direct;
mod invites;
mod kept_chats;
mod legacy_connect;
mod legacy_together;
mod legacy_update;
mod limits;
mod mic;
mod network;
mod new_network;
mod pairing;
mod persist;
mod ports;
mod printed_pid;
mod private;
mod relay;
mod released;
mod remote;
mod restart;
mod sharing;
mod ssh;
mod stopping;
mod structure;
mod typed;
mod update;
mod worktrees;

pub(crate) fn all() -> Vec<&'static Scenario> {
    on_one_machine()
        .into_iter()
        .chain(between_machines())
        .chain(agents_updates_and_worktrees())
        .chain(through_a_relay())
        .chain(restarting_and_stopping())
        .chain(session_chat())
        .chain(forwards())
        .chain(mic_passthrough())
        .chain(files_changed())
        .chain(beside_a_release())
        .chain(beside_legacy())
        .collect()
}

/// Sessions on one machine: sharing, control, events, what persists and
/// limits.
fn on_one_machine() -> [&'static Scenario; 16] {
    [
        &sharing::FIRST_OWNER_DRIVES_AND_A_LATE_JOINER_SEES_THE_SCREEN,
        &control::A_VIEWER_ONLY_WATCHES,
        &control::AN_OWNER_TAKES_CONTROL_WITHOUT_ASKING,
        &control::EDITOR_ASKS_AND_DRIVER_HANDS_OVER,
        &control::EDITOR_ASKS_AND_DRIVER_HANDS_OVER_AT_THE_COMMAND_LINE,
        &control::WHEN_THE_DRIVER_LEAVES_NOBODY_DRIVES,
        &control::TWO_TERMINALS_IN_ONE_SESSION_TWO_DIFFERENT_DRIVERS,
        &sharing::ENDING_A_TERMINAL_TELLS_EVERYONE,
        &sharing::DETACH_AND_REATTACH_LATER,
        &sharing::THE_WINDOW_TITLE_SHOWS_WHO_DRIVES_AND_WHOS_HERE,
        &sharing::A_SLOW_SUBSCRIBER_IS_REDRAWN_NEVER_SHOWN_TORN_OUTPUT,
        &events::EVENTS_ARRIVE_IN_ORDER_ACROSS_RECONNECTS,
        &kept_chats::KEPT_CHATS_RESUME_IN_THEIR_OWN_PANES,
        &persist::STATE_SURVIVES_A_DAEMON_RESTART,
        &persist::A_KEPT_TERMINAL_RETURNS_AS_A_SHELL_AFTER_A_SIMULATED_REBOOT,
        &limits::A_TERMINAL_STOPS_AT_ITS_PROCESS_CAP,
    ]
}

/// Machines reaching each other directly: remote work, pairing, invites,
/// SSH, the shared layout and private terminals.
fn between_machines() -> [&'static Scenario; 16] {
    [
        &remote::EXEC_ON_A_MACHINE,
        &remote::FILE_EDIT_ON_A_MACHINE,
        &remote::PUT_ON_A_MACHINE,
        &network::TWO_MACHINES_CONNECT_DIRECTLY_BY_KEY,
        &network::A_PARTITION_HEALS_WITH_NO_LOST_OUTPUT,
        &pairing::PAIRING_ON_A_LAN_WITH_MATCHING_CODES,
        &pairing::MISMATCHED_PAIRING_CODES_REFUSE,
        &network::A_PEEK_FROM_THE_COMMAND_LINE_TYPES_WHEN_IT_IS_THE_OWNERS,
        &invites::JOIN_WITH_A_KEY_CODE_AS_AN_EDITOR,
        &invites::AN_EXPIRED_KEY_CODE_IS_REFUSED,
        &invites::REMOVING_A_MEMBER_DISCONNECTS_THEM_AT_ONCE,
        &invites::REMOVING_A_MEMBER_DISCONNECTS_THEM_AT_ONCE_AT_THE_COMMAND_LINE,
        &ssh::SSH_BOOTSTRAP_INSTALLS_AND_PAIRS_A_SERVER,
        &structure::THE_SAME_WORKSPACE_ON_A_SECOND_DEVICE_BY_PROTOCOL,
        &private::AN_OWNER_MOVES_A_TERMINAL_OF_A_SHARED_SESSION_TO_A_PRIVATE_ONE,
        &checked_end::A_CHECKED_END_NAMES_WHO_IS_ON_IT_AND_ENDS_IT_ONCE_THEY_ARE_NAMED,
    ]
}

/// Agents, updates and worktrees.
fn agents_updates_and_worktrees() -> [&'static Scenario; 15] {
    [
        &agents::THE_DAEMON_KEEPS_AN_AGENTS_STATUS,
        &agents::AN_AGENTS_HELPERS_BELONG_TO_IT_AND_END_WITH_IT,
        &agents::YORI_WAIT_RETURNS_WHEN_THE_TURN_OWED_HAS_ENDED,
        &agents::AN_AGENT_TYPES_ONLY_BETWEEN_PEOPLES_KEYS_AND_NEVER_TAKES_A_TERMINAL,
        &agent_handover::AN_OWNER_REVIEWS_A_HANDOVER,
        &agent_tools::AGENT_TOOLS_IN_A_SCRATCH_HOME,
        &fork_conversation::AN_OWNER_FORKS_A_CONVERSATION,
        &update::YORI_UPDATE_INSTALLS_A_SIGNED_RELEASE_AND_KEEPS_TERMINALS,
        &update::A_RELEASE_SIGNED_BY_ANOTHER_KEY_IS_REFUSED,
        &update::ANOTHER_MACHINE_IS_UPDATED_THROUGH_ITS_DAEMON,
        &update::A_DAEMON_NOTICES_A_NEWER_SIGNED_RELEASE_AND_TELLS_ITS_OWNERS,
        &worktrees::THE_DAEMON_LISTS_THE_LINKED_WORKTREES_UNDER_ITS_HOME,
        &worktrees::THE_DAEMON_REMOVES_A_LINKED_WORKTREE_AND_NEVER_A_MAIN_CHECKOUT,
        &worktrees::A_MEMBER_OF_A_SHARED_SESSION_IS_REFUSED_THE_WORKTREES,
        &worktrees::THE_DAEMON_TELLS_EACH_WORKTREES_SIZE_ONCE_IT_HAS_MEASURED_IT,
    ]
}

/// Through a relay, and going direct.
fn through_a_relay() -> [&'static Scenario; 10] {
    [
        &relay::A_RELAY_PASSES_A_SESSION_BETWEEN_TWO_MACHINES_WHOSE_NETWORK_IS_CUT,
        &relay::A_RELAY_THAT_MEDDLES_IS_NEVER_LET_IN_AND_ONE_WHOSE_CERTIFICATE_FAILS_IS_REFUSED,
        &going_direct::MACHINES_DIALED_THROUGH_THE_RELAY_GO_DIRECT_AND_BACK,
        &relay::PAIRING_AND_JOINING_BY_A_Y1_ADDRESS_ACROSS_THE_RELAY,
        &relay::A_KEY_PAST_ITS_LIMITS_IS_SLOWED_AND_AN_ADDRESS_PAST_ITS_HANDSHAKES_WAITS_FOR_THEM,
        &relay::A_RELAY_THAT_RESTARTS_IS_COME_BACK_TO,
        &relay::JOINING_FROM_ANYWHERE_A_MACHINE_THAT_WAS_AT_NO_RELAY,
        &relay::THE_RELAY_ISNT_TURNED_OFF_FROM_A_DEVICE_THAT_REACHES_ITS_MACHINE_ONLY_THROUGH_IT,
        &going_direct::A_MACHINE_REACHED_BY_ITS_Y1_ADDRESS_IS_REACHED_DIRECTLY_WHILE_ITS_RELAY_IS_DOWN,
        &new_network::A_MACHINE_THAT_MOVES_TO_ANOTHER_NETWORK_KEEPS_WHAT_IS_TYPED_THROUGH_ITS_RELAY,
    ]
}

/// The daemon restarted, crashing or stopped: its terminals keep running.
fn restarting_and_stopping() -> [&'static Scenario; 3] {
    [
        &restart::RESTARTING_THE_DAEMON_KEEPS_PROGRAMS_AND_SCREENS,
        &restart::JUST_INSTALL_FROM_INSIDE_A_TERMINAL_KEEPS_IT_RUNNING,
        &stopping::STOPPING_THIS_MACHINES_DAEMON_KEEPS_ITS_TERMINALS_RUNNING,
    ]
}

/// A session's chat.
fn session_chat() -> [&'static Scenario; 5] {
    [
        &chat::TWO_PEOPLE_IN_A_SESSION_CHAT_BOTH_WAYS_WITH_A_THIRD_A_GROUP,
        &chat_kept::NO_DAEMON_KEEPS_A_MESSAGE_OR_A_CHAT_KEY_AND_A_DEVICE_AWAY_CATCHES_UP,
        &chat::A_NEWCOMER_SEES_THE_WHOLE_CHAT_ONE_REMOVED_READS_NOTHING_AFTER_AND_ONE_LET_IN_OTHERWISE_WAITS,
        &chat_writers::ONLY_THOSE_IN_THE_CHAT_WRITE_TO_IT_VIEWERS_TOO,
        &chat::A_MACHINE_PAIRED_AT_THE_COMMAND_LINE_IS_LET_INTO_THE_CHAT_BY_THE_CLIENT_IT_PAIRED_THROUGH,
    ]
}

/// A terminal's ports, and a machine's ports forwarded to this device.
fn forwards() -> [&'static Scenario; 8] {
    [
        &forwards::AN_OWNERS_DEVICE_FORWARDS_A_MACHINES_PORT_AND_A_MEMBERS_IS_REFUSED,
        &forwards::A_SERVER_AT_EITHER_LOOPBACK_ADDRESS_IS_REACHED,
        &forwards::A_TERMINAL_DRIVEN_WHILE_A_FORWARD_DOWNLOADS_ECHOES_AS_PROMPTLY,
        &forwards::A_FORWARD_GOES_THROUGH_A_RELAY_AND_DIALS_AGAIN_ONCE_ITS_CONNECTION_ENDED,
        &forwards::A_FORWARD_LISTENS_AT_THE_MACHINES_PORT_WHEN_FREE_AND_SAYS_WHEN_IT_ISNT,
        &forwards::A_FORWARD_OUTLIVES_ITS_SERVERS_RESTART_AND_ITS_DAEMONS_UNTIL_STOPPED,
        &ports::A_TERMINALS_PORTS_ARE_TOLD_TO_THE_MACHINES_OWNERS,
        &forwards::EACH_FORWARD_REFUSAL_IS_IN_THE_DAEMONS_WORDS,
    ]
}

/// Microphone pass-through (M10i).
fn mic_passthrough() -> [&'static Scenario; 4] {
    [
        &mic::A_LINUX_TERMINAL_CAPTURES_PASSED_MIC_AND_SURVIVES_RESTART,
        &mic::MIC_AUTHORITY_ISOLATION_AND_HISTORY_IN_A_SHARED_SESSION,
        &mic::MIC_OVER_SHAPED_AND_RELAYED_LINKS_KEEPS_TYPING_PROMPT,
        &mic::MIC_SWITCHES_CLEANLY_BETWEEN_TERMINALS_AND_WINDOWS,
    ]
}

/// A machine's files created, renamed and deleted by its owners (M5w).
fn files_changed() -> [&'static Scenario; 2] {
    [
        &file_ops::AN_OWNER_CREATES_RENAMES_AND_UPLOADS_FILES_HERE_AND_ON_ANOTHER_MACHINE_REPLACING_NONE,
        &file_ops::AN_OWNER_DELETES_FILES_AND_FOLDERS_NEVER_A_HOME_AND_A_MEMBER_CHANGES_NONE,
    ]
}

/// This build beside a published release. (A released daemon
/// through this build's relay is the relay's own test.)
fn beside_a_release() -> [&'static Scenario; 2] {
    [
        &released::THIS_BUILDS_MACHINES_PASS_PACKETS_THROUGH_A_RELEASED_RELAY,
        &stopping::THIS_BUILDS_YORI_STOP_STOPS_A_RELEASED_DAEMON,
    ]
}

/// Beside release 0.1.1, whose protocols are legacy: it takes this build
/// as an update, and the two work together.
fn beside_legacy() -> [&'static Scenario; 7] {
    [
        &legacy_update::A_MACHINE_ON_0_1_1_TAKES_THIS_BUILD_AS_AN_UPDATE,
        &legacy_update::A_SERVICE_ON_0_1_1_TAKES_THIS_BUILD_IN_PLACE,
        &legacy_together::MACHINES_OF_0_1_1_AND_THIS_BUILD_PAIR_BOTH_WAYS,
        &legacy_together::MACHINES_OF_0_1_1_AND_THIS_BUILD_PAIR_THROUGH_THE_DEPLOYED_RELAY_AND_THE_LATEST,
        &legacy_together::MACHINES_OF_0_1_1_AND_THIS_BUILD_JOIN_EACH_OTHERS_SESSIONS,
        &legacy_together::EACH_RELEASES_COMMAND_LINE_USES_THE_OTHERS_DAEMON,
        &legacy_connect::YORI_CONNECT_TAKES_A_0_1_1_SERVER_TO_THIS_BUILD_AND_NEVER_BACK,
    ]
}
