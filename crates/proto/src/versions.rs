//! The protocol's versions: the one this build speaks, what each added, and which one a peer speaks.

/// The protocol this build speaks, and the only one its daemon serves. Versions
/// 1 to 3 were M1's and M2's, 4 was M3's; version 5 added device keys,
/// fingerprints, the trust store's requests and `lost (kept)` terminals;
/// version 6 adds the machines a home dials and where each network connection
/// is; version 7 adds pairing and the machines nearby, and invites and what a
/// machine dialed gives in `MachineAdd`; version 8 is 7 as pairing and invites
/// merged it, each one's messages after the other's, so the two version 7
/// builds and this one never mis-read each other; version 9 adds the structure
/// documents: each session's structure in its listing, a machine's pins in an
/// owner's snapshot, their changes as events, and their edits (`Arrange`,
/// `EditPins`), each appended after every other message; version 10 adds each
/// terminal's foreground program (`TerminalInfo::program`), appended after
/// them; version 11 adds leaving a session for good (`LeaveForGood`), appended
/// after every other message; version 12 adds history before attaching
/// (`AttachWithHistory`, `History`), appended after every other message;
/// version 13 adds the client a connection is (`Instance`) and what a machine
/// said when it refused this home's key (`MachineInfo::refused` and
/// `MachineReached`), each appended after every other message; version 14
/// adds the news that the machines this home dials changed (`Change::Machines`,
/// appended after the other changes); version 15 adds the SSH address this home
/// opens a machine's folders in an editor over (`MachineInfo::ssh` and
/// `MachineSsh`, each appended after every other message); version 16 adds who
/// looks at a terminal now (`Looking` on its channel, appended after every
/// other message, and `Present::looking`, appended to `Present`); version 17
/// adds updating a machine through its daemon (`Update`, `LastUpdate` and its
/// answer, appended after every other message); version 18 adds how an ask to
/// drive ends (`TurnDown`, `CancelAsk` and `AskControl` on a terminal's
/// channel, `AskEnded` and `AskWithdrawn` back, each appended after every other
/// message, and `Present::asking`, appended to `Present`); version 19 adds
/// changing a member's role (`MemberRole`, appended after every other message
/// and answered `Done`); version 20 has the daemon tell what only it knows
/// (D27): how control moved (`ControlMoved`), handing back (`HandBack`),
/// structured notices, refusals and invite endings (`Notice`, `Refused`,
/// `InviteOver`) and the news that who has access changed (`AccessChanged`,
/// unnumbered), each appended after every other message, the subscriber's role
/// in a session (`Change::Role`), appended after the other changes, who said
/// "Not now" (`AskOutcome::TurnedDown`'s `by`), and fields appended to types
/// every version reads (`Present::you` and `ask_order`, `MemberInfo::you`,
/// `SessionInfo::role`, `InviteInfo::expires_in`), each sent in the other
/// side's shape ([`shape`](crate::shape)); version 21 adds an agent's status on its
/// terminal's channel (`AgentStatus`, appended after every other message),
/// never sent to an older client; version 22 adds each session's history
/// (`SessionHistory` and `SessionsEnded`, their answers and `HistoryAdded`,
/// each appended after every other message) and the terminal's id in
/// `Attached`, in the other side's shape; version 23 ([`AGENT_LIST_SINCE`])
/// lists each terminal's agent status and who started it to everyone who may
/// see it (`TerminalInfo::agent` and `TerminalInfo::started_by`, appended to
/// `TerminalInfo` and sent in the other side's shape);
/// version 24 ([`SEEN_SINCE`]) keeps each person's **seen** turn of a
/// terminal's agent: a client says what its person has seen (`Seen` on the
/// terminal's channel, appended after every other message), and each
/// subscriber is told only its own person's (`AgentInfo::seen`, appended to
/// `AgentInfo` and sent in the other side's shape);
/// version 25 ([`ORCHESTRATE_SINCE`], `"orchestrate"`) is the
/// orchestration, built on 24: `Run`, `Send`, `Keys`,
/// `Read` and `Caller` with their answers (`Ran`, `Text`, `Caller`)
/// appended after every other message, the refusals they come with
/// appended to [`Refusal`](crate::Refusal), and each helper's parent, the turn its
/// terminal was last asked at and whether its state moved since appended
/// to `TerminalInfo` and `AgentInfo` (after 24's `seen`) in the other
/// side's shape; version 26 ([`SHARED_SINCE`], `"shared"`)
/// says whether each session is **shared** (a person other than this
/// machine's owners has a role in it: [`SessionInfo::shared`](crate::SessionInfo::shared), appended to
/// `SessionInfo` in the other side's shape, and [`Change::Shared`](crate::Change::Shared),
/// appended after the other changes), and keeps a structure only for a
/// shared session: a solo session's tabs are each device's own, never sent;
/// version 27 ([`PRIVATE_MOVE_SINCE`], `"private-move"`) is the private
/// move, built on 26: `MovePrivate` appended after every other client message,
/// its answer `MovedPrivate` and the channel's `TakenPrivate` after every other
/// server message, [`Change::TakenPrivate`](crate::Change::TakenPrivate) after
/// the other changes (26's `Shared`),
/// [`Happened::TakenPrivate`](crate::Happened::TakenPrivate) after the other
/// entries and [`ControlHow::TakenPrivate`](crate::ControlHow::TakenPrivate)
/// after the other ways control moves, none of them ever sent to an older peer;
/// version 28 ([`MACHINE_SEEN_SINCE`], `"machine-seen"`), built on 27, has this
/// home's daemon keep when a client of the home last reached each machine it
/// dials, across restarts and crashes, and say how long ago that was by its own
/// clock ([`MachineInfo::seen_ago`](crate::MachineInfo::seen_ago), appended to
/// `MachineInfo` and sent in the other side's shape): what `MachineReached`
/// with no refusal tells it; version 29 ([`REACH_KIND_SINCE`], `"reach-kind"`),
/// built on 28, has a client say what kind of reach it tells (`ReachedMachine`,
/// appended after every other client message, never sent to an older daemon;
/// [`ReachKind`](crate::ReachKind): got in, still answering, or ended), and
/// only one that got in forgets a refusal; version 30
/// ([`NEARBY_PUSHED_SINCE`], `"nearby-pushed"`), built on 29, has the
/// daemon tell each machine nearby as it finds it, and as it goes, for as
/// long as a client watches (`WatchNearby`, appended after every other
/// client message; `WatchingNearby`, `NearbyFound`, `NearbyGone` and
/// `NearbyEnded` after every other server message, none of them ever sent to an
/// older peer); version 31 ([`RESTARTING_SINCE`], `"restarting"`), built on 30,
/// has a daemon that restarts say so as it closes its connections from other
/// machines, by their close code, nothing in a message; version 33
/// ([`RELEASE_SINCE`], `"release"`; 32 is no version: [`NO_VERSIONS`])
/// has the daemon tell every Owner of the machine the newest signed
/// release it knows of (`Release`, after every other server message, never
/// sent to an older client or to anyone who isn't an owner);
/// version 34 ([`WORKTREES_SINCE`], `"worktrees"`), built on 33, has the
/// daemon list its machine's git worktrees and remove one (`Worktrees` and
/// `RemoveWorktree`, appended after every other client message;
/// `WorktreeList` and `WorktreeRemoved` after every other server message,
/// neither ever sent to an older peer); version 35
/// ([`WORKTREE_SIZES_SINCE`], `"worktree-sizes"`), built on 34, lists only
/// what can be cleaned up, with its size on disk: a `WorktreeList` to a
/// peer of 35 holds linked worktrees only, each with its
/// [`Worktree::size`](crate::Worktree::size) (appended, in the other side's shape), and comes a
/// second time for one ask once the sizes it lacked are measured; a peer
/// of 34 is answered as before; version 37
/// ([`CONVERSATION_SINCE`], `"conversation"`; 36 is no version:
/// [`NO_VERSIONS`]) has an agent's conversation said on `Create` and
/// `Start`, kept with its terminal while its program runs
/// ([`TerminalInfo::conversation`](crate::TerminalInfo::conversation)) and recorded with its folder on the
/// history's `TerminalStarted`, each appended in the other side's shape, a
/// client's `Create` and `Start` read in its own; version
/// 38 ([`RELAY_SINCE`], `"relay"`), built on 37, is what relays need
/// ([`relay`](crate::relay)); version 39 ([`CHAT_SINCE`], `"chat"`),
/// built on 38, has a session's daemon relay its chat (`ChatWatch`,
/// `ChatOpen`, `ChatPost`, `ChatKeyPackages`, `ChatKeyPackage` and
/// `ChatTaken`, appended after every other client message;
/// `ChatWatching`, `ChatItem`, `ChatNews`, `ChatEnded`, `ChatPosted`,
/// `ChatKeyPackage` and `ChatRefused` after every other server message,
/// none of them ever sent to an older peer). Every version
/// is reset to 1 before the first release (roadmap M9).
pub const PROTOCOL_VERSION: u32 = CHAT_SINCE;

