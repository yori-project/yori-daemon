//! Daemon messages, kept in legacy variant order for wire compatibility.

mod facts;

use crate::{
    Again, AgentStatus, AskOutcome, BranchOutcome, Change, ChatEnd, ChatItem, ChatRefusal, ChatStatus, ControlMove,
    DaemonStatus, DirectPaths, EndedSession, Entry, ExecEnd, FileInfo, FilesNotRead, Fingerprint, HistoryEntry,
    InputMode, InviteEnd, InviteInfo, JoinOutcome, KeyInfo, LimitsStatus, MachineInfo, NearbyMachine, NetStatus,
    Notice, PairCode, PairEnd, PairingInfo, Person, Pins, Placed, Port, Presence, Refusal, Repository, ScreenText,
    SessionInfo, Stream, TrustInfo, TrustedDevice, Untrusted, UpdateReport, forwards, relay,
};
use anyhow::Result;
use bytes::Bytes;
use serde::{Deserialize, Serialize};

/// Replies on channel 0, and terminal updates on their own channels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerMsg {
    // Channel 0.
    /// Visible subscribed sessions at `seq` in daemon `epoch`: answers `Subscribe`
    /// with its id, or follows `Missed` without one. Later events follow in order.
    /// A client drops other epochs' sessions. `pins` is present only for a machine
    /// Owner subscribing to every session, containing that machine's pins and groups.
    Snapshot { id: Option<u64>, epoch: u64, seq: u64, sessions: Vec<SessionInfo>, pins: Option<Pins> },
    /// The answer to `Subscribe` with an `after` whose events are still
    /// kept: they follow, up to `seq` (where the daemon is now), then live.
    Resumed { id: u64, seq: u64 },
    /// One change to what a `Snapshot` holds. `seq` grows by one for each
    /// change on the daemon (across planned restarts too); a connection
    /// that may not see every session sees gaps.
    Event { seq: u64, change: Change },
    /// Events this subscriber was owed are gone: it fell behind (more than
    /// [`KEPT_EVENTS`](crate::KEPT_EVENTS) waited for it), or resumed from a seq the daemon no
    /// longer keeps or from another epoch. A fresh `Snapshot` follows.
    Missed,
    /// The answer to `Create` and `Start`: the new terminal's address,
    /// `session/number` (or `session/name`).
    Created { id: u64, terminal: String },
    /// The answer to `Join`: the session as it is now.
    Joined { id: u64, session: SessionInfo },
    /// The answer to `Status`.
    Status { id: u64, status: DaemonStatus, limits: LimitsStatus },
    /// The answer to `Handover`: this many terminals are (or would be) handed over.
    HandoverOk { id: u64, terminals: u32 },

    // Either channel.
    /// The answer to a request that has none of its own (`Kill`,
    /// `KillAll`, and a terminal channel's `Resize` and control requests):
    /// it was done. What it changed arrives as it happens (`Presence`,
    /// `Exited`).
    Done { id: u64 },
    /// A request failed (`id`: the request's, and nothing changed), or,
    /// without an id, a notice: a terminal is unreachable, or a message
    /// couldn't be sent (too big for a frame). Errors never end the
    /// connection.
    Error { id: Option<u64>, message: String },

    // A terminal's channel.
    /// The answer to `Attach`, the first message on the channel it opened:
    /// the terminal's address (`session/number`, or `session/name`), its
    /// size and its screen as it is now. Live output follows. The
    /// terminal's id too: a
    /// client attaches again by it, never by what a listing says is at the
    /// address.
    Attached { id: u64, terminal: String, cols: u16, rows: u16, screen: Bytes, terminal_id: Option<u64> },
    /// Program output, in order, without clipboard reads.
    Output(Bytes),
    /// The screen as it is now, from scratch, after this channel fell
    /// behind: never the output it missed. It carries no size: the
    /// `Presence` right after it does, so a client keeps the redraw until
    /// that `Presence` comes and draws it at that size.
    Screen(Bytes),
    /// Who is here, who drives and the terminal's size. Sent on every change.
    Presence(Presence),
    /// Someone asks the driver for control (sent to every connection of
    /// the person who drives, D26).
    ControlRequested { by: u64 },
    /// The screen just sent (`Attached` or `Screen`), or the one being
    /// drawn, was rebuilt from the output its holder kept, after a daemon
    /// crash or a gap in the output: older lines may be missing, or drawn
    /// at another size.
    ScreenApproximate,
    /// The program ended. The channel stays open, sending nothing more,
    /// until the client closes it.
    Exited { code: Option<u32> },
    /// The terminal was lost: its holder stopped without saying how the
    /// program ended. As `Exited`, the channel then waits to be closed.
    Lost,
    /// The answer to `Close`: the channel's last message. Its number may be
    /// given to the next terminal attached.
    Closed,

    // Channel 0.
    /// The answer to `EditFile`: the file as it is now.
    Edited { id: u64, file: FileInfo },
    /// The answer to `ListFolder`: the folder's path as resolved (symlinks
    /// followed), its entries by name, and whether it had more than
    /// [`MAX_LISTED`](crate::MAX_LISTED).
    Listing { id: u64, folder: String, entries: Vec<Entry>, cut: bool },

    // A transfer's channel: its first message
    // answers the request that opened it, and one of its last four ends it.
    /// The answer to `Exec`: the command runs. `ExecOutput` follows.
    ExecStarted { id: u64 },
    /// The answer to `ReadFile`: the file (its path as resolved), whose
    /// bytes follow as `Data`.
    Reading { id: u64, file: FileInfo },
    /// The answer to `WriteFile` and `Put`: send the bytes, as `Data`.
    Ready { id: u64 },
    /// An exec's output, as it was written, at most [`MAX_EXEC_OUTPUT`](crate::MAX_EXEC_OUTPUT) of
    /// each stream. Counts against the channel's credit.
    ExecOutput { stream: Stream, bytes: Bytes },
    /// Bytes of a file being read. Counts against the channel's credit.
    Data(Bytes),
    /// The daemon has written this many more of an upload's bytes
    /// (`WriteFile`, `Put`): that much credit back for its `Data`.
    Credit { bytes: u32 },
    /// The exec ended: how, and whether its output was cut. Its channel's
    /// last message before `Closed`.
    ExecEnded(ExecEnd),
    /// Every byte of the read was sent (`cut`: the file had more than
    /// [`MAX_READ`](crate::MAX_READ)). Its channel's last message before `Closed`.
    ReadEnded { cut: bool },
    /// The upload is written: the file as it is now (for a put, in the
    /// terminal's folder). Its channel's last message before `Closed`.
    Written { file: FileInfo },
    /// The transfer couldn't finish, and why: nothing was written (an
    /// upload's partial file is removed), or a read or an exec stopped
    /// (its holder stopped). Its channel's last message before `Closed`.
    /// `refusal`: the same as a value, where it is one, to a client whose
    /// hello listed `file-ops`. Major 1's alone.
    Failed {
        message: String,
        #[serde(skip)]
        refusal: Option<Refusal>,
    },

    // Channel 0.
    /// The answer to `Key`.
    Key { id: u64, key: KeyInfo },
    /// The answer to `Net`.
    Net { id: u64, net: NetStatus },
    /// The answer to `Trust`.
    Trust { id: u64, trust: TrustInfo },
    /// The answer to `Untrust`: who it was, and what ended (or, with
    /// `check`, would end).
    Untrusted { id: u64, untrusted: Untrusted },
    /// The answer to `TrustAdd`: the device as it is trusted now.
    Trusted { id: u64, device: TrustedDevice },

    // Channel 0.
    /// The answer to `Machines`.
    Machines { id: u64, machines: Vec<MachineInfo> },
    /// The answer to `MachineAdd`: the machine as this home dials it now.
    MachineAdded { id: u64, machine: MachineInfo },

    // A pairing's channel.
    /// The first message on the channel `PairOpen` or `PairDial` opens.
    Pairing { id: u64, pairing: PairingInfo },
    /// Someone dialed in (a window), or the machine dialed answered: the
    /// code to compare, and who the other machine says it is. Answer with
    /// `PairConfirm`.
    PairCode(PairCode),
    /// The other side's person said yes.
    PairConfirmed,
    /// One attempt ended: paired, or refused saying why (nothing recorded).
    PairEnded(PairEnd),
    /// Nothing more comes on the channel but `Closed`: why (a window
    /// closed: one pairing done, its time up, three attempts failed).
    PairClosed { why: String },
    /// A window's other news, which ends no attempt it shows: one turned
    /// away (another in progress, too soon from its address), or one that
    /// ended before its code was shown.
    PairNotice { why: String },

    // Channel 0.
    /// The answer to `Nearby`.
    Nearby { id: u64, machines: Vec<NearbyMachine> },
    // Channel 0.
    /// The answer to `Invites`: the live invites, never their key codes.
    Invites { id: u64, invites: Vec<InviteInfo> },
    // An invite's channel.
    /// The answer to `Invite` (with its key code, the only time it is
    /// sent) and `InviteWait` (without): the first message on the invite's
    /// channel, which then carries each join with it.
    Inviting { id: u64, invite: InviteInfo, code: Option<String> },
    /// Someone wants to join with the invite: their name (as they offer
    /// it) and the fingerprint of the key they proved, and the six digits
    /// their screen shows too, if no machine is in the middle. Answer with
    /// `ConfirmJoin`; nobody is let in unasked.
    ///
    /// `key` is the joiner's whole device key, so the inviter's client adds
    /// exactly that key to the session's chat once they are let in.
    JoinAsked { join: u64, name: String, fingerprint: Fingerprint, code: String, key: Option<[u8; 32]> },
    /// How join `join` ended.
    JoinEnded { join: u64, outcome: JoinOutcome },
    /// The invite lets nobody in any more (used, expired, taken away,
    /// revoked after failed joins, or its session ended), and why. The
    /// channel then waits to be closed.
    InviteEnded { why: String },

    // Channel 0.
    /// The answer to `HandoverInPlace` from a daemon its service manager
    /// started: it has saved every screen and let go of its holders, and
    /// once this connection closes it replaces itself with the successor
    /// in the same process. This many terminals are handed over. The
    /// successor answers on the same socket, with the same pid; if the
    /// exec fails, the daemon carries on as the build it was.
    HandingOverInPlace { id: u64, terminals: u32 },

    // A terminal's channel.
    /// A piece of the terminal's history, after `Attached` and before
    /// anything else, when `AttachWithHistory` asked for it: text with its
    /// colours (at most [`HISTORY_PIECE`](crate::HISTORY_PIECE) bytes), credited as output is.
    /// `last` ends it (its bytes may be empty: one comes even with no
    /// history). The client feeds the pieces, in order, to a screen made
    /// fresh at `Attached`'s size, pushes what they left on its visible
    /// screen into its scrollback (`yori_vt::Screen::end_history`), and
    /// only then applies `Attached`'s redraw.
    History { bytes: Bytes, last: bool },

    // Channel 0.
    /// The answer to `LastUpdate`: `None` if this machine was never updated
    /// so (or its record can't be read). Version 17.
    LastUpdate { id: u64, update: Option<UpdateReport> },

    // A terminal's channel.
    /// This connection's ask to drive ended, or moved to a new driver, and
    /// how. Sent to the asker only. Version 18.
    AskEnded { outcome: AskOutcome },
    /// Member `by`'s ask of this connection, the driver, ended, and how:
    /// its card goes (`outcome` lets the driver's pane
    /// say an ask ended unanswered). Sent to the
    /// driver only. Version 18.
    AskWithdrawn { by: u64, outcome: AskOutcome },

    // A terminal's channel.
    /// Control of this terminal moved, and how (D27): to
    /// every watcher, after the `Presence` that shows it. Version 20
    /// (`"control-news"`); never sent to an older client.
    ControlMoved(ControlMove),
    /// News about this connection on this terminal, as a value the client
    /// words: its keys go nowhere, its input refused or
    /// taken again. Version 20; an older client is sent the `Error`
    /// notice it always was.
    Notice(Notice),
    /// Request `id` was refused, as a value the client words, where the
    /// daemon has one: "Not now" still holds. Version 20;
    /// an older client is sent `Error` with the daemon's words.
    Refused { id: u64, refusal: Refusal },
    // An invite's channel.
    /// The invite lets nobody in any more, and how (`InviteEnded`'s
    /// sentence as a value). Version 20; an older client is sent
    /// `InviteEnded`.
    InviteOver { how: InviteEnd },
    // Channel 0.
    /// Who has access to this machine changed: its
    /// trust store (a device or member added, removed, renamed, a role
    /// changed) or its invites (made, taken away, used, expired). Nothing
    /// of them comes with it, and it is no event: it takes no `seq`, so a
    /// subscriber that isn't sent it sees no gap. A client that shows who
    /// has access asks `Trust` and `Invites` again, and does so on every
    /// `Snapshot` and `Resumed` too, since one may have been missed while
    /// it wasn't connected. Only to a subscription of an Owner of the
    /// machine that said hello in 20 or later.
    AccessChanged,

    // A terminal's channel.
    /// The status its program reports (`OSC 7501`, agents.md), as the
    /// daemon keeps it: with `live: false` once after `Attached` (and
    /// after a `Screen` that caught the channel up) when it has one, then
    /// with `live: true` each time it changes. Version 21
    /// (`"agent-status"`); never sent to an older client.
    AgentStatus(AgentStatus),

    // Channel 0.
    /// The answer to `SessionHistory`: its entries, oldest first, and
    /// whether older ones are kept (`more`: ask again with `before` the
    /// first's number). Version 22 (`"session-history"`).
    SessionHistory { id: u64, entries: Vec<HistoryEntry>, more: bool },
    /// The answer to `SessionsEnded`: the sessions removed whose history is
    /// kept, the one that ended last first. Version 22.
    SessionsEnded { id: u64, sessions: Vec<EndedSession> },
    /// Session `session`'s history has a new entry, as it was recorded: only to
    /// a subscription of an Owner of the machine (of every session, or of that
    /// one), so an open history is kept current without asking again. No
    /// event: it takes no `seq`, so a member, never sent it, sees no gap, and
    /// it isn't kept for resuming: a client reads what it shows again on
    /// every `Snapshot` and `Resumed`. It comes for a session removed too
    /// (its last entries). Version 22 (`"session-history"`).
    HistoryAdded { session: u64, entry: HistoryEntry },
    // Channel 0. Version 25 ([`ORCHESTRATE_SINCE`]); only
    // ever answers to its requests, so never sent to an older client.
    /// The answer to `Run`: the helper started, and its parent.
    Ran { id: u64, helper: Placed, parent: Placed },
    /// The answer to `Read`.
    Text { id: u64, text: ScreenText },
    /// The answer to `Caller`: the terminal this connection was made from,
    /// `None` when it was made outside every terminal of this machine.
    Caller { id: u64, caller: Option<Placed> },
    // Version 27 ([`PRIVATE_MOVE_SINCE`]), never sent to an older client.
    /// The answer to `MovePrivate`: the new session's id, and the
    /// terminal's address there (`api-2/3`, or `api-2` once it is the only
    /// one). The listing says the rest, as for any session.
    MovedPrivate { id: u64, session: u64, terminal: String },
    /// On a terminal's channel: `by`, an Owner of its session, took it
    /// into a private session of their own. It was this
    /// connection's last message on the channel but `Closed`. **No longer
    /// sent** (the others are told
    /// nothing, their channel only closes); kept in the format, read from
    /// a daemon built before that.
    TakenPrivate { by: Person },
    // Version 30 ([`NEARBY_PUSHED_SINCE`]), never sent to an older client.
    /// The answer to `WatchNearby`, the first message on the watch's
    /// channel: the daemon looks for machines nearby from now until the
    /// channel closes. None is known to this watch yet: each one the
    /// daemon knows of already follows at once as `NearbyFound`.
    WatchingNearby { id: u64 },
    /// On a watch's channel: a machine announcing on the LAN was found, or
    /// what one found earlier announces changed (its name, where to dial
    /// it, its key code's tag): it replaces the one with its fingerprint.
    NearbyFound(NearbyMachine),
    /// On a watch's channel: the machine found earlier with this
    /// fingerprint announces no longer (it stopped listening, or went).
    NearbyGone { fingerprint: Fingerprint },
    /// On a watch's channel, its last message but `Closed`: the daemon's
    /// looking ended by itself, and why in its words (what looks on the
    /// network for it stopped). None of the machines it told is known any
    /// more. The client closes the channel, and may watch again: the
    /// daemon then looks afresh.
    NearbyEnded { why: String },
    // Version 33 ([`RELEASE_SINCE`]), never sent to an older client.
    /// On channel 0, to every connection of an Owner of the machine, right
    /// after its `Welcome` and again whenever it changes: the newest
    /// signed release this daemon knows of, as its version (`0.4.18`), or
    /// `None` until a check has succeeded (and for good where the daemon
    /// doesn't check: `check_for_updates = false`). Only a version whose
    /// checksum list the release key signed is ever told. It may be older
    /// than, or the same as, what the machine runs: a client compares.
    /// Nobody who isn't an owner is told (only an owner can update).
    Release { latest: Option<String> },
    // Version 34 ([`WORKTREES_SINCE`]), never sent to an older client.
    /// The answer to `Worktrees`: only what can be cleaned up, each
    /// repository the daemon's last search of its home found that has a
    /// linked worktree, with its linked worktrees as git lists them now
    /// and their sizes on disk, never a main checkout; and when any
    /// [`Worktree::size`](crate::Worktree::size) in it is `None`, the same
    /// list once more under the same `id`, once, when each of those is
    /// measured or can't be (it is then still `None`), with nothing asked
    /// again. `searched_at`: when that search ended, in
    /// milliseconds since 1970. `cut`: the search stopped at one of its
    /// bounds, so there may be repositories it never reached. `now`: the
    /// daemon's clock as it answered, in milliseconds since 1970: every
    /// age is worked out against it, never against a client's own clock.
    /// `generation`: taken before anything was read; a list was read after a
    /// removal exactly when its generation is greater than the removal's
    /// (protocol.md, "A machine's worktrees").
    WorktreeList { id: u64, searched_at: u64, cut: bool, now: u64, generation: u64, repositories: Vec<Repository> },
    /// The answer to `RemoveWorktree`: the worktree is removed, and what
    /// became of its branch. `generation`: taken once it was removed, to
    /// compare with a list's.
    WorktreeRemoved { id: u64, branch: BranchOutcome, generation: u64 },
    /// On channel 0, to every connection of an Owner of the machine, from
    /// another machine or on its own socket, right after its `Welcome`
    /// (and its `Release`): this machine's home relay
    /// ([`relay::HomeRelay`]), or why it has none ([`relay::NoRelay`]).
    /// Version 38 ([`RELAY_SINCE`](crate::RELAY_SINCE)), never to an older client.
    HomeRelay { relay: Result<relay::HomeRelay, relay::NoRelay> },
    // Version 39 ([`CHAT_SINCE`]), never sent to an older client.
    /// The answer to `ChatWatch`, on the watch's own channel: the
    /// session's chat as its chat relay knows it now, for this device, and
    /// the session's id, however the request named it: what a client keeps
    /// the chat by. `held`: the order of the newest item the chat relay
    /// holds for this device that it hasn't taken (0 for none), so a
    /// client knows once it has taken everything that waited for it.
    ChatWatching { id: u64, status: ChatStatus, session: u64, held: u64 },
    /// On a chat's watch: something the chat relay holds for this device,
    /// in the order it took them. One not said taken (`ChatTaken`) comes
    /// again on the device's next watch.
    ChatItem(ChatItem),
    /// On a chat's watch: the chat's status changed (a chat was opened,
    /// a commit was ordered, a device waits or waits no longer, where this
    /// device stands).
    ChatNews(ChatStatus),
    /// On a chat's watch, its last message: why it ended. The client
    /// closes the channel.
    ChatEnded(ChatEnd),
    /// The answer to `ChatPost`: it is held for every device it is for,
    /// as the item with this `order`, taken at `at` (milliseconds since
    /// 1970 by this machine's clock).
    ChatPosted { id: u64, order: u64, at: u64 },
    /// The answer to `ChatKeyPackage`: one key package of that device,
    /// given to nobody else.
    ChatKeyPackage { id: u64, package: Bytes },
    /// A chat request refused, saying why as a value: nothing changed.
    ChatRefused { id: u64, refusal: ChatRefusal },
    /// Final channel 0 message when the connection loses access. Sent on
    /// the stream so a lost close packet cannot hide why. The client stops
    /// dialing at once (#231). Before version 39, sent as `Error` without id.
    LetInNoMore { why: String },
    /// A chat watch can retry refused requests at its usual pace.
    /// Never sent to a peer before chat.
    ChatAgain(Again),
    /// Local machine Owners get `Net.direct_paths` on channel 0 after
    /// `Welcome` and on changes since version 39 ([`CHAT_SINCE`](crate::CHAT_SINCE)).
    DirectPaths { direct_paths: DirectPaths },
    /// Files the daemon didn't read (`FilesNotRead`). Major 1 only.
    #[serde(skip_serializing)]
    FilesNotRead(FilesNotRead),
    /// Forwards news (`forwards::ForwardTold`). Major 1 only.
    #[serde(skip_serializing)]
    Forwarding(forwards::ForwardTold),
    /// Answer to `Ports` (at most `MAX_PORTS`). Major 1 only.
    #[serde(skip_serializing)]
    PortList { id: u64, ports: Vec<Port> },
    /// Terminal PTY input mode (`InputMode`). Major 1 only.
    #[serde(skip_serializing)]
    InputMode(InputMode),
    /// Answer to `UsageId`: no ID if this machine can't keep one. Major 1 only.
    #[serde(skip_serializing)]
    UsageId {
        id: u64,
        usage_id: Option<crate::UsageId>,
        #[serde(skip)]
        system: Option<crate::System>,
    },
    /// Checked private agent handover outcome, available only in major one.
    #[serde(skip)]
    AgentHandover { id: u64, reply: crate::agent_handover::Reply },
    #[serde(skip)]
    ForkCreated { id: u64, session: u64, terminal: u64 },
    #[serde(skip)]
    ForkUncertain { id: u64 },
    /// Number of listening connections that accepted the request.
    #[serde(skip)]
    OpenedInApp { id: u64, delivered_to: u32 },
    /// How setting up this machine stands (`setup`, major 1 only): told with
    /// id 0 at each change.
    #[serde(skip)]
    Setup { id: u64, reply: crate::setup::Reply },
    /// Live only, without a request id.
    #[serde(skip)]
    OpenAsked(crate::agent_tools::OpenAsked),
    /// Browser agent control (major 1 only).
    #[serde(skip)]
    Browser(crate::browser::BrowserServerMsg),
    /// Daemon authorized microphone pass-through on this channel. Major 1 only.
    #[serde(skip)]
    MicStarted { id: u64, started: crate::mic::MicStarted },
    /// Daemon stopped an active microphone stream on this channel. Major 1 only.
    #[serde(skip)]
    MicStopped { reason: crate::mic::MicStopReason },
    /// Daemon reports whether a program in this terminal has an uncorked capture stream.
    #[serde(skip)]
    MicRecording { recording: bool },
    /// The answer to a request that changes files (`file-ops`). Major 1 only.
    #[serde(skip)]
    FileOp(crate::file_ops::FileOpTold),
}
