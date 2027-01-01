//! The frame decoder against anything (daemon-testing.md, property and fuzz
//! targets): arbitrary bytes never panic, never get past `MAX_FRAME`, and
//! never decode to a channel past `MAX_CHANNELS`; whatever does decode
//! encodes back to the same message, or is one legacy never says and is
//! refused; and every valid frame, of every message variant, mutated
//! (flipped, cut, added to, spliced) the same.
//! `PROPTEST_CASES` runs more cases.

use crate::listed::{invite, machine};
use bytes::Bytes;
use proptest::prelude::*;
use tokio::io::AsyncWriteExt as _;
use yori_proto::{self as proto, Change, ClientMsg, MAX_CHANNELS, MAX_FRAME, Refusal, Resume, ServerMsg};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

/// A message legacy frames carry, one way.
trait Legacy: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug {
    /// Whether it is major 1's alone, though serde reads it: the golden
    /// samples of major 1 are made by reading its types. Legacy refuses to
    /// say it, so no peer ever sent one.
    fn is_never_said(&self) -> bool;
}

impl Legacy for ClientMsg {
    fn is_never_said(&self) -> bool {
        matches!(
            self,
            ClientMsg::Forwarding(_)
                | ClientMsg::Ports { .. }
                | ClientMsg::UsageId { .. }
                | ClientMsg::Relay(proto::relay::RelayAsk::SetHomeRelay { .. })
        )
    }
}

impl Legacy for ServerMsg {
    fn is_never_said(&self) -> bool {
        matches!(
            self,
            ServerMsg::FilesNotRead(_)
                | ServerMsg::Forwarding(_)
                | ServerMsg::PortList { .. }
                | ServerMsg::InputMode(_)
                | ServerMsg::UsageId { .. }
                | ServerMsg::Event { change: Change::Ports { .. }, .. }
                | ServerMsg::Refused {
                    refusal: Refusal::Watched { .. } | Refusal::NotThere { .. } | Refusal::Unreachable,
                    ..
                }
        )
    }
}

/// What a decoded frame must be: on a channel that exists, and the same
/// message when encoded again and decoded, or refused if legacy never says it.
fn decodes_sanely<T: Legacy>(frame: &[u8]) {
    if let Ok((channel, msg)) = proto::decode_on::<T>(frame) {
        assert!(channel <= MAX_CHANNELS, "channel {channel}");
        match proto::encode_on(channel, &msg) {
            Ok(again) => {
                assert!(!msg.is_never_said(), "said in legacy: {msg:?}");
                assert_eq!(proto::decode_on::<T>(&again).unwrap(), (channel, msg));
            }
            Err(e) => assert!(msg.is_never_said(), "{msg:?}: {e:#}"),
        }
    }
}

fn client_msg() -> impl Strategy<Value = ClientMsg> {
    prop_oneof![
        (any::<u64>(), proptest::option::of(".{0,20}"), proptest::option::of((any::<u64>(), any::<u64>()))).prop_map(
            |(id, session, after)| ClientMsg::Subscribe {
                id,
                session,
                after: after.map(|(epoch, seq)| Resume { epoch, seq })
            }
        ),
        (any::<u64>(), ".{0,20}", any::<u16>(), any::<u16>())
            .prop_map(|(id, terminal, cols, rows)| ClientMsg::Attach { id, terminal, cols, rows }),
        proptest::collection::vec(any::<u8>(), 0..512).prop_map(|b| ClientMsg::Input(Bytes::from(b))),
        (any::<u64>(), any::<u16>(), any::<u16>()).prop_map(|(id, cols, rows)| ClientMsg::Resize { id, cols, rows }),
        (any::<u64>(), any::<u64>()).prop_map(|(id, to)| ClientMsg::GiveControl { id, to }),
        any::<u32>().prop_map(|bytes| ClientMsg::Credit { bytes }),
        Just(ClientMsg::Close),
        any::<bool>().prop_map(|looking| ClientMsg::Looking { looking }),
        (any::<u64>(), any::<u64>()).prop_map(|(id, by)| ClientMsg::TurnDown { id, by }),
        any::<u64>().prop_map(|id| ClientMsg::CancelAsk { id }),
        any::<u64>().prop_map(|id| ClientMsg::AskControl { id }),
        (
            any::<u64>(),
            ".{0,40}",
            ".{0,40}",
            prop_oneof![Just(yori_proto::Role::Viewer), Just(yori_proto::Role::Editor)]
        )
            .prop_map(|(id, who, session, role)| ClientMsg::MemberRole { id, who, session, role }),
        any::<u64>().prop_map(|id| ClientMsg::HandBack { id }),
        (any::<u64>(), ".{0,40}", proptest::option::of(any::<u64>()), any::<u32>())
            .prop_map(|(id, session, before, limit)| ClientMsg::SessionHistory { id, session, before, limit }),
        any::<u64>().prop_map(|id| ClientMsg::SessionsEnded { id }),
        any::<u64>().prop_map(|turn| ClientMsg::Seen { turn }),
    ]
}

fn server_msg() -> impl Strategy<Value = ServerMsg> {
    prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..512).prop_map(|b| ServerMsg::Output(Bytes::from(b))),
        proptest::collection::vec(any::<u8>(), 0..512).prop_map(|b| ServerMsg::Screen(Bytes::from(b))),
        (any::<u64>(), ".{0,20}", proptest::collection::vec(any::<u8>(), 0..64), proptest::option::of(any::<u64>()))
            .prop_map(|(id, terminal, s, terminal_id)| {
                ServerMsg::Attached { id, terminal, cols: 80, rows: 24, screen: Bytes::from(s), terminal_id }
            }),
        (proptest::option::of(any::<u64>()), ".{0,40}").prop_map(|(id, message)| ServerMsg::Error { id, message }),
        any::<u64>().prop_map(|id| ServerMsg::Done { id }),
        Just(ServerMsg::Closed),
        Just(ServerMsg::Missed),
        (any::<u64>(), any::<u64>()).prop_map(|(id, seq)| ServerMsg::Resumed { id, seq }),
        (any::<u64>(), 0..13usize).prop_map(|(seq, n)| ServerMsg::Event { seq, change: every_change()[n].clone() }),
        (any::<u64>(), any::<u64>())
            .prop_map(|(by, to)| ServerMsg::AskWithdrawn { by, outcome: yori_proto::AskOutcome::Moved { to } }),
    ]
}

proptest! {
    #[test]
    fn arbitrary_frames_never_panic_and_never_name_a_channel_past_the_last(frame in proptest::collection::vec(any::<u8>(), 0..256)) {
        decodes_sanely::<ClientMsg>(&frame);
        decodes_sanely::<ServerMsg>(&frame);
        let _ = proto::decode_greeting(&frame);
    }

    #[test]
    fn a_message_on_any_channel_round_trips(channel in 0..=MAX_CHANNELS, c in client_msg(), s in server_msg()) {
        let frame = proto::encode_on(channel, &c).unwrap();
        prop_assert_eq!(proto::decode_on::<ClientMsg>(&frame).unwrap(), (channel, c));
        let frame = proto::encode_on(channel, &s).unwrap();
        prop_assert_eq!(proto::decode_on::<ServerMsg>(&frame).unwrap(), (channel, s));
    }

    #[test]
    fn no_channel_past_the_last_is_sent_or_read(channel in (MAX_CHANNELS + 1)..=u16::MAX, s in server_msg()) {
        prop_assert!(proto::encode_on(channel, &s).is_err());
        let mut frame = postcard::to_stdvec(&channel).unwrap();
        frame.extend(postcard::to_stdvec(&s).unwrap());
        prop_assert!(proto::decode_on::<ServerMsg>(&frame).is_err());
    }

    /// A stream of arbitrary bytes through the frame reader: frames come
    /// out whole and at most `MAX_FRAME` long, or reading fails; it never
    /// panics.
    #[test]
    fn an_arbitrary_stream_never_panics_the_reader(stream in proptest::collection::vec(any::<u8>(), 0..2048)) {
        runtime().block_on(async {
            let (mut a, b) = tokio::io::duplex(1 << 16);
            a.write_all(&stream).await.unwrap();
            drop(a);
            let mut r = proto::reader(b);
            while let Ok(Some(frame)) = proto::recv_frame(&mut r).await {
                assert!(frame.len() <= MAX_FRAME);
                decodes_sanely::<ClientMsg>(&frame);
            }
        });
    }
}

