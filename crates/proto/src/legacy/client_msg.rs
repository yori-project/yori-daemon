//! What a client sends after the greeting.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::chat::{CannotFollow, ChatDevice, ChatPost};
use super::conversation::Conversation;
use super::relay;
use super::structure::{Arrange, PinEdit};
use super::{BuildInfo, Fingerprint, Gives, KeyPress, ReachKind, Replace, Resume, Role, SshAddress, Stamp};
use bytes::Bytes;
use serde::{Deserialize, Serialize};

/// What a client sends after the greeting, each on a channel: requests on
/// channel 0, the rest on a terminal's channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientMsg {
    Subscribe {
        id: u64,
        session: Option<String>,
        after: Option<Resume>,
    },
    Create {
        id: u64,
        name: Option<String>,
        command: Option<Vec<String>>,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        keep: Option<bool>,
        conversation: Option<Conversation>,
    },
    Start {
        id: u64,
        session: String,
        name: Option<String>,
        command: Option<Vec<String>>,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        keep: Option<bool>,
        conversation: Option<Conversation>,
    },
    Join {
        id: u64,
        session: String,
    },
    Leave {
        id: u64,
        session: String,
    },
    Attach {
        id: u64,
        terminal: String,
        cols: u16,
        rows: u16,
    },
    Kill {
        id: u64,
        terminal: String,
    },
    KillAll {
        id: u64,
        session: String,
    },
    Status {
        id: u64,
    },
    Handover {
        id: u64,
        successor: BuildInfo,
        force: bool,
        check: bool,
    },
    Input(Bytes),
    Resize {
        id: u64,
        cols: u16,
        rows: u16,
    },
    TakeControl {
        id: u64,
    },
    ReleaseControl {
        id: u64,
    },
    GiveControl {
        id: u64,
        to: u64,
    },
    Credit {
        bytes: u32,
    },
    Close,
    Remove {
        id: u64,
        terminal: String,
    },
    Keep {
        id: u64,
        terminal: String,
        keep: bool,
    },
    Exec {
        id: u64,
        argv: Vec<String>,
        cwd: Option<String>,
        env: Vec<(String, String)>,
        stdin: Option<Bytes>,
        timeout: Option<u32>,
    },
    ReadFile {
        id: u64,
        path: String,
    },
    WriteFile {
        id: u64,
        path: String,
        size: u64,
        unchanged: Option<Stamp>,
    },
    EditFile {
        id: u64,
        path: String,
        edits: Vec<Replace>,
        unchanged: Option<Stamp>,
    },
    ListFolder {
        id: u64,
        path: String,
    },
    Put {
        id: u64,
        terminal: String,
        name: String,
        size: u64,
    },
    Key {
        id: u64,
        new: bool,
    },
    Net {
        id: u64,
    },
    Trust {
        id: u64,
    },
    Untrust {
        id: u64,
        who: String,
        session: Option<String>,
        check: bool,
    },
    TrustName {
        id: u64,
        who: String,
        name: String,
    },
    TrustAdd {
        id: u64,
        key: [u8; 32],
        name: String,
    },
    Machines {
        id: u64,
    },
    MachineAdd {
        id: u64,
        key: [u8; 32],
        name: String,
        addresses: Vec<String>,
        gives: Gives,
        let_in_by: Option<[u8; 32]>,
    },
    MachineRemove {
        id: u64,
        who: String,
    },
    MachineName {
        id: u64,
        who: String,
        name: String,
    },
    Data(Bytes),
    PairOpen {
        id: u64,
    },
    PairDial {
        id: u64,
        address: String,
        key: Option<[u8; 32]>,
        fingerprint: Option<Fingerprint>,
        both: bool,
        name: Option<String>,
    },
    Nearby {
        id: u64,
    },
    PairConfirm {
        attempt: u64,
        yes: bool,
    },
    Invite {
        id: u64,
        session: String,
        role: Role,
        expires: u32,
    },
    InviteWait {
        id: u64,
        invite: u64,
    },
    Invites {
        id: u64,
    },
    InviteRemove {
        id: u64,
        invite: u64,
    },
    ConfirmJoin {
        id: u64,
        join: u64,
        yes: bool,
    },
    HandoverInPlace {
        id: u64,
        successor: BuildInfo,
        force: bool,
    },
    Arrange {
        id: u64,
        session: String,
        edit: Arrange,
    },
    EditPins {
        id: u64,
        edit: PinEdit,
    },
    LeaveForGood {
        id: u64,
        session: String,
    },
    AttachWithHistory {
        id: u64,
        terminal: String,
        cols: u16,
        rows: u16,
        lines: u32,
    },
    Instance {
        id: u128,
    },
    MachineReached {
        id: u64,
        key: [u8; 32],
        refused: Option<String>,
    },
    MachineSsh {
        id: u64,
        who: String,
        ssh: Option<SshAddress>,
    },
    Looking {
        looking: bool,
    },
    Update {
        id: u64,
        version: Option<String>,
    },
    LastUpdate {
        id: u64,
    },
    TurnDown {
        id: u64,
        by: u64,
    },
    CancelAsk {
        id: u64,
    },
    AskControl {
        id: u64,
    },
    MemberRole {
        id: u64,
        who: String,
        session: String,
        role: Role,
    },
    HandBack {
        id: u64,
    },
    SessionHistory {
        id: u64,
        session: String,
        before: Option<u64>,
        limit: u32,
    },
    SessionsEnded {
        id: u64,
    },
    Seen {
        turn: u64,
    },
    Run {
        id: u64,
        name: Option<String>,
        command: Vec<String>,
        cwd: Option<String>,
        outlive: bool,
    },
    Send {
        id: u64,
        terminal: String,
        text: String,
        enter: bool,
    },
    Keys {
        id: u64,
        terminal: String,
        keys: Vec<KeyPress>,
    },
    Read {
        id: u64,
        terminal: String,
        history: u32,
    },
    Caller {
        id: u64,
    },
    MovePrivate {
        id: u64,
        terminal: String,
    },
    ReachedMachine {
        id: u64,
        key: [u8; 32],
        kind: ReachKind,
    },
    WatchNearby {
        id: u64,
    },
    Worktrees {
        id: u64,
    },
    RemoveWorktree {
        id: u64,
        path: String,
        force: bool,
        delete_branch: bool,
    },
    Relay(relay::RelayAsk),
    ChatWatch {
        id: u64,
        session: String,
    },
    ChatOpen {
        id: u64,
        session: String,
        public_state: Bytes,
    },
    ChatPost {
        id: u64,
        session: String,
        post: ChatPost,
    },
    ChatKeyPackages {
        id: u64,
        session: String,
        packages: Vec<Bytes>,
    },
    ChatKeyPackage {
        id: u64,
        session: String,
        device: ChatDevice,
    },
    ChatTaken {
        id: u64,
        session: String,
        chat: Bytes,
        through: u64,
    },
    ChatCannotFollow {
        id: u64,
        session: String,
        chat: Bytes,
        epoch: u64,
        why: CannotFollow,
    },
    ChatDrop {
        id: u64,
        session: String,
    },
    ChatRead {
        id: u64,
        session: String,
        chat: Bytes,
        through: u64,
    },
}