/// The oldest version `yori restart` still asks to hand over in its own
/// words: to a daemon that speaks any version from this one up to (not
/// including) [`PROTOCOL_VERSION`], it says hello in the version that
/// daemon speaks, and sends this build's `Status`, `Handover` and
/// `HandoverInPlace`. That holds only
/// while every bump keeps the restart messages as they are (their variant
/// numbers and bodies, pinned byte for byte by this crate's tests: the
/// rule in protocol.md, Rules for changing the protocol). Older daemons go
/// through the version 2 bridge.
pub const OLDEST_RESTARTABLE: u32 = 8;

/// Whether `yori restart` asks a daemon that speaks `version` to hand over
/// in this build's own restart messages, said hello to in `version`.
pub fn restartable(version: u32) -> bool {
    (OLDEST_RESTARTABLE..PROTOCOL_VERSION).contains(&version)
}

/// The protocol version an older daemon that refused a hello says it
/// speaks (`protocol 17 is not supported (this daemon speaks 16)`).
pub fn speaks(refusal: &str) -> Option<u32> {
    let (_, rest) = refusal.split_once("is not supported (this daemon speaks ")?;
    rest.split(')').next()?.trim().parse().ok()
}

/// What a client says when a daemon refused its hello for an older
/// version it speaks (`refusal`, as [`speaks`] reads it): one older than
/// 0.1.1, which this release doesn't speak to, so that side is to update.
/// `None` for any other refusal.
pub fn older_than_legacy(refusal: &str) -> Option<String> {
    let theirs = speaks(refusal).filter(|v| *v < PROTOCOL_VERSION)?;
    Some(format!(
        "it runs a Yori older than 0.1.1 (protocol {theirs}), and this Yori speaks to 0.1.1 and later: update \
         Yori there"
    ))
}

