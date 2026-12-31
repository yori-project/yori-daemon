//! Client messages, kept in legacy variant order for wire compatibility.

mod request;

use crate::{
    Arrange, BuildInfo, CannotFollow, ChatDevice, ChatPost, Conversation, Fingerprint, Gives, KeyPress, PersonId,
    PinEdit, ReachKind, Replace, Resume, Role, SshAddress, Stamp, Successor, forwards, relay,
};
use bytes::Bytes;
use serde::{Deserialize, Serialize};

/// Requests go on channel 0 after greeting; other messages use a terminal's channel.
/// Each `id` gets one reply (`Done` if no specific reply) or `Error` on its request
/// channel, except successful `Attach`, answered by `Attached` on the new channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientMsg {
    // Channel 0.
    /// Be told about the sessions this connection may see (only `session`,
    /// if given: a name or `#<id>`): their members and terminals. Answered
    /// by a `Snapshot` and the `seq` it reflects, then an `Event` for every
    /// change after it, in order. With `after` (the epoch and seq a client
    /// got before, on an earlier connection): `Resumed`, then the events
    /// after that seq, if the daemon still keeps them; otherwise `Missed`
    /// and a fresh `Snapshot`. A second `Subscribe` on a connection replaces
    /// the first.
    Subscribe {
        id: u64,
        session: Option<String>,
        after: Option<Resume>,
    },
    /// Machine Owner only. Start and join a session named after `cwd`'s repository or folder
    /// (`api`, then `api-2`). Its terminal runs `command` or the user's shell and has a number
    /// and optional unique, nonnumeric `name`. A kept terminal whose program disappears returns
    /// as a fresh login shell on daemon startup. `keep` defaults to the daemon's `keep_by_default`.
    /// A `conversation` must have its id as a whole argument of `command` and cannot already
    /// be running on this machine. Reply `Created`.
    Create {
        id: u64,
        name: Option<String>,
        command: Option<Vec<String>>,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        keep: Option<bool>,
        /// The agent's conversation its program runs, if it was started with one.
        conversation: Option<Conversation>,
    },
    /// Owners and Editors may start another terminal in `session` on the same terms as `Create`. Reply `Created`.
    Start {
        id: u64,
        session: String,
        name: Option<String>,
        command: Option<Vec<String>>,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        keep: Option<bool>,
        /// As `Create`'s.
        conversation: Option<Conversation>,
    },
    /// Become a member of `session`, with the role this connection's grant
    /// gives there. Reply `Joined`. Without a grant for it, refused just as
    /// a session that doesn't exist is.
    Join {
        id: u64,
        session: String,
    },
    /// Leave `session`: every channel this connection has open on one of
    /// its terminals is closed (each answered `Closed`, its last message),
    /// so it stops watching and driving them, and it is no longer one of
    /// the session's members. Reply `Done`, also when it wasn't a member.
    /// Hanging up leaves every session the same way.
    Leave {
        id: u64,
        session: String,
    },
    /// Watch a terminal (`session/terminal`, a session with one terminal, or
    /// an id), joining its session: opens a channel for it, whose first
    /// message is `Attached` (the reply, with this id). Refused on channel 0.
    Attach {
        id: u64,
        terminal: String,
        cols: u16,
        rows: u16,
    },
    /// End a terminal's program: Owners any, Editors the ones they started.
    /// A session with several terminals is refused (`KillAll` ends them),
    /// and so is a terminal that has already ended (`Remove` removes it).
    /// Reply `Done` once it is asked to end; its watchers are sent `Exited`
    /// once it has, and it stays listed, exited, until it is removed.
    Kill {
        id: u64,
        terminal: String,
    },
    /// End every running terminal in `session`: an Owner, or an Editor who
    /// started every one of them. All or none; those that already ended are
    /// left as they are. Reply `Done`.
    KillAll {
        id: u64,
        session: String,
    },
    /// Owner of the machine only. The daemon's build, its holders, its
    /// terminals and the limits they run under. Reply `Status`.
    Status {
        id: u64,
    },
    /// Legacy's `Handover`, with legacy's build info: said only to a
    /// daemon of 0.1.1, and refused by every daemon of the versioning
    /// flow, `force` or not, since 0.1.1 can't read its files.
    LegacyHandover {
        id: u64,
        successor: BuildInfo,
        force: bool,
        check: bool,
    },

    // A terminal's channel.
    /// Keystrokes. No id and no answer: delivered if this connection's
    /// person drives the terminal (it leads from then on: D26), or if
    /// nobody drives it and this connection may drive (it takes it, and
    /// the keys are sent); dropped silently otherwise.
    Input(Bytes),
    /// This client's window size. The terminal follows its lead's size
    /// (D26): the driving person's connection that last typed, or resized
    /// while it looks at the terminal.
    Resize {
        id: u64,
        cols: u16,
        rows: u16,
    },
    /// Drive the terminal: granted at once if nobody drives (or for an
    /// owner), otherwise the driver is asked (an ask).
    TakeControl {
        id: u64,
    },
    ReleaseControl {
        id: u64,
    },
    /// The driver (or an owner) hands control to another member.
    GiveControl {
        id: u64,
        to: u64,
    },
    /// The client has fed this many more of the channel's bytes to its
    /// screen: that much credit back. No answer.
    Credit {
        bytes: u32,
    },
    /// Detach: the daemon answers `Closed`, the channel's last message,
    /// and the channel's number is free again. Also how a client lets go of
    /// a channel the daemon ended (after `Exited` or `Lost`). A channel that
    /// was never open is answered `Closed` too.
    Close,

    // Channel 0 again: after every other message, so
    // those keep their encoding.
    /// Remove an exited terminal from its session's list:
    /// an Owner any, an Editor one they started. A terminal still running
    /// is refused (`Kill` ends it first). Its session goes with its last
    /// terminal. Reply `Done`; subscribers get `TerminalRemoved`.
    Remove {
        id: u64,
        terminal: String,
    },
    /// Mark a running terminal kept, or not (`keep: false`), as `Create`'s
    /// `keep`: an Owner any, an Editor one they started. A terminal that
    /// has ended is refused (it never comes back). Reply `Done`;
    /// subscribers get the terminal's new listing.
    Keep {
        id: u64,
        terminal: String,
        keep: bool,
    },

    // Channel 0: exec, files and put. `Exec`,
    // `ReadFile`, `WriteFile` and `Put` each open a channel of their own,
    // as `Attach` does (a refused one is answered on channel 0, with
    // nothing opened): its first message answers the request, its bytes
    // flow on it under its credit, and it ends with one last message, then
    // waits for `Close`. Closing it before then cancels it.
    /// Owner of the machine only. Run `argv` without a terminal, through
    /// the user's login shell (`$SHELL -l -c 'exec "$@"'`), in `cwd`
    /// (absolute, or relative to home; home if not given), with `env` added
    /// to its environment and `stdin` as its input (none: empty), ended
    /// after `timeout` seconds ([`EXEC_TIMEOUT`](crate::EXEC_TIMEOUT) if not given, at most
    /// [`MAX_EXEC_TIMEOUT`](crate::MAX_EXEC_TIMEOUT)). Answered `ExecStarted` on its channel, then
    /// `ExecOutput` as it writes, then `ExecEnded`.
    Exec {
        id: u64,
        argv: Vec<String>,
        cwd: Option<String>,
        env: Vec<(String, String)>,
        stdin: Option<Bytes>,
        timeout: Option<u32>,
    },
    /// Owner of the machine only. Read the file at `path` (absolute, or
    /// relative to home; symlinks followed): `Reading` on its channel, then
    /// its bytes as `Data` (at most [`MAX_READ`](crate::MAX_READ)), then `ReadEnded`.
    ReadFile {
        id: u64,
        path: String,
    },
    /// Owner of the machine only. Replace the file at `path` (or make it)
    /// with `size` bytes (at most [`MAX_WRITE`](crate::MAX_WRITE) unless the client lists
    /// `file-ops`), atomically, keeping an existing file's mode; with `unchanged`,
    /// only if the file is still as that stamp says. Answered `Ready` on its channel:
    /// send the bytes as `Data`, within the channel's credit; then `Written`.
    WriteFile {
        id: u64,
        path: String,
        size: u64,
        unchanged: Option<Stamp>,
    },
    /// Owner of the machine only. Make every replacement in `edits` in the
    /// file at `path`, in order, each one's `old` text occurring exactly
    /// once in the file as the edits before it left it: all of them, or
    /// none. Atomic, as `WriteFile` is. Reply `Edited`, on channel 0.
    EditFile {
        id: u64,
        path: String,
        edits: Vec<Replace>,
        unchanged: Option<Stamp>,
    },
    /// Owner of the machine only. List the folder at `path`: every entry,
    /// hidden ones too, at most [`MAX_LISTED`](crate::MAX_LISTED). Reply `Listing`.
    ListFolder {
        id: u64,
        path: String,
    },
    /// An Owner, or the terminal's driver. Send a file of `size` bytes (at
    /// most [`MAX_PUT`](crate::MAX_PUT)) called `name` to a private folder for the terminal
    /// at `terminal`, removed with it. Answered `Ready` on its channel:
    /// send the bytes as `Data`; then `Written`, with the file's path.
    Put {
        id: u64,
        terminal: String,
        name: String,
        size: u64,
    },

    // Channel 0: this machine's key and who may connect.
    /// This machine's name, fingerprint and key: reply `Key`. With `new`
    /// (Owner of the machine only), a new key replaces it first, in
    /// `device.key`: every machine that trusted the old one must pair again.
    /// Refused, with nothing changed, if the key can't be read (without `new`)
    /// or written.
    Key {
        id: u64,
        new: bool,
    },
    /// Owner of the machine only. Whether the daemon listens on the network
    /// and where, why not if it doesn't, what it couldn't use of its
    /// settings, key or trust store, and each network connection. Reply
    /// `Net`.
    Net {
        id: u64,
    },
    /// Owner of the machine only. Who may connect here: the devices that
    /// are Owners of this machine and the members with roles in sessions.
    /// Reply `Trust`.
    Trust {
        id: u64,
    },
    /// Owner of the machine only. Stop trusting `who` (a name, or a unique
    /// prefix of at least 8 hex digits of a fingerprint): entirely, or only
    /// in `session`. Every connection with that key loses at once what it
    /// no longer has: its channels in a session taken away are closed, and
    /// a connection left with nothing is closed with the reason. With `check`,
    /// nothing changes: it only says what would end. Reply `Untrusted`, only
    /// once all of that is done.
    Untrust {
        id: u64,
        who: String,
        session: Option<String>,
        check: bool,
    },
    /// Owner of the machine only. Call `who` (a device or a member) `name`
    /// here: a label only, since everything is decided by key. A name another
    /// one has is refused. Reply `Done`.
    TrustName {
        id: u64,
        who: String,
        name: String,
    },
    /// On this machine's own socket only, never from a network connection:
    /// trust `key` as a device, an Owner of this machine, called `name` (made
    /// unique here: `studio-2`). Trusting a device again changes nothing. Reply
    /// `Trusted`.
    TrustAdd {
        id: u64,
        key: [u8; 32],
        name: String,
    },

    // Channel 0: the machines this home dials.
    /// Owner of the machine only. The machines this home dials, each with
    /// its addresses and what it gives this home there. Reply `Machines`.
    Machines {
        id: u64,
    },
    /// On this machine's own socket only, never from a network connection,
    /// as `TrustAdd`: dial `key` as a machine called (about) `name` (made
    /// unique among the machines: `studio-2`), at `addresses`, giving this
    /// home `gives` there: Owner of that machine (it trusts this home's key
    /// as a device: `yori machines add`), or a role in sessions (it let this
    /// home in with a key code: `yori join`). What it gives is
    /// a label only: that machine decides. A machine known already keeps
    /// its name, gets these addresses first, and gives what it gave and
    /// this (an Owner's stays one). Reply `MachineAdded`.
    MachineAdd {
        id: u64,
        key: [u8; 32],
        name: String,
        addresses: Vec<String>,
        gives: Gives,
        /// The device that let this home in there, as a join's answer named
        /// it ([`letter`](crate::letter)): kept by the daemon with the machine's record, for
        /// the sessions `gives` names (every one, for an Owner). None erases
        /// no letter kept.
        let_in_by: Option<[u8; 32]>,
    },
    /// Owner of the machine only. Dial `who` (a machine's name, key, or a
    /// unique prefix of at least 8 hex digits of its fingerprint) no more.
    /// Reply `Done`.
    MachineRemove {
        id: u64,
        who: String,
    },
    /// Owner of the machine only. Call machine `who` `name` here (a label:
    /// it is dialed by key). Reply `Done`.
    MachineName {
        id: u64,
        who: String,
        name: String,
    },

    // A transfer's channel.
    /// Bytes for a `WriteFile` or `Put`, within the channel's credit (each
    /// costs its length and [`MESSAGE_CREDIT`](crate::MESSAGE_CREDIT), granted back by
    /// [`ServerMsg::Credit`](crate::ServerMsg::Credit) as the daemon writes them). No id, no answer.
    Data(Bytes),

    // Channel 0: pairing.
    /// Owner of the machine only. Open a pairing window here: for 5
    /// minutes or one pairing, whichever ends first, on a channel of its
    /// own (`Pairing` first). Each machine that dials in meanwhile is shown
    /// with its code (`PairCode`), to answer with `PairConfirm`; three
    /// attempts refused or failed close it. Closing the channel closes the
    /// window. One window at a time per machine.
    PairOpen {
        id: u64,
    },
    /// Owner of the machine only. Pair with the machine at `address` (a
    /// host name or an IP address, with a port if it isn't 4710), which
    /// must have a window open, on a channel of its own (`Pairing` first):
    /// this daemon dials it with this machine's key, expecting `key` if
    /// given, or a key with `fingerprint` (as it announced itself nearby),
    /// any other refused in the TLS handshake; shows the code (`PairCode`)
    /// and takes `PairConfirm`. On success it dials that machine from now
    /// on as one of its owners, called `name` (else what it calls itself);
    /// with `both`, it lets that machine in as an owner of this one too.
    PairDial {
        id: u64,
        address: String,
        key: Option<[u8; 32]>,
        fingerprint: Option<Fingerprint>,
        both: bool,
        name: Option<String>,
    },
    /// Owner of the machine only. The machines announcing on the LAN, found
    /// within a few seconds. Reply `Nearby`. A client that shows them as they
    /// come and go asks a daemon that says `"nearby-pushed"` to tell them
    /// instead (`WatchNearby`).
    Nearby {
        id: u64,
    },
    // A pairing's channel.
    /// The person's answer to "does the other screen show the same code?"
    /// for the attempt `attempt` (its `PairCode`'s): only `yes: true` is a
    /// yes, and an answer for another attempt (typed before its code was
    /// shown) is passed over. No id, no answer.
    PairConfirm {
        attempt: u64,
        yes: bool,
    },

    // Channel 0: invites.
    /// Owner of the machine only. Invite someone to `session` (a name or
    /// `#id`) as a Viewer or an Editor, for `expires` seconds (1 to
    /// [`MAX_INVITE_SECONDS`](crate::MAX_INVITE_SECONDS)) and one join.
    /// Answered `Inviting` on a channel of its own, with the key code (shown
    /// once: the daemon keeps only its hash); this connection is then the one
    /// that confirms who joins with it, by `JoinAsked` and `ConfirmJoin`
    /// on that channel, until it closes the channel.
    Invite {
        id: u64,
        session: String,
        role: Role,
        expires: u32,
    },
    /// Owner of the machine only. Confirm joins with live invite `invite`
    /// from this connection (the one that invited went away: a daemon
    /// restart): answered `Inviting` on a channel of its own, without the
    /// code, as `Invite`'s.
    InviteWait {
        id: u64,
        invite: u64,
    },
    /// Owner of the machine only. The live invites: reply `Invites`.
    Invites {
        id: u64,
    },
    /// Owner of the machine only. Take a live invite away: its key code
    /// lets nobody in from now on, and a join with it in progress is
    /// refused. Reply `Done`.
    InviteRemove {
        id: u64,
        invite: u64,
    },
    // An invite's channel.
    /// Let the joiner of `JoinAsked` `join` in (`yes`: their screen shows
    /// the same code), or not. Reply `Done`; how the join ended comes as
    /// `JoinEnded`.
    ConfirmJoin {
        id: u64,
        join: u64,
        yes: bool,
    },

    // Channel 0: restarting in place.
    /// Legacy's `HandoverInPlace`: refused as [`ClientMsg::LegacyHandover`]
    /// is.
    LegacyHandoverInPlace {
        id: u64,
        successor: BuildInfo,
        force: bool,
    },

    // Channel 0: the structure documents.
    /// Owners and Editors of `session` (a name or `#id`): one edit to its
    /// structure, applied by the daemon in the order edits come, or
    /// refused saying why (a pane someone has just closed). Reply `Done`;
    /// the change comes as an event (`Change::Structure`).
    Arrange {
        id: u64,
        session: String,
        edit: Arrange,
    },
    /// Owner of the machine only: one edit to its pins and groups. Reply
    /// `Done`; the change comes as an event (`Change::Pins`).
    EditPins {
        id: u64,
        edit: PinEdit,
    },
    /// A member only (a key with roles in sessions, never an Owner of the
    /// machine): leave `session` for good, giving up the role this
    /// connection's key has there. The
    /// key's other connections are detached from it, as when an Owner
    /// takes the role away; this connection leaves it and stays open.
    /// Joining again needs a new invite. Reply `Done`.
    LeaveForGood {
        id: u64,
        session: String,
    },
    /// `Attach`, with the terminal's history from before:
    /// the newest `lines` of its scrollback, rounded up to 100, 1,000 or
    /// 10,000 (at most [`MAX_HISTORY_LINES`](crate::MAX_HISTORY_LINES), and
    /// [`MAX_HISTORY_BYTES`](crate::MAX_HISTORY_BYTES) of
    /// them), sent as `History` right after
    /// `Attached`, before anything else on the channel. The client applies
    /// it before `Attached`'s redraw. Only to a daemon that lists
    /// `"history"`. At the protocol's reset this becomes a field of
    /// `Attach`.
    AttachWithHistory {
        id: u64,
        terminal: String,
        cols: u16,
        rows: u16,
        lines: u32,
    },

    // Channel 0.
    /// The client this connection is: a random number the client made
    /// once, when it started ([`new_instance`](crate::new_instance)), and sends on every
    /// connection it makes, right after the greeting and before any
    /// `Attach`. Not a request (`id` names the client, not a request): no
    /// answer. Versions 13 to 17 told a key's clients apart by it, so
    /// that driving came back to the client that drove; since version 18
    /// (D26: driving is between people, not windows) a daemon takes it and
    /// passes over it, and this build's clients don't send it. It stays
    /// here so no later message's number moves, until the reset to 1.
    Instance {
        id: u128,
    },
    /// What a client of this home was told when it dialed the machine whose
    /// key is `key`: `refused: Some(why)`,
    /// it refused this home's key saying `why`; `None`, it let this home
    /// in. Kept in that machine's entry ([`MachineInfo::refused`](crate::MachineInfo::refused)), so
    /// every client of this home says it no longer trusts this one, and
    /// none dials it again, until something changes. Owner of the machine,
    /// on this machine only. Reply `Done`. Version 13. From
    /// [`MACHINE_SEEN_SINCE`](crate::MACHINE_SEEN_SINCE) a daemon also keeps, for `None`, when it was
    /// told so ([`MachineInfo::seen_ago`](crate::MachineInfo::seen_ago)): a client says it as it reaches
    /// the machine (said hello there), about once a minute while it
    /// answers, and as a connection that answered to its end ends. Its
    /// meaning is unchanged, so one is sent to a daemon of any version.
    /// From [`REACH_KIND_SINCE`](crate::REACH_KIND_SINCE) a client tells a daemon that says
    /// `"reach-kind"` each reach by its kind instead (`ReachedMachine`),
    /// and only a refusal by this; `None` from an older client still
    /// forgets a refusal.
    MachineReached {
        id: u64,
        key: [u8; 32],
        refused: Option<String>,
    },
    /// Give machine `who` (a machine's name, key, or a unique prefix of at
    /// least 8 hex digits of its fingerprint) the SSH address this home
    /// opens its folders in an editor over, or with `None`
    /// take it away. An address is checked as [`ssh_address_problem`](crate::ssh_address_problem)
    /// says, a port is 1 to 65535; one refused changes nothing. Owner of
    /// the machine, on this machine only, as `MachineAdd`: never from a
    /// network connection. Reply `Done`. Version 15.
    MachineSsh {
        id: u64,
        who: String,
        ssh: Option<SshAddress>,
    },

    // A terminal's channel again: after every other
    // message, so those keep their encoding.
    /// Whether this connection looks at the terminal now: its focused pane in a
    /// window that isn't minimised, or a `yori attach` window while attached.
    /// No id and no answer, as `Input`. A report that decides nothing: the
    /// daemon takes it only while this connection watches the terminal, forgets
    /// it when the channel closes, takes at most
    /// [`LOOKING_PER_SECOND`](crate::LOOKING_PER_SECOND) a second from one
    /// connection (the latest winning), and tells it only to the terminal's
    /// watchers, in `Presence` (`Present::looking`), never as an event. Version
    /// 16.
    Looking {
        looking: bool,
    },

    // Channel 0 again: after every other
    // message, so those keep their encoding.
    /// Owner of the machine only, over the network too. Update this
    /// machine to a release (`version`: `0.2.0`; `None`, the latest): the
    /// daemon starts its own `yori update [<version>]`, detached (its own
    /// session, outside every terminal, logging to `update.log` beside its
    /// home), which fetches and checks the release and restarts the daemon
    /// onto it in place, every terminal kept. Answered `Done` once it has
    /// started; refused while one runs, or for a version that isn't
    /// `major.minor.patch`. How it went: `LastUpdate`. Version 17.
    Update {
        id: u64,
        version: Option<String>,
    },
    /// Owner of the machine only. How this machine's last `Update` went,
    /// as the daemon running now read it (`update.json`, which `yori
    /// update` writes): reply `LastUpdate`. Version 17.
    LastUpdate {
        id: u64,
    },

    // A terminal's channel again: after every other
    // message, so those keep their encoding.
    /// The driver turns member `by`'s ask down: "Not now".
    /// The ask ends (`AskEnded { TurnedDown }` to them), and their next
    /// ask of this terminal is refused for `not_now_wait` ([`timers`](crate::timers), 10 s). Only from the
    /// driver; refused for anyone not asking. Reply `Done`. Version 18.
    TurnDown {
        id: u64,
        by: u64,
    },
    /// This member takes back their own ask: it ends
    /// (`AskEnded { Cancelled }`), and the driver's card goes
    /// (`AskWithdrawn`). Refused when they aren't asking. Reply `Done`.
    /// Version 18.
    CancelAsk {
        id: u64,
    },
    /// Ask the driver for control, never taking it from them (the
    /// `drive.ask` action): `TakeControl` as an Editor sends it, for an Owner who
    /// would rather ask. Nobody driving, it drives at once, as `TakeControl`;
    /// its own person driving, it changes nothing. A Viewer is refused. Reply
    /// `Done`. Version 18.
    AskControl {
        id: u64,
    },

    // Channel 0 again: after every other message, so
    // those keep their encoding.
    /// Owner of the machine only, over the network too, as `Untrust`: give
    /// `who` (a member, by name or a unique prefix of at least 8 hex digits of
    /// their fingerprint) `role` in `session` (a name or `#id`), where they
    /// have a role already: a Viewer or an Editor, never an Owner. Written to
    /// the trust store first, then taken at once by every connection of that
    /// key, as a grant changes: a driver lowered to Viewer stops driving there
    /// and then, its terminals' watchers told as every change of control is.
    /// Reply `Done`, only once all of that is done. Version 19 (`"roles"`): a
    /// daemon of an older version can't read it, and refuses only this request.
    MemberRole {
        id: u64,
        who: String,
        session: String,
        role: Role,
    },

    // A terminal's channel again: after every other
    // message, so those keep their encoding.
    /// Hand control back: the daemon gives it
    /// to the person who drove before this connection's person did, if
    /// one of their connections watches it and may start driving now,
    /// else nobody drives (every ask ends). It keeps who that is, one
    /// person per terminal. `ControlMoved { how: HandedBack }` tells every
    /// watcher which. Nothing changes unless this connection's person
    /// drives. Reply `Done`. Version 20 (`"control-news"`).
    HandBack {
        id: u64,
    },

    // Channel 0 again: after every other message, so those
    // keep their encoding.
    /// Owner of the machine only, over the network too: the history of
    /// `session` (a name or `#id`, or the `#id` of a session removed whose
    /// history is kept): the newest `limit` entries (at most
    /// [`MAX_HISTORY_PAGE`](crate::MAX_HISTORY_PAGE)) before entry number
    /// `before`, or the newest of all. Reply `SessionHistory`. Anyone else is
    /// refused as for a session they may not see. Version 22
    /// (`"session-history"`).
    SessionHistory {
        id: u64,
        session: String,
        before: Option<u64>,
        limit: u32,
    },
    /// Owner of the machine only: the sessions removed whose history is
    /// still kept. Reply `SessionsEnded`. Version 22.
    SessionsEnded {
        id: u64,
    },
    // A terminal's channel again: after every other
    // message, so those keep their encoding.
    /// This connection's person has **seen** the terminal's agent up to
    /// `turn`: one of their clients viewed its tab (selected,
    /// in a window that has the system's focus) once that many turns had
    /// ended. No id and no answer, as `Looking`. The daemon keeps the
    /// highest it is told per person (D26), never lowering it and never past
    /// the turns counted, and tells it only to that person's subscriptions
    /// ([`AgentInfo::seen`](crate::AgentInfo::seen)). A client that says it falsely misreports only
    /// its own person. Taken only while this connection watches the
    /// terminal.
    Seen {
        turn: u64,
    },

    // Channel 0 again: after every other message, so
    // those keep their encoding. Version 25 ([`ORCHESTRATE_SINCE`],
    // `"orchestrate"`); a daemon of an older version can't read them, and
    // refuses only the request. Each acts with the authority the daemon
    // gave the connection: from inside a terminal, that terminal's
    // starter's, found from the connecting process, never
    // from anything a message says. Refusals come as `Refused` with a
    // value ([`Refusal`]), or `Error` for a request it can't read.
    /// Start a **helper** of the terminal this connection was made from: a
    /// terminal in its session, started by its starter, whose **parent** it is,
    /// in no tab, running `command` (never empty) in `cwd` (absolute; the
    /// daemon's home if not given), named `name` (unique in the session, as
    /// `Start`'s) or only numbered, never kept. It ends with its parent's
    /// program unless `outlive`. Refused
    /// [`Refusal::NotInTerminal`](crate::Refusal::NotInTerminal) from a
    /// connection made outside every terminal;
    /// [`Refusal::NotAllowed`](crate::Refusal::NotAllowed) for a Viewer;
    /// [`Refusal::TooManyHelpers`](crate::Refusal::TooManyHelpers) past
    /// [`MAX_HELPERS`](crate::MAX_HELPERS) running helpers of the parent or
    /// [`MAX_SESSION_HELPERS`](crate::MAX_SESSION_HELPERS) in the session.
    /// Reply `Ran`.
    Run {
        id: u64,
        name: Option<String>,
        command: Vec<String>,
        cwd: Option<String>,
        outlive: bool,
    },
    /// Type `text` into `terminal` as this connection's person, then Enter
    /// unless `enter` is false: pasted as its program asked
    /// (bracketed while it has turned bracketed paste on), the Enter
    /// encoded in its keyboard modes, all of it at once. Never takes
    /// control: delivered only while this person drives it, or nobody does
    /// and they may drive; held until no person has typed into it for
    /// [`QUIET`](crate::QUIET), at most `quiet_most` ([`timers`](crate::timers), 30 s). At most
    /// [`MAX_SEND`](crate::MAX_SEND) bytes of
    /// text. Reply `Done` once delivered, or `Refused`: [`Refusal::NotFound`](crate::Refusal::NotFound),
    /// `NotAllowed` (a Viewer), `DrivenBy`, `Busy` (someone kept typing),
    /// `Ended` (exited, lost or unreachable, or the daemon is connecting to
    /// its holder again) or `InputStopped` (its input latch is closed);
    /// nothing is sent then.
    Send {
        id: u64,
        terminal: String,
        text: String,
        enter: bool,
    },
    /// Press `keys` in `terminal`, in order: each encoded by
    /// the daemon's screen in the terminal's keyboard modes now, all of
    /// them at once, as `Send` delivers (its rules, refusals and answer).
    /// At most [`MAX_KEYS`](crate::MAX_KEYS) keys.
    Keys {
        id: u64,
        terminal: String,
        keys: Vec<KeyPress>,
    },
    /// The text of `terminal`'s screen, and the newest `history` lines of
    /// its scrollback before it (at most [`MAX_HISTORY_LINES`](crate::MAX_HISTORY_LINES)), without
    /// attaching: nothing of presence changes. Anyone who
    /// may watch it may read it. Reply `Text`, or `Refused`
    /// ([`Refusal::NotFound`](crate::Refusal::NotFound)).
    Read {
        id: u64,
        terminal: String,
        history: u32,
    },
    /// Which terminal this connection was made from, as the daemon found
    /// it (what `yori wait --helpers` waits on). Reply
    /// `Caller`.
    Caller {
        id: u64,
    },

    // Channel 0 again: after every other message, so
    // those keep their encoding. Version 27 ([`PRIVATE_MOVE_SINCE`],
    // `"private-move"`); a daemon of an older version can't read it, and
    // refuses only this request.
    /// Take `terminal` (an address or `#id`) out of its **shared** session
    /// into a new session of this machine of its own: the
    /// **private move**. Only a session's Owner (by the role the grant
    /// gives there, never by anything a message says); refused for anyone
    /// else, and for a solo session, in the daemon's words. The new session
    /// is named after the old one with a number (`api-2`, the first free),
    /// and only the mover is a member; the terminal keeps its id, number,
    /// name, holder, screen and scrollback, and nothing of its program is
    /// touched. Its pane leaves the shared session's structure in the same
    /// step. Silently: every other member's
    /// channel on it is closed with nothing said, their subscriptions are
    /// told [`Change::TerminalRemoved`](crate::Change::TerminalRemoved), control of it ends (whoever
    /// drove), and no history records it. A terminal that is its tab's
    /// only pane is refused. An agent's helpers (and theirs) go
    /// with it, in the same step, each by the same rules; a helper on its
    /// own is refused (its parent decides). Reply [`ServerMsg::MovedPrivate`](crate::ServerMsg::MovedPrivate),
    /// naming the terminal asked for.
    MovePrivate {
        id: u64,
        terminal: String,
    },
    /// What kind of reach of the machine whose key is `key` a client of
    /// this home tells ([`ReachKind`]): it
    /// got in now, it still answers, or a connection that answered ended.
    /// Only [`ReachKind::GotIn`] forgets a refusal kept with the machine
    /// ([`MachineInfo::refused`](crate::MachineInfo::refused)); the other two are kept as when it was
    /// last reached ([`MachineInfo::seen_ago`](crate::MachineInfo::seen_ago)) only while no refusal is
    /// kept, so a connection that got in before a refusal and ends after
    /// it never undoes it. Sent only to a daemon that says
    /// `"reach-kind"` ([`REACH_KIND_SINCE`](crate::REACH_KIND_SINCE)); to an older one a client
    /// says `MachineReached` with no refusal, as before. A refusal is
    /// still told by `MachineReached`. Owner of the machine, on this
    /// machine only, as `MachineReached`. Reply `Done`.
    ReachedMachine {
        id: u64,
        key: [u8; 32],
        kind: ReachKind,
    },
    /// Owner of the machine only. Watch the machines announcing on the LAN: the
    /// daemon looks for as long as the watch lasts, and tells each machine as
    /// it finds it and as it goes, so a client never asks again to learn of
    /// one. Reply `WatchingNearby` on a channel of the watch's own, once it
    /// looks; `NearbyFound` and `NearbyGone` follow there. The watch lasts
    /// until its channel is closed (`Close`, answered `Closed`) or its
    /// connection ends, and the daemon looks no longer than some watch lasts.
    /// Refused as `Nearby` is (`lan = false`). Sent only to a daemon that says
    /// `"nearby-pushed"` ([`NEARBY_PUSHED_SINCE`](crate::NEARBY_PUSHED_SINCE)); to an older one a
    /// client asks `Nearby` each time it wants to know.
    WatchNearby {
        id: u64,
    },
    // Version 34 ([`WORKTREES_SINCE`]), sent only to a
    // daemon that says `"worktrees"`.
    /// Owner of the machine only. List the git worktrees on the machine: every
    /// repository the daemon found under its home, each worktree's facts read
    /// now. Reply `WorktreeList`, which says what a client of each version is
    /// listed, and when twice. The daemon answers from the repositories its
    /// last search found, and searches again in the background when that search
    /// is over five minutes old: what it finds shows in the next answer.
    Worktrees {
        id: u64,
    },
    /// Owner of the machine only. Remove the linked worktree at `path`: one the
    /// daemon lists, never a main checkout. `force` is git's `--force`, once:
    /// uncommitted changes and submodules go, a locked worktree is still
    /// refused. With `delete_branch`, its branch is then deleted if git finds
    /// it merged (`git branch -d`). Reply `WorktreeRemoved`, or an `Error` in
    /// git's words with nothing changed.
    RemoveWorktree {
        id: u64,
        path: String,
        force: bool,
        delete_branch: bool,
    },
    /// What a daemon is asked about relays: version 38
    /// ([`RELAY_SINCE`](crate::RELAY_SINCE)), sent only to a daemon that says `"relay"`.
    Relay(relay::RelayAsk),
    // Version 39 ([`CHAT_SINCE`]), sent only to a daemon
    // that says `"chat"`. Each is for anyone with a role in `session`
    // (Viewers too), as the device its connection's key proved (this
    // machine's own key on its socket); one without is refused as for a
    // session that doesn't exist. From inside a terminal only when this
    // machine's own user started it: `ChatRefused` with
    // [`ChatRefusal::NotThisHome`] otherwise.
    /// Watch `session`'s chat. Reply `ChatWatching` on a
    /// channel of the watch's own, with the chat as it is; there follow
    /// what the chat relay holds for this device that it hasn't taken
    /// (`ChatItem`), each thing posted from then on, and the chat's status
    /// whenever it changes (`ChatNews`). At most 64 items or 1 MiB wait
    /// untaken on a watch: more comes as the device says what it took
    /// (`ChatTaken`). The watch lasts until its channel is closed, the
    /// connection ends, or `ChatEnded`.
    ChatWatch {
        id: u64,
        session: String,
    },
    /// Open `session`'s chat: `public_state` is the public
    /// state of a chat this device made, naming this machine's relay
    /// identity ([`ChatStatus::relay`](crate::ChatStatus::relay)), with this device alone in it. A
    /// session has one chat, the first opened: reply `Done`, or
    /// `ChatRefused` ([`ChatRefusal::AlreadyOpen`](crate::ChatRefusal::AlreadyOpen) when it has one).
    ChatOpen {
        id: u64,
        session: String,
        public_state: Bytes,
    },
    /// Post to `session`'s chat, from a device in it.
    /// Reply `ChatPosted` once it is held for every device it is for, or
    /// `ChatRefused` with nothing passed on. Of the commits made for one
    /// epoch the first is ordered and the rest refused
    /// ([`ChatRefusal::StaleEpoch`](crate::ChatRefusal::StaleEpoch)).
    ChatPost {
        id: u64,
        session: String,
        post: ChatPost,
    },
    /// These are this device's key packages for `session`'s chat, in place of
    /// any the chat relay held for it: at most
    /// [`chat::MAX_KEY_PACKAGES`](crate::chat::MAX_KEY_PACKAGES). A device not
    /// in the chat that gave some waits to be let in. Reply `Done`.
    ChatKeyPackages {
        id: u64,
        session: String,
        packages: Vec<Bytes>,
    },
    /// Take one key package of `device` for `session`'s chat, from a device in
    /// the chat, to add exactly the device it let in: the chat relay gives each
    /// key package once. Reply `ChatKeyPackage`, or `ChatRefused`
    /// ([`ChatRefusal::NoKeyPackage`](crate::ChatRefusal::NoKeyPackage)).
    ChatKeyPackage {
        id: u64,
        session: String,
        device: ChatDevice,
    },
    /// This device has taken, and kept, every item of `session`'s chat
    /// `chat` (its id) up to the one with order `through`: the chat relay
    /// holds them for it no longer. Reply `Done`; nothing changes when
    /// `chat` isn't the session's chat now (one ended and opened afresh,
    /// which counts its items from 1 again).
    ChatTaken {
        id: u64,
        session: String,
        chat: Bytes,
        through: u64,
    },
    /// This device can't follow the chat `chat` (its id), as `why` says,
    /// at `epoch`, the epoch it was told: the chat relay
    /// takes it as behind, of the device the connection's transport proved
    /// alone (D3), asks the chat to remove it and holds its re-add back,
    /// for an epoch at or after the one it was last let in at and
    /// at or before the chat's. Reply `Done` (nothing changes otherwise,
    /// or when `chat` isn't the session's chat now), or `ChatRefused`
    /// (`CommitUnknown`, `NotInChat`, `NotKept`).
    ChatCannotFollow {
        id: u64,
        session: String,
        chat: Bytes,
        epoch: u64,
        why: CannotFollow,
    },
    /// A device of an owner of the session's machine drops the session's
    /// chat that is stuck there: its status is `Waits` for files that
    /// can't be read or relay keys that can't be loaded.
    /// The machine reads it again first, and keeps it moved aside, never
    /// read again; the next owner's device to open chat starts a new one.
    /// Reply `Done`, or `ChatRefused` (`OwnersOnly`, `NotStuck`,
    /// `NotKept`).
    ChatDrop {
        id: u64,
        session: String,
    },
    /// This device's person has read `session`'s chat `chat` (its id)
    /// through the item with order `through`: the chat relay raises that
    /// person's read mark to it (never lowering it, never past the chat's last
    /// order) and tells each of their watches what they haven't read now
    /// (`ChatInfo::unread`). Reply `Done`; nothing changes when `chat` isn't
    /// the session's chat now.
    ChatRead {
        id: u64,
        session: String,
        chat: Bytes,
        through: u64,
    },

    // Channel 0, major 1 only from here on.
    /// Local machine Owner only. Hand over to the checked successor, reply
    /// `HandoverOk` and exit on disconnect. `force` never skips the successor
    /// check. With `check`, only say whether it would succeed.
    Handover {
        id: u64,
        successor: Successor,
        force: bool,
        check: bool,
    },
    /// As `Handover` without `check` for daemons offering "in-place".
    /// A service-managed daemon replies `HandingOverInPlace` and execs its
    /// build in the same process on disconnect. Others hand over as usual.
    HandoverInPlace {
        id: u64,
        successor: Successor,
        force: bool,
    },

    /// As `Kill`, only when all other watchers are among `others` (up to
    /// [`MAX_OTHERS`](crate::MAX_OTHERS)). Reply `Done` or `Refused`
    /// without ending it (`Watched` names those on it).
    EndChecked {
        id: u64,
        terminal: String,
        others: Vec<PersonId>,
    },
    /// What a daemon is asked about forwards ([`forwards::ForwardAsk`]).
    #[serde(skip_serializing)]
    Forwarding(forwards::ForwardAsk),
    /// Machine Owner only. Return the user's listening TCP ports now in `PortList`.
    #[serde(skip_serializing)]
    Ports {
        id: u64,
    },
    /// Machine Owner only. Return `UsageId`, created on first request.
    #[serde(skip_serializing)]
    UsageId {
        id: u64,
    },
    /// Machine Owner only. Fork the live agent at this stable terminal id into a new
    /// private session in its folder. Major 1 only. Reply `ForkCreated` or `ForkUncertain`.
    #[serde(skip)]
    ForkConversation {
        id: u64,
        terminal: String,
        cols: u16,
        rows: u16,
        keep: bool,
    },
    /// Checked private agent handover in major one only.
    #[serde(skip)]
    AgentHandover {
        id: u64,
        ask: crate::agent_handover::Ask,
    },
    /// Local machine Owner only. Ask listening apps to show a file or Changes.
    #[serde(skip)]
    OpenInApp {
        id: u64,
        ask: crate::agent_tools::OpenInApp,
    },
    /// Setting up this machine (owners only, major 1 only).
    #[serde(skip)]
    Setup {
        id: u64,
        ask: crate::setup::Ask,
    },
    /// Receive live opens on this connection.
    #[serde(skip)]
    WatchAppActions {
        id: u64,
    },
    /// Browser agent control (major 1 only).
    #[serde(skip)]
    Browser(crate::browser::BrowserClientMsg),
    /// Generic request-response App Bridge (major 1 only).
    #[serde(skip)]
    AppBridge(crate::app_bridge::AppBridgeClientMsg),
    /// Start passing microphone audio into this channel's terminal (major 1 only).
    #[serde(skip)]
    MicStart {
        id: u64,
        start: crate::mic::MicStart,
    },
    /// Stop passing microphone audio on this channel (major 1 only).
    #[serde(skip)]
    MicStop {
        id: u64,
    },
    /// Encoded microphone audio frame on a local Unix socket / in-process channel.
    #[serde(skip)]
    MicAudio(crate::mic::MicAudio),
    /// Filesystem mutations (`file-ops`, major 1 only).
    #[serde(skip)]
    FileOp(crate::file_ops::FileOpAsk),
}