#[test]
fn a_frame_longer_than_the_limit_is_refused_from_its_length_alone() {
    runtime().block_on(async {
        let (mut a, b) = tokio::io::duplex(1 << 16);
        // A length one past the limit, and no body: the reader must refuse
        // it at once rather than wait for (and make room for) 16 MiB.
        a.write_all(&u32::try_from(MAX_FRAME + 1).unwrap().to_be_bytes()).await.unwrap();
        let mut r = proto::reader(b);
        assert!(proto::recv_frame(&mut r).await.is_err());

        // One exactly at the limit is read.
        let (a, b) = tokio::io::duplex(1 << 20);
        let mut w = proto::writer(a);
        let big = Bytes::from(vec![0u8; MAX_FRAME]);
        let writing = tokio::spawn(async move { proto::send_frame(&mut w, big).await });
        let mut r = proto::reader(b);
        assert_eq!(proto::recv_frame(&mut r).await.unwrap().map(|f| f.len()), Some(MAX_FRAME));
        writing.await.unwrap().unwrap();

        // And a writer won't send one past it.
        let (a, _b) = tokio::io::duplex(1 << 20);
        let mut w = proto::writer(a);
        assert!(proto::send_frame(&mut w, Bytes::from(vec![0u8; MAX_FRAME + 1])).await.is_err());
    });
}

// Mutations of valid frames, across every message variant: each frame of
// every kind, then a bit flipped, cut short, bytes put in, or the start of
// one spliced to the end of another. Nothing panics, and whatever still
// decodes is on a channel that exists and round-trips (`decodes_sanely`).

fn successor() -> yori_proto::Successor {
    let reading = yori_proto::FileReading { kind: "sessions".into(), majors: vec![5, 16], features: vec![] };
    yori_proto::Successor {
        release: "0.1.2".into(),
        build: "0123456789ab".into(),
        protocol_majors: vec![0, 1],
        holder_majors: vec![0, u8::MAX],
        files: vec![reading],
    }
}

fn build() -> yori_proto::BuildInfo {
    yori_proto::BuildInfo {
        version: "0.1.0".into(),
        build: "0123456789ab".into(),
        generation: 1,
        holder_revision: 4,
        state_format: 5,
    }
}

fn terminal(state: yori_proto::TerminalState) -> yori_proto::TerminalInfo {
    yori_proto::TerminalInfo {
        id: 9,
        number: 1,
        name: Some("tests".into()),
        command: "cargo test".into(),
        folder: Some("/src/api".into()),
        title: Some("tests".into()),
        cols: 80,
        rows: 24,
        state,
        approximate: true,
        cap_hit: false,
        keep: true,
        program: Some(yori_proto::Program { name: "node".into(), script: Some("agent".into()) }),
        started_by: Some(yori_proto::Person { name: "kai".into(), fingerprint: None, you: false, this_device: false }),
        agent: Some(yori_proto::AgentInfo {
            state: yori_proto::AgentState::Working,
            needs: None,
            app: Some("agent".into()),
            title: Some("tests".into()),
            msg: None,
            progress: Some(7),
            turn: 1,
            since: 3,
            seen: 1,
            asked_at: Some(1),
            moved_since_asked: true,
        }),
        parent: Some(8),
        conversation: Some(yori_proto::Conversation { program: "an-agent".into(), id: "0f3a".into() }),
        ports: Vec::new(),
        mic_ready: false,
    }
}

fn member() -> yori_proto::MemberInfo {
    yori_proto::MemberInfo {
        id: 3,
        name: "kai".into(),
        fingerprint: Some(yori_proto::Fingerprint([0x4f; 8])),
        role: yori_proto::Role::Editor,
        watching: vec![9],
        driving: vec![9],
        you: true,
        counted_as: None,
        this_connection: false,
    }
}

fn session() -> yori_proto::SessionInfo {
    use yori_proto::{SessionInfo, TerminalState};
    SessionInfo {
        id: 7,
        name: "api".into(),
        members: vec![member()],
        terminals: vec![
            terminal(TerminalState::Unreachable),
            terminal(TerminalState::Exited { code: Some(3), ended_by: None }),
        ],
        structure: structure(),
        role: Some(yori_proto::Role::Editor),
        shared: true,
    }
}

fn structure() -> yori_proto::Structure {
    use yori_proto::{Axis, Part, Structure, Tab};
    Structure {
        tabs: vec![
            Tab {
                id: 1,
                parts: vec![
                    Part::Split { id: 2, axis: Axis::Down, ratio: 9999 },
                    Part::Pane { id: 3, terminal: 9 },
                    Part::Pane { id: 4, terminal: 10 },
                ],
            },
            Tab { id: 5, parts: vec![Part::Pane { id: 6, terminal: 11 }] },
        ],
        read_only: None,
        kept_unseen: 0,
    }
}

fn pins() -> yori_proto::Pins {
    use yori_proto::{Pin, Pinned, Pins};
    Pins {
        pinned: vec![
            Pinned::Group {
                id: 1,
                name: "Client work".into(),
                pins: vec![Pin { id: 2, path: "/a".into() }, Pin { id: 3, path: "/b".into() }],
            },
            Pinned::Pin(Pin { id: 4, path: "/src/api".into() }),
        ],
        read_only: None,
        kept_unseen: 0,
    }
}

/// One of every change an event carries, and every terminal state.
fn every_change() -> Vec<Change> {
    use yori_proto::TerminalState;
    vec![
        Change::SessionAdded(session()),
        Change::SessionRemoved { session: 7 },
        Change::Member { session: 7, member: member() },
        Change::MemberLeft { session: 7, member: 3 },
        Change::Terminal { session: 7, terminal: terminal(TerminalState::Running) },
        Change::Terminal { session: 7, terminal: terminal(TerminalState::Lost) },
        Change::Terminal { session: 7, terminal: terminal(TerminalState::LostKept) },
        Change::Terminal { session: 7, terminal: terminal(TerminalState::Exited { code: None, ended_by: None }) },
        Change::TerminalRemoved { session: 7, terminal: 9, by: None },
        Change::Structure { session: 7, structure: structure() },
        Change::Pins(pins()),
        Change::Machines,
        Change::Role { session: 7, role: yori_proto::Role::Viewer },
        Change::Shared { session: 7, shared: true },
        Change::TakenPrivate { session: 7, terminal: 9, by: person(false), to: None },
        Change::TakenPrivate { session: 7, terminal: 9, by: person(true), to: Some(8) },
    ]
}

/// A session history's entry: a control change, the
/// deepest kind.
fn history_entry() -> yori_proto::HistoryEntry {
    let kai = yori_proto::Person {
        name: "kai".into(),
        fingerprint: Some(yori_proto::Fingerprint([7; 8])),
        you: false,
        this_device: false,
    };
    let moved =
        yori_proto::ControlMove { from: None, to: Some(kai.clone()), how: yori_proto::ControlHow::Handed { by: kai } };
    yori_proto::HistoryEntry {
        number: 12,
        at: 1_730_800_000_000,
        what: yori_proto::Happened::Control { terminal: 9, address: "api/1".into(), moved },
    }
}