/// The version that appended [`Present::looking`](crate::Present::looking) to `Present`.
pub const LOOKING_SINCE: u32 = 16;

/// The version that appended [`Present::asking`](crate::Present::asking) to `Present`.
pub const ASKING_SINCE: u32 = 18;

/// The version the daemon tells what only it knows: its
/// new messages, and the fields it appended to types every version reads.
pub const TELLS_SINCE: u32 = 20;

/// The version that added an agent's status on its terminal's channel
/// (`AgentStatus`).
pub const AGENT_STATUS_SINCE: u32 = 21;

/// The version that added the session history (its
/// requests, their answers and `HistoryAdded`) and the terminal's id
/// in `Attached`.
pub const HISTORY_SINCE: u32 = 22;

/// The version that appended each terminal's agent status and who started
/// it to [`TerminalInfo`](crate::TerminalInfo) (`agent`, `started_by`), said by
/// `"agent-list"`. The one place its number is written: a change is
/// numbered when it merges, so a renumber changes only this.
pub const AGENT_LIST_SINCE: u32 = 23;

/// The version that keeps each person's seen turn of a terminal's agent
/// (`ClientMsg::Seen`, [`AgentInfo::seen`](crate::AgentInfo::seen)), said by
/// `"seen"`. The one place its number is written: a change is numbered
/// when it merges, so a renumber changes only this.
pub const SEEN_SINCE: u32 = 24;

/// The version of the orchestration (`Run`, `Send`, `Keys`,
/// `Read`, `Caller`, [`TerminalInfo::parent`](crate::TerminalInfo::parent),
/// [`AgentInfo::asked_at`](crate::AgentInfo::asked_at)),
/// said by `"orchestrate"`, built on [`SEEN_SINCE`]. The one place its
/// number is written: a change is numbered when it merges, so a
/// renumber changes only this.
pub const ORCHESTRATE_SINCE: u32 = 25;

/// The version that says whether each session is shared and keeps a
/// structure only for a shared one ([`SessionInfo::shared`](crate::SessionInfo::shared),
/// [`Change::Shared`](crate::Change::Shared)), said by `"shared"`, built on
/// [`ORCHESTRATE_SINCE`]. The one place its number is written: whichever of
/// two additions in flight merges second renumbers only this.
pub const SHARED_SINCE: u32 = 26;