/// One of every client message variant.
fn every_client_msg() -> Vec<ClientMsg> {
    vec![
        ClientMsg::Subscribe {
            id: 1,
            session: Some("#0123456789abcdef".into()),
            after: Some(Resume { epoch: 5, seq: 6 }),
        },
        ClientMsg::Create {
            id: 2,
            name: Some("b".into()),
            command: Some(vec!["cat".into()]),
            cwd: Some("/".into()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        },
        ClientMsg::Start {
            id: 3,
            session: "api".into(),
            name: None,
            command: Some(vec!["an-agent".into(), "0f3a".into()]),
            cwd: None,
            cols: 1,
            rows: 1,
            keep: Some(true),
            conversation: Some(yori_proto::Conversation { program: "an-agent".into(), id: "0f3a".into() }),
        },
        ClientMsg::Join { id: 4, session: "api".into() },
        ClientMsg::Leave { id: 13, session: "api".into() },
        ClientMsg::Attach { id: 5, terminal: "api/1".into(), cols: 80, rows: 24 },
        ClientMsg::Kill { id: 6, terminal: "#0123456789abcdef".into() },
        ClientMsg::KillAll { id: 7, session: "api".into() },
        ClientMsg::Status { id: 8 },
        ClientMsg::LegacyHandover { id: u64::MAX, successor: build(), force: true, check: false },
        ClientMsg::Input(Bytes::from_static(b"ls -la\r\x1b[A")),
        ClientMsg::Resize { id: 9, cols: 1000, rows: 500 },
        ClientMsg::TakeControl { id: 10 },
        ClientMsg::ReleaseControl { id: 11 },
        ClientMsg::GiveControl { id: 12, to: 3 },
        ClientMsg::Credit { bytes: u32::MAX },
        ClientMsg::Close,
        ClientMsg::Remove { id: 20, terminal: "api/2".into() },
        ClientMsg::Keep { id: 21, terminal: "#0123456789abcdef".into(), keep: true },
        ClientMsg::Exec {
            id: 14,
            argv: vec!["sh".into(), "-c".into(), "exit 3".into()],
            cwd: Some("/".into()),
            env: vec![("A".into(), "b".into())],
            stdin: Some(Bytes::from_static(b"in")),
            timeout: Some(1),
        },
        ClientMsg::ReadFile { id: 15, path: "/etc/hosts".into() },
        ClientMsg::WriteFile { id: 16, path: "a".into(), size: 2, unchanged: Some(stamp()) },
        ClientMsg::EditFile {
            id: 17,
            path: "a".into(),
            edits: vec![yori_proto::Replace { old: "x".into(), new: "".into() }],
            unchanged: None,
        },
        ClientMsg::ListFolder { id: 18, path: "/".into() },
        ClientMsg::Put { id: 19, terminal: "api/1".into(), name: "a.png".into(), size: 4 },
        ClientMsg::Data(Bytes::from_static(b"\0\x01")),
        ClientMsg::Key { id: 22, new: false },
        ClientMsg::Net { id: 23 },
        ClientMsg::Trust { id: 24 },
        ClientMsg::Untrust { id: 25, who: "kai".into(), session: None, check: false },
        ClientMsg::TrustName { id: 26, who: "4f2c91d0".into(), name: "kai".into() },
        ClientMsg::TrustAdd { id: 27, key: [0xff; 32], name: "".into() },
        ClientMsg::Machines { id: 28 },
        ClientMsg::MachineAdd {
            id: 29,
            key: [1; 32],
            name: "studio".into(),
            addresses: vec!["dev".into()],
            gives: yori_proto::Gives::Owner,
            let_in_by: Some([9; 32]),
        },
        ClientMsg::MachineRemove { id: 30, who: "studio".into() },
        ClientMsg::MachineName { id: 31, who: "4f2c91d0".into(), name: "desk".into() },
        ClientMsg::PairOpen { id: 32 },
        ClientMsg::PairDial {
            id: 33,
            address: "dev".into(),
            key: Some([4; 32]),
            fingerprint: None,
            both: true,
            name: Some("dev".into()),
        },
        ClientMsg::PairDial {
            id: 34,
            address: "[::1]:4710".into(),
            key: None,
            fingerprint: Some(yori_proto::Fingerprint([5; 8])),
            both: false,
            name: None,
        },
        ClientMsg::Nearby { id: 35 },
        ClientMsg::PairConfirm { attempt: 7, yes: true },
        ClientMsg::Invite { id: 40, session: "pair".into(), role: yori_proto::Role::Editor, expires: 600 },
        ClientMsg::InviteWait { id: 41, invite: u64::MAX },
        ClientMsg::Invites { id: 42 },
        ClientMsg::InviteRemove { id: 43, invite: 1 },
        ClientMsg::ConfirmJoin { id: 44, join: 7, yes: true },
        ClientMsg::LegacyHandoverInPlace { id: 45, successor: build(), force: false },
        ClientMsg::Arrange {
            id: 46,
            session: "api".into(),
            edit: yori_proto::Arrange::Split { pane: 1, axis: yori_proto::Axis::Down, split: 2, new: 3, terminal: 9 },
        },
        ClientMsg::EditPins {
            id: 47,
            edit: yori_proto::PinEdit::Pin { pin: 1, path: "/src/api".into(), before: Some(2) },
        },
        ClientMsg::LeaveForGood { id: 48, session: "pair".into() },
        ClientMsg::AttachWithHistory { id: 49, terminal: "pair/1".into(), cols: 80, rows: 24, lines: 10_000 },
        ClientMsg::Instance { id: 0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c834 },
        ClientMsg::MachineReached { id: 50, key: [7; 32], refused: Some("this machine doesn't trust your key".into()) },
        ClientMsg::MachineSsh {
            id: 51,
            who: "studio".into(),
            ssh: Some(yori_proto::SshAddress { address: "alice@studio".into(), port: Some(2222) }),
        },
        ClientMsg::Looking { looking: true },
        ClientMsg::Update { id: 52, version: Some("0.2.0".into()) },
        ClientMsg::Update { id: 53, version: None },
        ClientMsg::LastUpdate { id: 54 },
        ClientMsg::TurnDown { id: 55, by: 3 },
        ClientMsg::CancelAsk { id: 56 },
        ClientMsg::AskControl { id: 57 },
        ClientMsg::MemberRole { id: 58, who: "kai".into(), session: "api".into(), role: yori_proto::Role::Viewer },
        ClientMsg::HandBack { id: 59 },
        ClientMsg::SessionHistory { id: 60, session: "api".into(), before: Some(201), limit: 200 },
        ClientMsg::SessionsEnded { id: 61 },
        ClientMsg::Seen { turn: 4 },
        ClientMsg::Run {
            id: 60,
            name: Some("tests".into()),
            command: vec!["yori-fake-agent".into(), "status".into()],
            cwd: Some("/src/api".into()),
            outlive: true,
        },
        ClientMsg::Send { id: 61, terminal: "api/2".into(), text: "go\u{1b}[201~".into(), enter: true },
        ClientMsg::Keys {
            id: 62,
            terminal: "#9e3779b97f4a7c15".into(),
            keys: vec![
                yori_proto::KeyPress { key: yori_proto::NamedKey::Up, ctrl: false, alt: false, shift: false },
                yori_proto::KeyPress { key: yori_proto::NamedKey::Char('c'), ctrl: true, alt: false, shift: false },
                yori_proto::KeyPress { key: yori_proto::NamedKey::F(5), ctrl: false, alt: true, shift: true },
            ],
        },
        ClientMsg::Read { id: 63, terminal: "api/2".into(), history: 50 },
        ClientMsg::Caller { id: 64 },
        ClientMsg::MovePrivate { id: 65, terminal: "api/3".into() },
        ClientMsg::ReachedMachine { id: 66, key: [7; 32], kind: yori_proto::ReachKind::Ended },
        ClientMsg::WatchNearby { id: 67 },
        ClientMsg::Worktrees { id: 68 },
        ClientMsg::RemoveWorktree { id: 69, path: "/src/api-links".into(), force: false, delete_branch: true },
        ClientMsg::Relay(proto::relay::RelayAsk::ReachMe { id: 70, on: true }),
        ClientMsg::ChatWatch { id: 70, session: "api".into() },
        ClientMsg::ChatOpen { id: 71, session: "api".into(), public_state: Bytes::from_static(b"public state") },
        ClientMsg::ChatPost {
            id: 72,
            session: "api".into(),
            post: yori_proto::ChatPost::Add {
                commit: Bytes::from_static(b"a commit"),
                welcome: Bytes::from_static(b"a welcome"),
            },
        },
        ClientMsg::ChatKeyPackages { id: 73, session: "api".into(), packages: vec![Bytes::from_static(b"a package")] },
        ClientMsg::ChatKeyPackage { id: 74, session: "api".into(), device: [7; 32] },
        ClientMsg::ChatTaken { id: 75, session: "api".into(), chat: Bytes::from_static(b"a chat"), through: u64::MAX },
        ClientMsg::ChatCannotFollow {
            id: 76,
            session: "api".into(),
            chat: Bytes::from_static(b"a chat"),
            epoch: u64::MAX,
            why: yori_proto::CannotFollow::Welcome,
        },
        ClientMsg::ChatDrop { id: 77, session: "api".into() },
        ClientMsg::ChatRead { id: 78, session: "api".into(), chat: Bytes::from_static(b"a chat"), through: u64::MAX },
        ClientMsg::Handover { id: 79, successor: successor(), force: true, check: true },
        ClientMsg::HandoverInPlace { id: 80, successor: successor(), force: false },
        ClientMsg::EndChecked {
            id: 81,
            terminal: "api/2".into(),
            others: vec![
                yori_proto::PersonId::Owners,
                yori_proto::PersonId::Member(yori_proto::Fingerprint([7; 8])),
                yori_proto::PersonId::Connection(u64::MAX),
            ],
        },
    ]
}

fn stamp() -> yori_proto::Stamp {
    let at = yori_proto::Modified { secs: -1, nanos: 5 };
    yori_proto::Stamp { size: 2, modified: at, inode: u64::MAX, changed: at }
}

fn file() -> yori_proto::FileInfo {
    let s = stamp();
    yori_proto::FileInfo {
        path: "/a".into(),
        size: 2,
        modified: s.modified,
        mode: 0o600,
        inode: s.inode,
        changed: s.changed,
    }
}

/// One of every daemon message variant.
fn every_server_msg() -> Vec<ServerMsg> {
    use yori_proto::{
        DaemonStatus, EndedTerminal, HolderInfo, HolderLimits, LimitsStatus, MemoryGuard, Presence, Present,
        ProcessCap, Role, TerminalLimit, TerminalStatus,
    };
    let status = DaemonStatus {
        build: yori_proto::Build {
            release: "0.1.0".into(),
            build: "0123456789ab".into(),
            made: yori_proto::Made::Unsaid,
        },
        pid: 42,
        holders: vec![HolderInfo {
            build: "ab".into(),
            version: "0.1.0".into(),
            generation: 1,
            revision: 4,
            pid: Some(43),
            terminals: 2,
            current: true,
            problem: Some("why".into()),
        }],
        terminals: vec![TerminalStatus {
            name: "api/1".into(),
            holder: "ab".into(),
            approximate: None,
            unreachable: true,
        }],
        lost: vec!["api/2".into()],
        ended: vec![EndedTerminal { name: "api/3".into(), code: Some(7) }],
        left_alone: Vec::new(),
        set_aside: Vec::new(),
    };
    let limits = LimitsStatus {
        memory: MemoryGuard::Slice { slice: "yori.slice".into(), max: 1 << 30, ram: 1 << 31 },
        holders: vec![HolderLimits {
            build: "ab".into(),
            pid: None,
            cap: Some(ProcessCap::Rlimit { max: 4096, why: "no".into() }),
        }],
        terminals: vec![TerminalLimit {
            name: "api/1".into(),
            cap: Some(ProcessCap::None { why: "x".into() }),
            hit: true,
        }],
    };
    let presence = Presence {
        members: vec![Present {
            id: 3,
            name: "kai".into(),
            fingerprint: None,
            role: Role::Owner,
            watching: true,
            driving: false,
            looking: true,
            asking: true,
            you: true,
            ask_order: Some(0),
            mic: false,
        }],
        driver: None,
        cols: 80,
        rows: 24,
    };
    let mut all = vec![
        ServerMsg::Snapshot { id: Some(1), epoch: 0x5eed, seq: 3, sessions: vec![session()], pins: Some(pins()) },
        ServerMsg::Resumed { id: 1, seq: 4 },
        ServerMsg::Missed,
        ServerMsg::Created { id: 2, terminal: "api/3".into() },
        ServerMsg::Joined { id: 4, session: session() },
        ServerMsg::Status { id: 8, status, limits },
        ServerMsg::HandoverOk { id: 9, terminals: 2 },
        ServerMsg::Done { id: 6 },
        ServerMsg::Error { id: Some(7), message: "no session called \"x\"".into() },
        ServerMsg::Error { id: None, message: "unreachable".into() },
        ServerMsg::Attached {
            id: 5,
            terminal: "api/1".into(),
            cols: 80,
            rows: 24,
            screen: Bytes::from_static(b"\x1b[H$ "),
            terminal_id: Some(9),
        },
        ServerMsg::Output(Bytes::from_static(b"hello\r\n")),
        ServerMsg::Screen(Bytes::from_static(b"\x1b[2J$ ")),
        ServerMsg::Presence(presence),
        ServerMsg::ControlRequested { by: 4 },
        ServerMsg::ScreenApproximate,
        ServerMsg::Exited { code: Some(1) },
        ServerMsg::Lost,
        ServerMsg::Closed,
        ServerMsg::Edited { id: 17, file: file() },
        ServerMsg::Listing {
            id: 18,
            folder: "/".into(),
            entries: vec![yori_proto::Entry {
                name: ".hidden".into(),
                kind: yori_proto::EntryKind::Other,
                size: 0,
                link: true,
            }],
            cut: false,
        },
        ServerMsg::ExecStarted { id: 14 },
        ServerMsg::Reading { id: 15, file: file() },
        ServerMsg::Ready { id: 16 },
        ServerMsg::ExecOutput { stream: yori_proto::Stream::Stderr, bytes: Bytes::from_static(b"err\n") },
        ServerMsg::Data(Bytes::from_static(b"127.0.0.1")),
        ServerMsg::Credit { bytes: 66 },
        ServerMsg::ExecEnded(yori_proto::ExecEnd {
            code: Some(3),
            signal: None,
            timed_out: false,
            stdout_cut: false,
            stderr_cut: true,
        }),
        ServerMsg::ReadEnded { cut: true },
        ServerMsg::Written { file: file() },
        ServerMsg::Failed { message: "no".into(), refusal: None },
        ServerMsg::Key {
            id: 22,
            key: yori_proto::KeyInfo {
                name: "studio".into(),
                fingerprint: yori_proto::Fingerprint([1; 8]),
                key: [2; 32],
            },
        },
        ServerMsg::Net {
            id: 23,
            net: yori_proto::NetStatus {
                listening: vec![],
                not_listening: Some("nothing to let in".into()),
                problems: vec![],
                connections: vec![yori_proto::NetConnection {
                    member: 1,
                    address: "[::1]:52011".into(),
                    rtt_us: 1500,
                    name: "laptop".into(),
                    fingerprint: yori_proto::Fingerprint([3; 8]),
                    owner: true,
                    sessions: vec![],
                }],
                direct_paths: yori_proto::DirectPaths::OffNetworksUnreadable,
            },
        },
        ServerMsg::Trust {
            id: 24,
            trust: yori_proto::TrustInfo {
                devices: vec![device()],
                members: vec![yori_proto::TrustedMember {
                    name: "kai".into(),
                    fingerprint: yori_proto::Fingerprint([5; 8]),
                    key: [6; 32],
                    since: 1,
                    sessions: vec![yori_proto::MemberSession { session: 7, name: None, role: Role::Viewer }],
                }],
            },
        },
        ServerMsg::Untrusted {
            id: 25,
            untrusted: yori_proto::Untrusted {
                name: "kai".into(),
                fingerprint: yori_proto::Fingerprint([5; 8]),
                key: [9; 32],
                entirely: true,
                sessions: vec![],
                disconnected: 2,
                watching: vec![],
                driving: vec![],
            },
        },
        ServerMsg::Trusted { id: 27, device: device() },
        ServerMsg::Machines {
            id: 28,
            machines: vec![
                machine(yori_proto::Gives::Owner),
                machine(yori_proto::Gives::Sessions(vec![yori_proto::MemberSession {
                    session: 7,
                    name: Some("pair".into()),
                    role: Role::Editor,
                }])),
            ],
        },
        ServerMsg::MachineAdded { id: 29, machine: machine(yori_proto::Gives::Owner) },
        ServerMsg::Pairing {
            id: 30,
            pairing: yori_proto::PairingInfo {
                name: "studio".into(),
                fingerprint: yori_proto::Fingerprint([1; 8]),
                window_secs: Some(300),
                anywhere: Some("y1:key@relay.example.org".into()),
            },
        },
        ServerMsg::PairCode(yori_proto::PairCode {
            attempt: 7,
            peer: yori_proto::PairPeer {
                name: "laptop".into(),
                user: "matt".into(),
                fingerprint: yori_proto::Fingerprint([2; 8]),
                key: [3; 32],
                address: "127.0.0.1:52011".into(),
            },
            both: false,
            code: yori_proto::Code("482913".into()),
        }),
        ServerMsg::PairConfirmed,
        ServerMsg::PairEnded(yori_proto::PairEnd::Paired {
            name: "laptop".into(),
            fingerprint: yori_proto::Fingerprint([2; 8]),
            let_in_by: Some([3; 32]),
        }),
        ServerMsg::PairEnded(yori_proto::PairEnd::Refused("the codes didn't match".into())),
        ServerMsg::PairClosed { why: "paired with laptop".into() },
        ServerMsg::PairNotice { why: "an attempt from 127.0.0.1 ended before a code".into() },
        ServerMsg::Nearby {
            id: 31,
            machines: vec![yori_proto::NearbyMachine {
                name: "studio".into(),
                fingerprint: yori_proto::Fingerprint([1; 8]),
                addresses: vec!["127.0.0.1:4710".into()],
                tag: Some(0xbeef),
            }],
        },
        ServerMsg::Invites { id: 40, invites: vec![invite(), invite()] },
        ServerMsg::Inviting { id: 41, invite: invite(), code: Some("otter-lamp-49-river".into()) },
        ServerMsg::Inviting { id: 42, invite: invite(), code: None },
        ServerMsg::JoinAsked {
            join: 7,
            name: "kai".into(),
            fingerprint: yori_proto::Fingerprint([9; 8]),
            code: "482913".into(),
            key: Some([5; 32]),
        },
        ServerMsg::JoinEnded { join: 7, outcome: yori_proto::JoinOutcome::LetIn },
        ServerMsg::JoinEnded { join: 8, outcome: yori_proto::JoinOutcome::Refused("no".into()) },
        ServerMsg::InviteEnded { why: "it was used".into() },
        ServerMsg::HandingOverInPlace { id: 45, terminals: 3 },
        ServerMsg::History { bytes: Bytes::from_static(b"\x1b[31mone\x1b[0m\r\ntwo"), last: false },
        ServerMsg::History { bytes: Bytes::new(), last: true },
        ServerMsg::LastUpdate { id: 54, update: None },
        ServerMsg::LastUpdate {
            id: 55,
            update: Some(yori_proto::UpdateReport { asked: Some("0.2.0".into()), started: 1_762_000_000, ended: None }),
        },
        ServerMsg::LastUpdate {
            id: 56,
            update: Some(yori_proto::UpdateReport {
                asked: None,
                started: 1,
                ended: Some(yori_proto::UpdateEnd::Updated { version: "0.2.0+a1b2c3d".into() }),
            }),
        },
        ServerMsg::LastUpdate {
            id: 57,
            update: Some(yori_proto::UpdateReport {
                asked: None,
                started: 1,
                ended: Some(yori_proto::UpdateEnd::Failed { why: "no such release".into() }),
            }),
        },
        ServerMsg::AskEnded { outcome: yori_proto::AskOutcome::Unanswered },
        ServerMsg::AskWithdrawn { by: 3, outcome: yori_proto::AskOutcome::Cancelled },
        ServerMsg::ControlMoved(yori_proto::ControlMove {
            from: Some(person(false)),
            to: None,
            how: yori_proto::ControlHow::Lowered { by: Some(person(true)), owner: true },
        }),
        ServerMsg::Notice(yori_proto::Notice::KeysGoNowhere { driver: Some(person(false)) }),
        ServerMsg::Refused { id: 9, refusal: yori_proto::Refusal::NotNow { by: person(false), seconds: 7 } },
        ServerMsg::InviteOver { how: yori_proto::InviteEnd::Used { by: "kai".into() } },
        ServerMsg::AccessChanged,
        ServerMsg::AskEnded { outcome: yori_proto::AskOutcome::TurnedDown { by: Some(person(false)) } },
        ServerMsg::AgentStatus(yori_proto::AgentStatus {
            state: Some(yori_proto::AgentState::Blocked),
            needs: Some(yori_proto::AgentNeeds::Permission),
            app: Some("cargo".into()),
            turn: u64::MAX,
            live: true,
        }),
        ServerMsg::AgentStatus(yori_proto::AgentStatus { state: None, needs: None, app: None, turn: 0, live: false }),
        ServerMsg::SessionHistory { id: 33, entries: vec![history_entry()], more: true },
        ServerMsg::SessionsEnded {
            id: 34,
            sessions: vec![yori_proto::EndedSession { id: 7, name: "api".into(), ended: 1, entries: 2 }],
        },
        ServerMsg::HistoryAdded { session: 7, entry: history_entry() },
        ServerMsg::Ran {
            id: 58,
            helper: yori_proto::Placed { id: 2, address: "api/tests".into() },
            parent: yori_proto::Placed { id: 1, address: "api/1".into() },
        },
        ServerMsg::Text {
            id: 59,
            text: yori_proto::ScreenText {
                lines: vec!["$ ls".into(), "a  b".into()],
                history: vec!["old".into()],
                cursor: (2, 1),
                cols: 80,
                rows: 24,
                title: Some("sh".into()),
                folder: Some("/src/api".into()),
                alternate: false,
                agent: terminal(yori_proto::TerminalState::Running).agent,
            },
        },
        ServerMsg::Caller { id: 60, caller: Some(yori_proto::Placed { id: 1, address: "api/1".into() }) },
        ServerMsg::Caller { id: 61, caller: None },
        ServerMsg::Refused { id: 62, refusal: yori_proto::Refusal::DrivenBy { by: person(false) } },
        ServerMsg::Refused { id: 63, refusal: yori_proto::Refusal::TooManyHelpers { most: 32 } },
        ServerMsg::Refused { id: 64, refusal: yori_proto::Refusal::NotInTerminal },
        ServerMsg::MovedPrivate { id: 65, session: 8, terminal: "api-2/3".into() },
        ServerMsg::ControlMoved(yori_proto::ControlMove {
            from: Some(person(false)),
            to: None,
            how: yori_proto::ControlHow::TakenPrivate { by: person(true) },
        }),
        ServerMsg::TakenPrivate { by: person(false) },
        ServerMsg::WatchingNearby { id: 66 },
        ServerMsg::NearbyFound(yori_proto::NearbyMachine {
            name: "studio".into(),
            fingerprint: yori_proto::Fingerprint([4; 8]),
            addresses: vec!["10.0.0.4:4710".into()],
            tag: Some(0xbeef),
        }),
        ServerMsg::NearbyGone { fingerprint: yori_proto::Fingerprint([4; 8]) },
        ServerMsg::NearbyEnded { why: "it stopped looking".into() },
        ServerMsg::Release { latest: Some("0.4.18".into()) },
        ServerMsg::WorktreeList {
            id: 68,
            searched_at: 1_794_190_493_000,
            cut: false,
            now: 1_794_190_500_000,
            generation: 1_794_190_500_000_000,
            repositories: vec![yori_proto::Repository {
                path: "/src/api".into(),
                bare: false,
                default_branch: Some("origin/main".into()),
                worktrees: vec![
                    yori_proto::Worktree {
                        path: "/src/api-links".into(),
                        main: false,
                        head: yori_proto::Head::Detached("3f2a9c1".into()),
                        locked: false,
                        gone: true,
                        made_at: None,
                        state: yori_proto::WorktreeState::Read(yori_proto::WorktreeFacts {
                            last_commit_at: Some(1_794_190_000_000),
                            compared_with: yori_proto::ComparedWith::MergeBase {
                                branch: "origin/main".into(),
                                commit: "9c1e5d2".into(),
                                counts: yori_proto::AgainstDefault {
                                    ahead: 2,
                                    behind: 0,
                                    files_changed: 3,
                                    insertions: 40,
                                    deletions: u32::MAX,
                                },
                            },
                            uncommitted: 0,
                        }),
                        terminals: vec![5, u64::MAX],
                        size: Some(19_200_000_000),
                    },
                    yori_proto::Worktree {
                        path: "/src/api-broken".into(),
                        main: false,
                        head: yori_proto::Head::Branch("fix".into()),
                        locked: true,
                        gone: false,
                        made_at: Some(7),
                        state: yori_proto::WorktreeState::Unreadable { reason: "index file corrupt".into() },
                        terminals: vec![],
                        size: None,
                    },
                ],
            }],
        },
        ServerMsg::WorktreeRemoved {
            id: 69,
            branch: yori_proto::BranchOutcome::Kept { branch: "feat/links".into(), reason: "not fully merged".into() },
            generation: 1_794_190_500_000_001,
        },
        ServerMsg::HomeRelay { relay: Err(yori_proto::relay::NoRelay::Off) },
        ServerMsg::ChatWatching { id: 70, status: chat_status(yori_proto::ChatStanding::Inside), session: 9, held: 4 },
        ServerMsg::ChatItem(yori_proto::ChatItem {
            order: 12,
            at: 1_794_873_600_000,
            what: yori_proto::ChatPassed::Welcome(Bytes::from_static(b"a welcome")),
        }),
        ServerMsg::ChatNews(chat_status(yori_proto::ChatStanding::Outside { key_packages: 8 })),
        ServerMsg::ChatEnded(yori_proto::ChatEnd::SessionEnded),
        ServerMsg::ChatPosted { id: 72, order: 13, at: 1_794_873_600_001 },
        ServerMsg::ChatKeyPackage { id: 74, package: Bytes::from_static(b"a package") },
        ServerMsg::ChatRefused { id: 72, refusal: yori_proto::ChatRefusal::NoRole { device: [7; 32] } },
        ServerMsg::LetInNoMore { why: "this machine no longer trusts your key".into() },
        ServerMsg::ChatAgain(yori_proto::Again::Kept),
        ServerMsg::DirectPaths { direct_paths: yori_proto::DirectPaths::OffNetworksUnreadable },
        ServerMsg::HistoryAdded {
            session: 7,
            entry: yori_proto::HistoryEntry {
                number: 13,
                at: 1_730_800_000_001,
                what: yori_proto::Happened::TakenPrivate {
                    terminal: 9,
                    address: "api/3".into(),
                    to: "api-2/3".into(),
                    by: person(true),
                },
            },
        },
    ];
    all.extend(every_change().into_iter().zip(1..).map(|(change, seq)| ServerMsg::Event { seq, change }));
    all
}

fn chat_status(you: yori_proto::ChatStanding) -> yori_proto::ChatStatus {
    yori_proto::ChatStatus {
        chat: yori_proto::ChatNow::Open {
            relay: Bytes::from_static(&[9; 96]),
            info: yori_proto::ChatInfo {
                id: Bytes::from_static(&[3; 32]),
                epoch: 4,
                devices: vec![[7; 32], [8; 32]],
                waiting: vec![[6; 32]],
                held_back: vec![yori_proto::HeldBack { device: [5; 32], remaining: u64::MAX }],
                you,
                roles: vec![([7; 32], yori_proto::Role::Owner), ([6; 32], yori_proto::Role::Viewer)],
                unread: u64::MAX,
            },
        },
    }
}

fn person(you: bool) -> yori_proto::Person {
    yori_proto::Person {
        name: "kai".into(),
        fingerprint: Some(yori_proto::Fingerprint([0x4f; 8])),
        you,
        this_device: false,
    }
}

fn device() -> yori_proto::TrustedDevice {
    yori_proto::TrustedDevice {
        name: "laptop".into(),
        fingerprint: yori_proto::Fingerprint([3; 8]),
        key: [4; 32],
        added: yori_proto::Added::Ssh,
        since: 0,
        last_seen: None,
    }
}

/// Every valid frame of both kinds, each on a channel of its own kind.
fn valid_frames() -> Vec<Vec<u8>> {
    let mut frames: Vec<Vec<u8>> = Vec::new();
    for m in every_client_msg() {
        let channel = if m.is_request() { 0 } else { MAX_CHANNELS };
        frames.push(proto::encode_on(channel, &m).unwrap());
    }
    for (n, m) in every_server_msg().into_iter().enumerate() {
        frames.push(proto::encode_on(u16::try_from(n).unwrap() % (MAX_CHANNELS + 1), &m).unwrap());
    }
    frames
}

#[derive(Debug, Clone)]
enum Mutation {
    /// Flip bit `bit` of byte `at` (each taken modulo the frame).
    Flip { at: usize, bit: u8 },
    /// Keep only the first `len` bytes.
    Truncate { len: usize },
    /// Put `bytes` in before byte `at`.
    Insert { at: usize, bytes: Vec<u8> },
    /// The first `head` bytes, then frame `other` from byte `tail` on.
    Splice { head: usize, other: usize, tail: usize },
}

fn mutation() -> impl Strategy<Value = Mutation> {
    prop_oneof![
        (any::<usize>(), 0u8..8).prop_map(|(at, bit)| Mutation::Flip { at, bit }),
        any::<usize>().prop_map(|len| Mutation::Truncate { len }),
        (any::<usize>(), proptest::collection::vec(any::<u8>(), 1..16))
            .prop_map(|(at, bytes)| Mutation::Insert { at, bytes }),
        (any::<usize>(), any::<usize>(), any::<usize>()).prop_map(|(head, other, tail)| Mutation::Splice {
            head,
            other,
            tail
        }),
    ]
}

fn mutated(frames: &[Vec<u8>], which: usize, how: &[Mutation]) -> Vec<u8> {
    let mut frame = frames[which % frames.len()].clone();
    for m in how {
        match m {
            Mutation::Flip { at, bit } if !frame.is_empty() => {
                let at = at % frame.len();
                frame[at] ^= 1 << bit;
            }
            Mutation::Flip { .. } => {}
            Mutation::Truncate { len } => frame.truncate(len % (frame.len() + 1)),
            Mutation::Insert { at, bytes } => {
                let at = at % (frame.len() + 1);
                frame.splice(at..at, bytes.iter().copied());
            }
            Mutation::Splice { head, other, tail } => {
                let other = &frames[other % frames.len()];
                frame.truncate(head % (frame.len() + 1));
                frame.extend_from_slice(&other[tail % (other.len() + 1)..]);
            }
        }
    }
    frame
}

#[test]
fn every_valid_frame_decodes_to_itself() {
    for m in every_client_msg() {
        let channel = if m.is_request() { 0 } else { 3 };
        assert_eq!(proto::decode_on::<ClientMsg>(&proto::encode_on(channel, &m).unwrap()).unwrap(), (channel, m));
    }
    for m in every_server_msg() {
        assert_eq!(proto::decode_on::<ServerMsg>(&proto::encode_on(1, &m).unwrap()).unwrap(), (1, m));
    }
}

/// Every message, and every value one level in, by its number, with an empty
/// body of each length: a mutation reaches the ones no valid frame holds only
/// by luck.
#[test]
fn a_frame_of_any_number_decodes_sanely_or_not_at_all() {
    const NUMBERS: u8 = 128;
    const INNER: u8 = 32;
    const LONGEST_BODY: usize = 12;
    for (message, first, second) in
        (0..NUMBERS).flat_map(|m| (0..INNER).flat_map(move |a| (0..INNER).map(move |b| (m, a, b))))
    {
        let mut frame = vec![0, message, first, second];
        for _ in 0..LONGEST_BODY {
            decodes_sanely::<ClientMsg>(&frame);
            decodes_sanely::<ServerMsg>(&frame);
            frame.push(0);
        }
    }
    for message in 0..NUMBERS {
        for frame in [vec![0, message], vec![0, message, 0]] {
            decodes_sanely::<ClientMsg>(&frame);
            decodes_sanely::<ServerMsg>(&frame);
        }
    }
}

proptest! {
    #[test]
    fn a_valid_frame_mutated_never_panics_and_decodes_sanely_or_not_at_all(
        which in any::<usize>(),
        how in proptest::collection::vec(mutation(), 1..4),
    ) {
        let frames = valid_frames();
        let frame = mutated(&frames, which, &how);
        decodes_sanely::<ClientMsg>(&frame);
        decodes_sanely::<ServerMsg>(&frame);
        let _ = proto::decode_greeting(&frame);
        // And through the reader, as a stream of frames.
        runtime().block_on(async {
            let (mut a, b) = tokio::io::duplex(1 << 16);
            let mut stream = u32::try_from(frame.len()).unwrap().to_be_bytes().to_vec();
            stream.extend(&frame);
            a.write_all(&stream).await.unwrap();
            drop(a);
            let mut r = proto::reader(b);
            while let Ok(Some(f)) = proto::recv_frame(&mut r).await {
                decodes_sanely::<ServerMsg>(&f);
            }
        });
    }
}

/// Which variant a client message is: a variant added to `ClientMsg` fails
/// to compile here until it is listed in [`every_client_msg`] too.
fn client_variant(m: &ClientMsg) -> usize {
    match m {
        ClientMsg::Subscribe { .. } => 0,
        ClientMsg::Create { .. } => 1,
        ClientMsg::Start { .. } => 2,
        ClientMsg::Join { .. } => 3,
        ClientMsg::Attach { .. } => 4,
        ClientMsg::Kill { .. } => 5,
        ClientMsg::KillAll { .. } => 6,
        ClientMsg::Status { .. } => 7,
        ClientMsg::LegacyHandover { .. } => 8,
        ClientMsg::Input(_) => 9,
        ClientMsg::Resize { .. } => 10,
        ClientMsg::TakeControl { .. } => 11,
        ClientMsg::ReleaseControl { .. } => 12,
        ClientMsg::GiveControl { .. } => 13,
        ClientMsg::Credit { .. } => 14,
        ClientMsg::Close => 15,
        ClientMsg::Leave { .. } => 16,
        ClientMsg::Remove { .. } => 17,
        ClientMsg::Keep { .. } => 18,
        ClientMsg::Exec { .. } => 19,
        ClientMsg::ReadFile { .. } => 20,
        ClientMsg::WriteFile { .. } => 21,
        ClientMsg::EditFile { .. } => 22,
        ClientMsg::ListFolder { .. } => 23,
        ClientMsg::Put { .. } => 24,
        ClientMsg::Data(_) => 25,
        ClientMsg::Key { .. } => 26,
        ClientMsg::Net { .. } => 27,
        ClientMsg::Trust { .. } => 28,
        ClientMsg::Untrust { .. } => 29,
        ClientMsg::TrustName { .. } => 30,
        ClientMsg::TrustAdd { .. } => 31,
        ClientMsg::Machines { .. } => 32,
        ClientMsg::MachineAdd { .. } => 33,
        ClientMsg::MachineRemove { .. } => 34,
        ClientMsg::MachineName { .. } => 35,
        ClientMsg::PairOpen { .. } => 36,
        ClientMsg::PairDial { .. } => 37,
        ClientMsg::Nearby { .. } => 38,
        ClientMsg::PairConfirm { .. } => 39,
        ClientMsg::Invite { .. } => 40,
        ClientMsg::InviteWait { .. } => 41,
        ClientMsg::Invites { .. } => 42,
        ClientMsg::InviteRemove { .. } => 43,
        ClientMsg::ConfirmJoin { .. } => 44,
        ClientMsg::LegacyHandoverInPlace { .. } => 45,
        ClientMsg::Arrange { .. } => 46,
        ClientMsg::EditPins { .. } => 47,
        ClientMsg::LeaveForGood { .. } => 48,
        ClientMsg::AttachWithHistory { .. } => 49,
        ClientMsg::Instance { .. } => 50,
        ClientMsg::MachineReached { .. } => 51,
        ClientMsg::MachineSsh { .. } => 52,
        ClientMsg::Looking { .. } => 53,
        ClientMsg::Update { .. } => 54,
        ClientMsg::LastUpdate { .. } => 55,
        ClientMsg::TurnDown { .. } => 56,
        ClientMsg::CancelAsk { .. } => 57,
        ClientMsg::AskControl { .. } => 58,
        ClientMsg::MemberRole { .. } => 59,
        ClientMsg::HandBack { .. } => 60,
        ClientMsg::SessionHistory { .. } => 61,
        ClientMsg::SessionsEnded { .. } => 62,
        ClientMsg::Seen { .. } => 63,
        ClientMsg::Run { .. } => 64,
        ClientMsg::Send { .. } => 65,
        ClientMsg::Keys { .. } => 66,
        ClientMsg::Read { .. } => 67,
        ClientMsg::Caller { .. } => 68,
        ClientMsg::MovePrivate { .. } => 69,
        ClientMsg::ReachedMachine { .. } => 70,
        ClientMsg::WatchNearby { .. } => 71,
        ClientMsg::Worktrees { .. } => 72,
        ClientMsg::RemoveWorktree { .. } => 73,
        ClientMsg::Relay(_) => 74,
        ClientMsg::ChatWatch { .. } => 75,
        ClientMsg::ChatOpen { .. } => 76,
        ClientMsg::ChatPost { .. } => 77,
        ClientMsg::ChatKeyPackages { .. } => 78,
        ClientMsg::ChatKeyPackage { .. } => 79,
        ClientMsg::ChatTaken { .. } => 80,
        ClientMsg::ChatCannotFollow { .. } => 81,
        ClientMsg::ChatDrop { .. } => 82,
        ClientMsg::ChatRead { .. } => 83,
        ClientMsg::Handover { .. } => 84,
        ClientMsg::HandoverInPlace { .. } => 85,
        ClientMsg::EndChecked { .. } => 86,
        ClientMsg::Forwarding(_)
        | ClientMsg::Ports { .. }
        | ClientMsg::OpenInApp { .. }
        | ClientMsg::WatchAppActions { .. }
        | ClientMsg::Setup { .. }
        | ClientMsg::Sandbox { .. }
        | ClientMsg::UsageId { .. }
        | ClientMsg::ForkConversation { .. }
        | ClientMsg::AgentHandover { .. }
        | ClientMsg::Browser(_)
        | ClientMsg::AppBridge(_)
        | ClientMsg::MicStart { .. }
        | ClientMsg::MicStop { .. }
        | ClientMsg::MicAudio(_)
        | ClientMsg::FileOp(_) => {
            unreachable!("major 1's alone: no legacy frame carries it")
        }
    }
}

/// As [`client_variant`], for [`every_server_msg`].
fn server_variant(m: &ServerMsg) -> usize {
    match m {
        ServerMsg::Snapshot { .. } => 0,
        ServerMsg::Created { .. } => 1,
        ServerMsg::Joined { .. } => 2,
        ServerMsg::Status { .. } => 3,
        ServerMsg::HandoverOk { .. } => 4,
        ServerMsg::Done { .. } => 5,
        ServerMsg::Error { .. } => 6,
        ServerMsg::Attached { .. } => 7,
        ServerMsg::Output(_) => 8,
        ServerMsg::Screen(_) => 9,
        ServerMsg::Presence(_) => 10,
        ServerMsg::ControlRequested { .. } => 11,
        ServerMsg::ScreenApproximate => 12,
        ServerMsg::Exited { .. } => 13,
        ServerMsg::Lost => 14,
        ServerMsg::Closed => 15,
        ServerMsg::Resumed { .. } => 16,
        ServerMsg::Event { .. } => 17,
        ServerMsg::Missed => 18,
        ServerMsg::Edited { .. } => 19,
        ServerMsg::Listing { .. } => 20,
        ServerMsg::ExecStarted { .. } => 21,
        ServerMsg::Reading { .. } => 22,
        ServerMsg::Ready { .. } => 23,
        ServerMsg::ExecOutput { .. } => 24,
        ServerMsg::Data(_) => 25,
        ServerMsg::Credit { .. } => 26,
        ServerMsg::ExecEnded(_) => 27,
        ServerMsg::ReadEnded { .. } => 28,
        ServerMsg::Written { .. } => 29,
        ServerMsg::Failed { .. } => 30,
        ServerMsg::Key { .. } => 31,
        ServerMsg::Net { .. } => 32,
        ServerMsg::Trust { .. } => 33,
        ServerMsg::Untrusted { .. } => 34,
        ServerMsg::Trusted { .. } => 35,
        ServerMsg::Machines { .. } => 36,
        ServerMsg::MachineAdded { .. } => 37,
        ServerMsg::Pairing { .. } => 38,
        ServerMsg::PairCode(_) => 39,
        ServerMsg::PairConfirmed => 40,
        ServerMsg::PairEnded(_) => 41,
        ServerMsg::PairClosed { .. } => 42,
        ServerMsg::Nearby { .. } => 43,
        ServerMsg::PairNotice { .. } => 44,
        ServerMsg::Invites { .. } => 45,
        ServerMsg::Inviting { .. } => 46,
        ServerMsg::JoinAsked { .. } => 47,
        ServerMsg::JoinEnded { .. } => 48,
        ServerMsg::InviteEnded { .. } => 49,
        ServerMsg::HandingOverInPlace { .. } => 50,
        ServerMsg::History { .. } => 51,
        ServerMsg::LastUpdate { .. } => 52,
        ServerMsg::AskEnded { .. } => 53,
        ServerMsg::AskWithdrawn { .. } => 54,
        ServerMsg::ControlMoved(_) => 55,
        ServerMsg::Notice(_) => 56,
        ServerMsg::Refused { .. } => 57,
        ServerMsg::InviteOver { .. } => 58,
        ServerMsg::AccessChanged => 59,
        ServerMsg::AgentStatus(_) => 60,
        ServerMsg::SessionHistory { .. } => 61,
        ServerMsg::SessionsEnded { .. } => 62,
        ServerMsg::HistoryAdded { .. } => 63,
        ServerMsg::Ran { .. } => 64,
        ServerMsg::Text { .. } => 65,
        ServerMsg::Caller { .. } => 66,
        ServerMsg::MovedPrivate { .. } => 67,
        ServerMsg::TakenPrivate { .. } => 68,
        ServerMsg::WatchingNearby { .. } => 69,
        ServerMsg::NearbyFound(_) => 70,
        ServerMsg::NearbyGone { .. } => 71,
        ServerMsg::NearbyEnded { .. } => 72,
        ServerMsg::Release { .. } => 73,
        ServerMsg::WorktreeList { .. } => 74,
        ServerMsg::WorktreeRemoved { .. } => 75,
        ServerMsg::HomeRelay { .. } => 76,
        ServerMsg::ChatWatching { .. } => 77,
        ServerMsg::ChatItem(_) => 78,
        ServerMsg::ChatNews(_) => 79,
        ServerMsg::ChatEnded(_) => 80,
        ServerMsg::ChatPosted { .. } => 81,
        ServerMsg::ChatKeyPackage { .. } => 82,
        ServerMsg::ChatRefused { .. } => 83,
        ServerMsg::LetInNoMore { .. } => 84,
        ServerMsg::ChatAgain(_) => 85,
        ServerMsg::DirectPaths { .. } => 86,
        ServerMsg::FilesNotRead(_)
        | ServerMsg::Forwarding(_)
        | ServerMsg::PortList { .. }
        | ServerMsg::OpenedInApp { .. }
        | ServerMsg::OpenAsked(_)
        | ServerMsg::Setup { .. }
        | ServerMsg::Sandbox { .. }
        | ServerMsg::UsageId { .. }
        | ServerMsg::InputMode(_)
        | ServerMsg::AgentHandover { .. }
        | ServerMsg::ForkCreated { .. }
        | ServerMsg::ForkUncertain { .. }
        | ServerMsg::Browser(_)
        | ServerMsg::AppBridge(_)
        | ServerMsg::MicStarted { .. }
        | ServerMsg::MicStopped { .. }
        | ServerMsg::MicRecording { .. }
        | ServerMsg::FileOp(_) => {
            unreachable!("major 1's alone: no legacy frame carries it")
        }
    }
}

/// As [`client_variant`], for the changes in [`every_change`].
fn change_variant(c: &Change) -> usize {
    match c {
        Change::SessionAdded(_) => 0,
        Change::SessionRemoved { .. } => 1,
        Change::Member { .. } => 2,
        Change::MemberLeft { .. } => 3,
        Change::Terminal { .. } => 4,
        Change::TerminalRemoved { .. } => 5,
        Change::Structure { .. } => 6,
        Change::Pins(_) => 7,
        Change::Machines => 8,
        Change::Role { .. } => 9,
        Change::Shared { .. } => 10,
        Change::TakenPrivate { .. } => 11,
        Change::Ports { .. } => unreachable!("major 1's alone: no legacy frame carries it"),
    }
}

#[test]
fn the_mutated_frames_cover_every_variant() {
    let clients: std::collections::BTreeSet<usize> = every_client_msg().iter().map(client_variant).collect();
    assert_eq!(clients.len(), 87);
    let servers: std::collections::BTreeSet<usize> = every_server_msg().iter().map(server_variant).collect();
    assert_eq!(servers.len(), 87);
    let changes: std::collections::BTreeSet<usize> = every_change().iter().map(change_variant).collect();
    assert_eq!(changes.len(), 12);
}