/// The version of the private move (`MovePrivate`,
/// `MovedPrivate`, `TakenPrivate`, [`Change::TakenPrivate`](crate::Change::TakenPrivate) and
/// [`Happened::TakenPrivate`](crate::Happened::TakenPrivate)), said by `"private-move"`, built on
/// [`SHARED_SINCE`]. The one place its number is written: a version
/// is numbered when it merges, so a renumber changes only
/// this.
pub const PRIVATE_MOVE_SINCE: u32 = 27;

/// The version whose daemon keeps when a client of its home last reached
/// each machine it dials
/// ([`MachineInfo::seen_ago`](crate::MachineInfo::seen_ago)), said by
/// `"machine-seen"`, built on [`PRIVATE_MOVE_SINCE`]. The one place its number
/// is written: a change is numbered when it merges, so a renumber
/// changes only this.
pub const MACHINE_SEEN_SINCE: u32 = 28;

/// The version whose daemon is told what kind of reach a client of its
/// home tells of a machine (`ClientMsg::ReachedMachine`,
/// [`ReachKind`](crate::ReachKind)), said by `"reach-kind"`, built on
/// [`MACHINE_SEEN_SINCE`]: only a client that got in forgets a refusal. The one
/// place its number is written: a change is numbered when it merges, so
/// a renumber changes only this.
pub const REACH_KIND_SINCE: u32 = 29;

/// The version whose daemon tells each machine nearby as it finds it, and
/// as it goes, while a client watches (`ClientMsg::WatchNearby`,
/// `ServerMsg::WatchingNearby`, `NearbyFound`, `NearbyGone`, `NearbyEnded`),
/// said by `"nearby-pushed"`, built on [`REACH_KIND_SINCE`]. The one place its
/// number is written: a change is numbered when it merges, so a renumber
/// changes only this.
pub const NEARBY_PUSHED_SINCE: u32 = 30;

/// The version whose daemon, when it restarts (a handover, or a restart
/// in place), closes its connections from other machines saying so: the
/// transport's "restarting" close code (`yori_net::quic`), no message, said by
/// `"restarting"`. A client that hears it says "connecting…" and dials again
/// through refusals, for as long as a handshake may take, before it says
/// "offline". A peer older than this reads the code as a close with nothing to
/// say, so it is sent to every peer. Built on [`NEARBY_PUSHED_SINCE`]. The one
/// place its number is written: a change is numbered when it merges, so
/// a renumber changes only this.
pub const RESTARTING_SINCE: u32 = 31;

/// The version whose daemon tells every Owner of the machine the newest
/// signed release it knows of (`ServerMsg::Release`), said
/// by `"release"`. Built on [`RESTARTING_SINCE`]: the number between them
/// is no version ([`NO_VERSIONS`]). Released, so its number stays.
pub const RELEASE_SINCE: u32 = 33;

/// The numbers no version has. Each was kept for a change that merged
/// after the number past it was released, and that took the next free
/// number instead, since a peer of a released version must never be read
/// as knowing what came after it: 32, kept for [`WORKTREES_SINCE`] while
/// [`RELEASE_SINCE`] was released; 36, kept for relays and the chat while
/// [`CONVERSATION_SINCE`] was ([`RELAY_SINCE`], [`CHAT_SINCE`]). No daemon or client ever
/// said hello in one; one that did would be sent, and read as sending,
/// what the version before it has and nothing more.
pub const NO_VERSIONS: [u32; 2] = [32, 36];

/// The version whose daemon lists its machine's git worktrees and removes
/// one (`ClientMsg::Worktrees`, `RemoveWorktree`, `ServerMsg::WorktreeList`,
/// `WorktreeRemoved`), said by `"worktrees"`. Built on
/// [`RELEASE_SINCE`]. The one place its number is written: a change
/// is numbered when it merges, so a renumber changes only this.
pub const WORKTREES_SINCE: u32 = 34;

/// The version whose daemon lists only what can be cleaned up, with each
/// worktree's size on disk ([`Worktree::size`](crate::Worktree::size), a `WorktreeList` without
/// main checkouts, sent a second time once measured),
/// said by `"worktree-sizes"`. Built on [`WORKTREES_SINCE`], which was
/// released: a peer of that version is answered as it always was. The one
/// place its number is written: a change is numbered when it
/// merges, so a renumber changes only this.
pub const WORKTREE_SIZES_SINCE: u32 = 35;

/// The version whose daemon keeps an agent's conversation with its
/// terminal (`Create`'s and `Start`'s `conversation`,
/// [`TerminalInfo::conversation`](crate::TerminalInfo::conversation), `TerminalStarted`'s conversation and
/// folder), said by `"conversation"`. Built on
/// [`WORKTREE_SIZES_SINCE`]: the number between them is no version
/// ([`NO_VERSIONS`]). Released, so its number stays.
pub const CONVERSATION_SINCE: u32 = 37;

/// The version whose daemon knows of relays ([`relay`](crate::relay): `ClientMsg::Relay`,
/// `ServerMsg::HomeRelay`, [`MachineInfo::relay`](crate::MachineInfo::relay) and the `anywhere` of
/// [`PairingInfo`](crate::PairingInfo) and [`InviteInfo`](crate::InviteInfo)),
/// said by `"relay"`. Built on [`CONVERSATION_SINCE`]. The one place its number
/// is written: a change is numbered when it merges, so a renumber
/// changes only this.
pub const RELAY_SINCE: u32 = 38;

/// The version whose daemon relays each session's chat (the chat requests
/// and what answers them: [`chat`](crate::chat)), said by `"chat"`.
/// Built on [`RELAY_SINCE`]. The one place its number is written: a
/// change is numbered when it merges, so a renumber changes only this.
pub const CHAT_SINCE: u32 = 39;

/// The version a daemon that welcomed a hello in `hello`, saying it can do
/// `capabilities`, speaks as far as what it sends goes: from version 17 a
/// daemon lets a client of any version in without saying its own, so a later
/// one is told by what it can do: `"chat"` came with [`CHAT_SINCE`],
/// `"relay"` with [`RELAY_SINCE`],
/// `"conversation"` with [`CONVERSATION_SINCE`],
/// `"worktree-sizes"` with [`WORKTREE_SIZES_SINCE`],
/// `"worktrees"` with [`WORKTREES_SINCE`], `"release"` with
/// [`RELEASE_SINCE`],
/// `"restarting"` came with [`RESTARTING_SINCE`],
/// `"nearby-pushed"` came with [`NEARBY_PUSHED_SINCE`], `"reach-kind"`
/// with [`REACH_KIND_SINCE`], `"machine-seen"` with
/// [`MACHINE_SEEN_SINCE`], `"private-move"`
/// with [`PRIVATE_MOVE_SINCE`], `"shared"` with
/// [`SHARED_SINCE`], `"orchestrate"` with [`ORCHESTRATE_SINCE`], `"seen"` with
/// [`SEEN_SINCE`], `"agent-list"` with [`AGENT_LIST_SINCE`],
/// `"session-history"` with 22, `"agent-status"` with 21, `"control-news"`
/// with 20, `"roles"` with 19 and `"asks"` with 18.
/// Older daemons refuse other versions, so a client says hello in theirs.
pub fn daemon_version(hello: u32, capabilities: &[String]) -> u32 {
    let can = |c: &str| capabilities.iter().any(|have| have == c);
    let speaks = if !can("asks") {
        ASKING_SINCE - 1
    } else if !can("roles") {
        ASKING_SINCE
    } else if !can("control-news") {
        TELLS_SINCE - 1
    } else if !can("agent-status") {
        AGENT_STATUS_SINCE - 1
    } else if !can("session-history") {
        HISTORY_SINCE - 1
    } else if !can("agent-list") {
        AGENT_LIST_SINCE - 1
    } else if !can("seen") {
        SEEN_SINCE - 1
    } else if !can("orchestrate") {
        ORCHESTRATE_SINCE - 1
    } else if !can("shared") {
        SHARED_SINCE - 1
    } else if !can("private-move") {
        PRIVATE_MOVE_SINCE - 1
    } else if !can("machine-seen") {
        MACHINE_SEEN_SINCE - 1
    } else if !can("reach-kind") {
        REACH_KIND_SINCE - 1
    } else if !can("nearby-pushed") {
        NEARBY_PUSHED_SINCE - 1
    } else if !can("restarting") {
        RESTARTING_SINCE - 1
    } else if !can("release") {
        // Not the number before the release's: no daemon speaks that one
        // ([`NO_VERSIONS`]).
        RESTARTING_SINCE
    } else if !can("worktrees") {
        WORKTREES_SINCE - 1
    } else if !can("worktree-sizes") {
        WORKTREE_SIZES_SINCE - 1
    } else if !can("conversation") {
        // Not the number before the conversation's: no daemon speaks that
        // one ([`NO_VERSIONS`]).
        WORKTREE_SIZES_SINCE
    } else if !can("relay") {
        CONVERSATION_SINCE
    } else if !can("chat") {
        RELAY_SINCE
    } else {
        hello
    };
    speaks.min(hello)
}
