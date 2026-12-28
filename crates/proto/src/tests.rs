use super::*;
use bytes::Bytes;

mod agent;
mod change;
mod files;
mod machines;
mod messages;
mod program;
mod restart;
mod shape;
mod trust;
mod utf8_bytes;

fn build() -> BuildInfo {
    BuildInfo {
        version: "0.1.0".into(),
        build: "0123456789ab".into(),
        generation: 1,
        holder_revision: 4,
        state_format: 5,
    }
}

pub(crate) fn terminal(id: u64, number: u32) -> TerminalInfo {
    TerminalInfo {
        id,
        number,
        name: None,
        command: "shell".into(),
        folder: Some("/src/api".into()),
        title: Some("vim".into()),
        cols: 80,
        rows: 24,
        state: TerminalState::Running,
        approximate: false,
        cap_hit: false,
        keep: true,
        program: Some(Program { name: "vim".into(), script: None }),
        started_by: Some(a_person("alice", true)),
        agent: Some(AgentInfo {
            state: AgentState::Blocked,
            needs: Some(AgentNeeds::Question),
            app: Some("yori-fake-agent".into()),
            title: Some("Fix the login bug".into()),
            msg: Some("Which branch?".into()),
            progress: Some(40),
            turn: 3,
            since: 61,
            seen: 2,
            asked_at: Some(2),
            moved_since_asked: true,
        }),
        parent: Some(0x9e37_79b9_7f4a_7c14),
        conversation: Some(Conversation { program: "claude-code".into(), id: "6f1c2a9e".into() }),
        ports: Vec::new(),
        mic_ready: false,
    }
}

fn session() -> SessionInfo {
    SessionInfo {
        id: 7,
        name: "api".into(),
        members: vec![MemberInfo {
            id: 3,
            name: "kai".into(),
            fingerprint: Some(Fingerprint([0x4f, 0x2c, 0x91, 0xd0, 0x77, 0xab, 0xa9, 0x1e])),
            role: Role::Editor,
            watching: vec![0x9e37_79b9_7f4a_7c15],
            driving: vec![0x9e37_79b9_7f4a_7c15],
            you: true,
            counted_as: None,
            this_connection: false,
        }],
        terminals: vec![
            terminal(0x9e37_79b9_7f4a_7c15, 1),
            TerminalInfo {
                name: Some("tests".into()),
                command: "cargo test".into(),
                folder: None,
                title: None,
                cols: 120,
                rows: 40,
                state: TerminalState::Unreachable,
                approximate: true,
                cap_hit: true,
                program: Some(Program { name: "python3.12".into(), script: Some("agent.py".into()) }),
                ..terminal(0x9e37_79b9_7f4a_7c16, 3)
            },
        ],
        structure: structure(),
        role: Some(Role::Editor),
        shared: true,
    }
}

/// One tab: a split of both terminals.
fn structure() -> Structure {
    Structure {
        tabs: vec![Tab {
            id: 11,
            parts: vec![
                Part::Split { id: 12, axis: Axis::Right, ratio: 4000 },
                Part::Pane { id: 13, terminal: 0x9e37_79b9_7f4a_7c15 },
                Part::Pane { id: 14, terminal: 0x9e37_79b9_7f4a_7c16 },
            ],
        }],
        read_only: None,
        kept_unseen: 0,
    }
}

fn pins() -> Pins {
    let pin = |id, path: &str| Pin { id, path: path.into() };
    Pins {
        pinned: vec![
            Pinned::Pin(pin(21, "/src/api")),
            Pinned::Group { id: 22, name: "Client work".into(), pins: vec![pin(23, "/a"), pin(24, "/b")] },
        ],
        read_only: Some("structure.state is a later release's".into()),
        kept_unseen: 0,
    }
}

/// Every kind of change, and every terminal state.
fn every_change() -> Vec<Change> {
    let mut changes = vec![
        Change::SessionAdded(session()),
        Change::SessionRemoved { session: 7 },
        Change::Member { session: 7, member: session().members[0].clone() },
        Change::MemberLeft { session: 7, member: 3 },
        Change::TerminalRemoved { session: 7, terminal: 0x9e37_79b9_7f4a_7c15, by: None },
        Change::Structure { session: 7, structure: structure() },
        Change::Structure { session: 7, structure: Structure::default() },
        Change::Pins(pins()),
        Change::Pins(Pins::default()),
        Change::Machines,
        Change::Role { session: 7, role: Role::Viewer },
        Change::Shared { session: 7, shared: true },
        Change::Shared { session: 7, shared: false },
        Change::TakenPrivate { session: 7, terminal: 5, by: a_person("alice", false), to: None },
        Change::TakenPrivate { session: 7, terminal: 5, by: a_person("alice", true), to: Some(8) },
    ];
    for state in [
        TerminalState::Running,
        TerminalState::Exited { code: Some(2), ended_by: None },
        TerminalState::Exited { code: None, ended_by: None },
        TerminalState::Unreachable,
        TerminalState::Lost,
        TerminalState::LostKept,
    ] {
        changes.push(Change::Terminal { session: 7, terminal: TerminalInfo { state, ..terminal(5, 2) } });
    }
    changes
}

fn status() -> (DaemonStatus, LimitsStatus) {
    let build = build();
    let status = DaemonStatus {
        build: crate::Build { release: build.version.clone(), build: build.build.clone(), made: crate::Made::Unsaid },
        pid: 42,
        holders: vec![HolderInfo {
            build: build.build.clone(),
            version: build.version.clone(),
            generation: 1,
            revision: 4,
            pid: Some(43),
            terminals: 2,
            current: true,
            problem: None,
        }],
        terminals: vec![TerminalStatus {
            name: "api/1".into(),
            holder: build.build.clone(),
            approximate: Some("rebuilt after a crash".into()),
            unreachable: false,
        }],
        lost: vec!["api/2".into()],
        ended: vec![EndedTerminal { name: "api/3".into(), code: Some(7) }],
        left_alone: Vec::new(),
        set_aside: Vec::new(),
    };
    let limits = LimitsStatus {
        memory: MemoryGuard::Slice { slice: "yori.slice".into(), max: 1 << 30, ram: 1 << 31 },
        holders: vec![HolderLimits { build: build.build, pid: Some(43), cap: Some(ProcessCap::Cgroup { max: 4096 }) }],
        terminals: vec![
            TerminalLimit { name: "api/1".into(), cap: Some(ProcessCap::Cgroup { max: 4096 }), hit: true },
            TerminalLimit { name: "api/2".into(), cap: None, hit: false },
        ],
    };
    (status, limits)
}

/// Every client message, with the channel it goes on.
fn every_client_msg() -> Vec<(u16, ClientMsg)> {
    vec![
        (0, ClientMsg::Subscribe { id: 1, session: None, after: None }),
        (
            0,
            ClientMsg::Subscribe {
                id: 13,
                session: Some("api".into()),
                after: Some(Resume { epoch: u64::MAX, seq: 9 }),
            },
        ),
        (
            0,
            ClientMsg::Create {
                id: 2,
                name: None,
                command: None,
                cwd: Some("/src/api".into()),
                cols: 80,
                rows: 24,
                keep: None,
                conversation: None,
            },
        ),
        (
            0,
            ClientMsg::Start {
                id: 3,
                session: "api".into(),
                name: Some("tests".into()),
                command: Some(vec!["cargo".into(), "test".into()]),
                cwd: None,
                cols: 120,
                rows: 40,
                keep: Some(false),
                conversation: Some(Conversation { program: "an-agent".into(), id: "c-1".into() }),
            },
        ),
        (0, ClientMsg::Join { id: 4, session: "api".into() }),
        (0, ClientMsg::Leave { id: 13, session: "#0123456789abcdef".into() }),
        (0, ClientMsg::Attach { id: 5, terminal: "api/tests".into(), cols: 80, rows: 24 }),
        (0, ClientMsg::Kill { id: 6, terminal: "api/1".into() }),
        (0, ClientMsg::KillAll { id: 7, session: "api".into() }),
        (0, ClientMsg::Status { id: 8 }),
        (0, ClientMsg::LegacyHandover { id: u64::MAX, successor: build(), force: true, check: false }),
        (1, ClientMsg::Input(Bytes::from_static(b"ls\r"))),
        (2, ClientMsg::Resize { id: 9, cols: 100, rows: 30 }),
        (3, ClientMsg::TakeControl { id: 10 }),
        (4, ClientMsg::ReleaseControl { id: 11 }),
        (5, ClientMsg::GiveControl { id: 12, to: 3 }),
        (6, ClientMsg::Credit { bytes: CHANNEL_CREDIT }),
        (MAX_CHANNELS, ClientMsg::Close),
        (0, ClientMsg::Remove { id: 21, terminal: "api/2".into() }),
        (0, ClientMsg::Keep { id: 22, terminal: "api/1".into(), keep: true }),
        (
            0,
            ClientMsg::Exec {
                id: 14,
                argv: vec!["cargo".into(), "test".into()],
                cwd: Some("src/api".into()),
                env: vec![("RUST_LOG".into(), "debug".into())],
                stdin: Some(Bytes::from_static(b"y\n")),
                timeout: Some(MAX_EXEC_TIMEOUT),
            },
        ),
        (0, ClientMsg::Exec { id: 15, argv: vec!["ls".into()], cwd: None, env: vec![], stdin: None, timeout: None }),
        (0, ClientMsg::ReadFile { id: 16, path: "/src/api/Cargo.toml".into() }),
        (0, ClientMsg::WriteFile { id: 17, path: "notes.md".into(), size: 3, unchanged: Some(stamp()) }),
        (
            0,
            ClientMsg::EditFile {
                id: 18,
                path: "/src/api/main.rs".into(),
                edits: vec![Replace { old: "a".into(), new: "b".into() }],
                unchanged: None,
            },
        ),
        (0, ClientMsg::ListFolder { id: 19, path: "".into() }),
        (0, ClientMsg::Put { id: 20, terminal: "api/1".into(), name: "shot.png".into(), size: MAX_PUT }),
        (0, ClientMsg::Key { id: 23, new: true }),
        (0, ClientMsg::Net { id: 24 }),
        (0, ClientMsg::Trust { id: 25 }),
        (0, ClientMsg::Untrust { id: 26, who: "4f2c91d0".into(), session: Some("pair".into()), check: true }),
        (0, ClientMsg::TrustName { id: 27, who: "kai".into(), name: "kai-laptop".into() }),
        (0, ClientMsg::TrustAdd { id: 28, key: [7; 32], name: "studio".into() }),
        (7, ClientMsg::Data(Bytes::from_static(b"\x89PNG"))),
        (0, ClientMsg::Arrange { id: 40, session: "api".into(), edit: Arrange::Begin { tabs: structure().tabs } }),
        (
            0,
            ClientMsg::Arrange {
                id: 41,
                session: "#0000000000000007".into(),
                edit: Arrange::AddTab { tab: 1, pane: 2, terminal: 3, before: Some(11) },
            },
        ),
        (0, ClientMsg::Arrange { id: 42, session: "api".into(), edit: Arrange::CloseTab { tab: 11 } }),
        (0, ClientMsg::Arrange { id: 43, session: "api".into(), edit: Arrange::MoveTab { tab: 11, before: None } }),
        (
            0,
            ClientMsg::Arrange {
                id: 44,
                session: "api".into(),
                edit: Arrange::Split { pane: 13, axis: Axis::Down, split: 5, new: 6, terminal: 7 },
            },
        ),
        (0, ClientMsg::Arrange { id: 45, session: "api".into(), edit: Arrange::ClosePane { pane: 13 } }),
        (0, ClientMsg::Arrange { id: 46, session: "api".into(), edit: Arrange::SetRatio { split: 12, ratio: 1 } }),
        (0, ClientMsg::Arrange { id: 47, session: "api".into(), edit: Arrange::Show { pane: 14, terminal: 9 } }),
        (0, ClientMsg::EditPins { id: 48, edit: PinEdit::Pin { pin: 1, path: "src/api".into(), before: None } }),
        (0, ClientMsg::EditPins { id: 49, edit: PinEdit::Unpin { item: 22 } }),
        (0, ClientMsg::EditPins { id: 50, edit: PinEdit::Group { pin: 21, onto: 23, group: 2 } }),
        (0, ClientMsg::EditPins { id: 51, edit: PinEdit::Ungroup { pin: 23, before: Some(21) } }),
        (0, ClientMsg::EditPins { id: 52, edit: PinEdit::Rename { group: 22, name: "Ops".into() } }),
        (0, ClientMsg::EditPins { id: 53, edit: PinEdit::Move { item: 24, before: Some(23) } }),
        (0, ClientMsg::LeaveForGood { id: 54, session: "pair".into() }),
        (0, ClientMsg::AttachWithHistory { id: 55, terminal: "api/1".into(), cols: 80, rows: 24, lines: 10_000 }),
        (0, ClientMsg::Instance { id: u128::MAX - 7 }),
        (
            0,
            ClientMsg::MachineReached {
                id: 56,
                key: [7; 32],
                refused: Some("this machine doesn't trust your key 4f2c…a91e".into()),
            },
        ),
        (0, ClientMsg::MachineReached { id: 57, key: [7; 32], refused: None }),
        (
            0,
            ClientMsg::MachineSsh {
                id: 58,
                who: "build".into(),
                ssh: Some(SshAddress { address: "alice@build".into(), port: Some(2222) }),
            },
        ),
        (0, ClientMsg::MachineSsh { id: 59, who: "build".into(), ssh: None }),
        (2, ClientMsg::Looking { looking: true }),
        (2, ClientMsg::Looking { looking: false }),
        (2, ClientMsg::TurnDown { id: 60, by: 4 }),
        (2, ClientMsg::CancelAsk { id: 61 }),
        (2, ClientMsg::AskControl { id: 62 }),
        (0, ClientMsg::MemberRole { id: 63, who: "kai".into(), session: "api".into(), role: Role::Viewer }),
        (0, ClientMsg::MemberRole { id: 64, who: "4f2c91d0".into(), session: "#9".into(), role: Role::Editor }),
        (2, ClientMsg::HandBack { id: 65 }),
        (0, ClientMsg::SessionHistory { id: 66, session: "api".into(), before: None, limit: 200 }),
        (0, ClientMsg::SessionHistory { id: 67, session: "#9".into(), before: Some(u64::MAX), limit: u32::MAX }),
        (0, ClientMsg::SessionsEnded { id: 68 }),
        (
            0,
            ClientMsg::Run {
                id: 66,
                name: Some("tests".into()),
                command: vec!["cargo".into(), "test".into()],
                cwd: Some("/src/api".into()),
                outlive: false,
            },
        ),
        (0, ClientMsg::Run { id: 67, name: None, command: vec!["sh".into()], cwd: None, outlive: true }),
        (0, ClientMsg::Send { id: 68, terminal: "api/2".into(), text: "fix the login bug".into(), enter: true }),
        (0, ClientMsg::Send { id: 69, terminal: "api/2".into(), text: String::new(), enter: false }),
        (
            0,
            ClientMsg::Keys {
                id: 70,
                terminal: "api/2".into(),
                keys: vec![
                    KeyPress { key: NamedKey::Char('c'), ctrl: true, alt: false, shift: false },
                    KeyPress { key: NamedKey::Enter, ctrl: false, alt: false, shift: false },
                    KeyPress { key: NamedKey::F(12), ctrl: false, alt: true, shift: true },
                ],
            },
        ),
        (0, ClientMsg::Read { id: 71, terminal: "api/2".into(), history: 50 }),
        (0, ClientMsg::Caller { id: 72 }),
        (0, ClientMsg::MovePrivate { id: 73, terminal: "api/3".into() }),
        (0, ClientMsg::ReachedMachine { id: 74, key: [7; 32], kind: ReachKind::GotIn }),
        (0, ClientMsg::ReachedMachine { id: 75, key: [7; 32], kind: ReachKind::Answering }),
        (0, ClientMsg::ReachedMachine { id: 76, key: [7; 32], kind: ReachKind::Ended }),
        (0, ClientMsg::WatchNearby { id: 77 }),
        (0, ClientMsg::Worktrees { id: 78 }),
        (0, ClientMsg::RemoveWorktree { id: 79, path: "/src/api-links".into(), force: true, delete_branch: false }),
    ]
    .into_iter()
    .chain(chat::tests::every_request().into_iter().map(|ask| (0, ask)))
    .collect()
}

fn fp() -> Fingerprint {
    Fingerprint([0x4f, 0x2c, 0x91, 0xd0, 0x77, 0xab, 0xa9, 0x1e])
}

fn member_session() -> MemberSession {
    MemberSession { session: 7, name: Some("pair".into()), role: Role::Editor }
}

fn device() -> TrustedDevice {
    TrustedDevice {
        name: "laptop".into(),
        fingerprint: fp(),
        key: [3; 32],
        added: Added::Pair,
        since: 1_730_800_000,
        last_seen: Some(u64::MAX),
    }
}

/// A machine this home dials, last reached `seen_ago` seconds ago.
fn a_machine(seen_ago: Option<u64>) -> MachineInfo {
    MachineInfo {
        name: "build".into(),
        fingerprint: fp(),
        key: [5; 32],
        addresses: vec!["build:4710".into()],
        gives: Gives::Owner,
        since: 9,
        refused: None,
        ssh: None,
        seen_ago,
        relay: None,
        let_in: vec![],
    }
}

fn trusted_member() -> TrustedMember {
    TrustedMember { name: "kai".into(), fingerprint: fp(), key: [4; 32], since: 0, sessions: vec![member_session()] }
}

fn stamp() -> Stamp {
    Stamp {
        size: 120,
        modified: Modified { secs: 1_730_800_000, nanos: 123 },
        inode: 4242,
        changed: Modified { secs: 1_730_800_000, nanos: 456 },
    }
}

fn file() -> FileInfo {
    let s = stamp();
    FileInfo {
        path: "/src/api/notes.md".into(),
        size: 120,
        modified: s.modified,
        mode: 0o644,
        inode: s.inode,
        changed: s.changed,
    }
}

fn a_person(name: &str, you: bool) -> Person {
    Person { name: name.into(), fingerprint: Some(fp()), you, this_device: false }
}

/// A history entry of every kind.
fn every_history_entry() -> Vec<HistoryEntry> {
    let kai = || a_person("kai", false);
    let here = || Person { name: "alice".into(), fingerprint: None, you: true, this_device: false };
    let moved = ControlMove { from: Some(here()), to: Some(kai()), how: ControlHow::Handed { by: here() } };
    let what = vec![
        Happened::Dropped { entries: 1000 },
        Happened::Joined { who: kai(), role: Role::Editor, invite: Some(9) },
        Happened::Left { who: kai() },
        Happened::Role { who: kai(), was: Some(Role::Editor), now: Some(Role::Viewer), by: Some(here()) },
        Happened::Role { who: kai(), was: Some(Role::Viewer), now: None, by: None },
        Happened::InviteMade { invite: 9, by: here(), role: Role::Editor, seconds: 600 },
        Happened::InviteUsed { invite: 9, by: kai(), role: Role::Editor },
        Happened::InviteEnded { invite: 10, how: InviteEnd::Revoked, by: Some(here()) },
        Happened::InviteEnded { invite: 11, how: InviteEnd::Expired, by: None },
        Happened::Control { terminal: 0x9e37_79b9_7f4a_7c15, address: "api/1".into(), moved },
        Happened::TerminalStarted {
            terminal: 5,
            address: "api/2".into(),
            by: Some(here()),
            command: "zsh".into(),
            conversation: None,
            folder: None,
        },
        Happened::TerminalStarted {
            terminal: 6,
            address: "api/3".into(),
            by: None,
            command: String::new(),
            conversation: None,
            folder: None,
        },
        Happened::TerminalStarted {
            terminal: 8,
            address: "api/5".into(),
            by: Some(here()),
            command: "an-agent".into(),
            conversation: Some(Conversation { program: "an-agent".into(), id: "c-1".into() }),
            folder: Some("/src/api/web".into()),
        },
        Happened::TerminalEnded { terminal: 5, address: "api/2".into(), code: Some(0), by: None },
        Happened::TerminalEnded { terminal: 5, address: "api/2".into(), code: None, by: None },
        Happened::TerminalLost { terminal: 6, address: "api/3".into() },
        Happened::TerminalRemoved { terminal: 5, address: "api/2".into(), by: Some(kai()) },
        Happened::TerminalRemoved { terminal: 6, address: "api/3".into(), by: None },
        Happened::TerminalKept { terminal: 7, address: "api/4".into(), keep: true, by: here() },
        Happened::SessionEnded,
    ];
    what.into_iter()
        .zip(1001..)
        .map(|(what, number)| HistoryEntry { number, at: 1_730_800_000_000 + number, what })
        .collect()
}

fn an_invite() -> InviteInfo {
    InviteInfo {
        id: 9,
        session: 7,
        session_name: Some("api".into()),
        role: Role::Editor,
        expires: 1_730_800_600,
        uses: 1,
        failures: 0,
        waiting: true,
        expires_in: Some(599),
        anywhere: None,
    }
}

/// Every daemon message, with the channel it goes on.
fn every_server_msg() -> Vec<(u16, ServerMsg)> {
    let (status, limits) = status();
    let mut all = vec![
        (0, ServerMsg::Snapshot { id: Some(1), epoch: 0x5eed, seq: 42, sessions: vec![session()], pins: None }),
        (0, ServerMsg::Snapshot { id: None, epoch: u64::MAX, seq: 0, sessions: vec![], pins: Some(pins()) }),
        (0, ServerMsg::Resumed { id: 13, seq: 43 }),
        (0, ServerMsg::Missed),
        (0, ServerMsg::Created { id: 2, terminal: "api/3".into() }),
        (0, ServerMsg::Joined { id: 4, session: session() }),
        (0, ServerMsg::Status { id: 8, status, limits }),
        (0, ServerMsg::HandoverOk { id: u64::MAX, terminals: 7 }),
        (0, ServerMsg::Done { id: 6 }),
        (0, ServerMsg::Error { id: Some(7), message: "no session called \"x\"".into() }),
        (1, ServerMsg::Error { id: None, message: "api/1 is unreachable".into() }),
        (
            1,
            ServerMsg::Attached {
                id: 5,
                terminal: "api/3".into(),
                cols: 120,
                rows: 40,
                screen: Bytes::from_static(b"$ "),
                terminal_id: Some(0x9e37_79b9_7f4a_7c15),
            },
        ),
        (
            1,
            ServerMsg::Attached {
                id: 6,
                terminal: "api/4".into(),
                cols: 1,
                rows: 1,
                screen: Bytes::new(),
                terminal_id: None,
            },
        ),
        (1, ServerMsg::Output(Bytes::from_static(b"hello\r\n"))),
        (1, ServerMsg::History { bytes: Bytes::from_static(b"\x1b[1mbefore\x1b[0m\r\n"), last: false }),
        (1, ServerMsg::History { bytes: Bytes::new(), last: true }),
        (1, ServerMsg::Screen(Bytes::from_static(b"\x1b[H$ "))),
        (
            2,
            ServerMsg::Presence(Presence {
                members: vec![
                    Present {
                        id: 3,
                        name: "kai".into(),
                        fingerprint: Some(Fingerprint([1; 8])),
                        role: Role::Editor,
                        watching: true,
                        driving: true,
                        looking: true,
                        asking: false,
                        you: false,
                        ask_order: None,
                        mic: false,
                    },
                    Present {
                        id: 4,
                        name: "vera".into(),
                        fingerprint: None,
                        role: Role::Viewer,
                        watching: false,
                        driving: false,
                        looking: false,
                        asking: true,
                        you: true,
                        ask_order: Some(0),
                        mic: false,
                    },
                ],
                driver: Some(3),
                cols: 80,
                rows: 24,
            }),
        ),
        (2, ServerMsg::ControlRequested { by: 4 }),
        (2, ServerMsg::ScreenApproximate),
        (2, ServerMsg::Exited { code: Some(1) }),
        (3, ServerMsg::Lost),
        (MAX_CHANNELS, ServerMsg::Closed),
        (0, ServerMsg::Edited { id: 18, file: file() }),
        (
            0,
            ServerMsg::Listing {
                id: 19,
                folder: "/home/kai".into(),
                entries: vec![
                    Entry { name: ".git".into(), kind: EntryKind::Folder, size: 4096, link: false },
                    Entry { name: "notes.md".into(), kind: EntryKind::File, size: 120, link: true },
                    Entry { name: "gone".into(), kind: EntryKind::Other, size: 0, link: true },
                ],
                cut: true,
            },
        ),
        (4, ServerMsg::ExecStarted { id: 14 }),
        (4, ServerMsg::ExecOutput { stream: Stream::Stdout, bytes: Bytes::from_static(b"ok\n") }),
        (4, ServerMsg::ExecOutput { stream: Stream::Stderr, bytes: Bytes::from_static(b"warning\n") }),
        (
            4,
            ServerMsg::ExecEnded(ExecEnd {
                code: None,
                signal: Some(9),
                timed_out: true,
                stdout_cut: true,
                stderr_cut: false,
            }),
        ),
        (5, ServerMsg::Reading { id: 16, file: file() }),
        (5, ServerMsg::Data(Bytes::from_static(b"[package]"))),
        (5, ServerMsg::ReadEnded { cut: false }),
        (6, ServerMsg::Ready { id: 17 }),
        (6, ServerMsg::Credit { bytes: 67 }),
        (6, ServerMsg::Written { file: file() }),
        (7, ServerMsg::Failed { message: "notes.md changed since it was read".into(), refusal: None }),
        (0, ServerMsg::Key { id: 23, key: KeyInfo { name: "studio".into(), fingerprint: fp(), key: [9; 32] } }),
        (
            0,
            ServerMsg::Net {
                id: 24,
                net: NetStatus {
                    listening: vec!["127.0.0.1:4710".into()],
                    not_listening: None,
                    problems: vec!["config.toml: `colour` isn't a setting; ignored".into()],
                    connections: vec![NetConnection {
                        member: 0x9e37_79b9_7f4a_7c15,
                        address: "127.0.0.1:52011".into(),
                        rtt_us: 2300,
                        name: "kai".into(),
                        fingerprint: fp(),
                        owner: false,
                        sessions: vec![member_session()],
                    }],
                    direct_paths: crate::DirectPaths::OffNetworksUnreadable,
                },
            },
        ),
        (0, ServerMsg::Trust { id: 25, trust: TrustInfo { devices: vec![device()], members: vec![trusted_member()] } }),
        (
            0,
            ServerMsg::Untrusted {
                id: 26,
                untrusted: Untrusted {
                    name: "kai".into(),
                    fingerprint: fp(),
                    key: [8; 32],
                    entirely: false,
                    sessions: vec!["pair".into()],
                    disconnected: 0,
                    watching: vec!["pair/1".into()],
                    driving: vec!["pair/1".into()],
                },
            },
        ),
        (0, ServerMsg::Trusted { id: 28, device: device() }),
        (
            1,
            ServerMsg::AgentStatus(AgentStatus {
                state: Some(AgentState::Done),
                needs: None,
                app: Some("cargo".into()),
                turn: 3,
                live: true,
            }),
        ),
        (0, ServerMsg::SessionHistory { id: 29, entries: every_history_entry(), more: true }),
        (0, ServerMsg::SessionHistory { id: 30, entries: vec![], more: false }),
        (
            0,
            ServerMsg::SessionsEnded {
                id: 31,
                sessions: vec![EndedSession { id: 7, name: "api".into(), ended: 1_730_800_000_123, entries: 42 }],
            },
        ),
        (0, ServerMsg::SessionsEnded { id: 32, sessions: vec![] }),
    ];
    all.extend(every_history_entry().into_iter().map(|entry| (0, ServerMsg::HistoryAdded { session: 7, entry })));
    // How an ask ends, each way.
    let outcomes = [
        AskOutcome::Handed,
        AskOutcome::TurnedDown { by: None },
        AskOutcome::TurnedDown { by: Some(a_person("laptop", false)) },
        AskOutcome::Cancelled,
        AskOutcome::Moved { to: u64::MAX },
        AskOutcome::Unanswered,
        AskOutcome::Ended,
    ];
    all.extend(outcomes.iter().map(|outcome| (2, ServerMsg::AskEnded { outcome: outcome.clone() })));
    all.extend(outcomes.iter().map(|outcome| (2, ServerMsg::AskWithdrawn { by: 4, outcome: outcome.clone() })));
    all.push((0, ServerMsg::AccessChanged));
    // What the daemon tells, every way.
    let (kai, you) = (a_person("kai", false), a_person("laptop", true));
    let hows = [
        ControlHow::Took,
        ControlHow::Handed { by: you.clone() },
        ControlHow::HandedBack,
        ControlHow::FirstKey,
        ControlHow::Attached,
        ControlHow::Released,
        ControlHow::DriverLeft,
        ControlHow::Lowered { by: Some(you.clone()), owner: true },
        ControlHow::Lowered { by: None, owner: true },
        ControlHow::Lowered { by: None, owner: false },
        ControlHow::Ended,
        ControlHow::TakenPrivate { by: you.clone() },
    ];
    all.extend(
        hows.into_iter().map(|how| {
            (2, ServerMsg::ControlMoved(ControlMove { from: Some(kai.clone()), to: Some(you.clone()), how }))
        }),
    );
    all.push((2, ServerMsg::ControlMoved(ControlMove { from: None, to: None, how: ControlHow::Ended })));
    for notice in [
        Notice::KeysGoNowhere { driver: Some(kai.clone()) },
        Notice::KeysGoNowhere { driver: None },
        Notice::InputStopped,
        Notice::InputTakenAgain,
        Notice::InputRefusedOnce,
    ] {
        all.push((2, ServerMsg::Notice(notice)));
    }
    all.push((2, ServerMsg::Refused { id: 66, refusal: Refusal::NotNow { by: kai.clone(), seconds: 7 } }));
    // Orchestration: its answers and refusals.
    for refusal in [
        Refusal::NotFound,
        Refusal::NotAllowed,
        Refusal::DrivenBy { by: kai.clone() },
        Refusal::Busy,
        Refusal::Ended,
        Refusal::InputStopped,
        Refusal::NotInTerminal,
        Refusal::TooManyHelpers { most: MAX_HELPERS },
    ] {
        all.push((0, ServerMsg::Refused { id: 69, refusal }));
    }
    let placed = |id, address: &str| Placed { id, address: address.into() };
    all.push((0, ServerMsg::Ran { id: 70, helper: placed(9, "api/tests"), parent: placed(1, "api/1") }));
    all.push((0, ServerMsg::Caller { id: 71, caller: Some(placed(1, "api/1")) }));
    all.push((0, ServerMsg::Caller { id: 72, caller: None }));
    let text = ScreenText {
        lines: vec!["$ cargo test".into(), "ok".into()],
        history: vec!["earlier".into()],
        cursor: (0, 2),
        cols: 80,
        rows: 24,
        title: None,
        folder: Some("/src/api".into()),
        alternate: true,
        agent: terminal(1, 1).agent,
    };
    all.push((0, ServerMsg::Text { id: 73, text }));
    all.push((0, ServerMsg::MovedPrivate { id: 74, session: 8, terminal: "api-2/3".into() }));
    all.push((3, ServerMsg::TakenPrivate { by: kai.clone() }));
    // A watch of the machines nearby.
    let near = NearbyMachine {
        name: "studio".into(),
        fingerprint: Fingerprint([4; 8]),
        addresses: vec!["10.0.0.4:4710".into()],
        tag: Some(0xbeef),
    };
    all.push((4, ServerMsg::WatchingNearby { id: 90 }));
    all.push((4, ServerMsg::NearbyFound(near.clone())));
    all.push((4, ServerMsg::NearbyGone { fingerprint: near.fingerprint }));
    all.push((4, ServerMsg::NearbyEnded { why: "it stopped looking".into() }));
    all.extend(chat::tests::every_answer());
    // The newest signed release, and none known yet.
    all.push((0, ServerMsg::Release { latest: Some("0.4.18".into()) }));
    all.push((0, ServerMsg::Release { latest: None }));
    all.push((
        0,
        ServerMsg::WorktreeList {
            id: 91,
            searched_at: 1_794_190_493_000,
            cut: true,
            now: 1_794_190_500_000,
            generation: u64::MAX,
            repositories: vec![],
        },
    ));
    let kept = BranchOutcome::Kept { branch: "feat/links".into(), reason: "not fully merged".into() };
    for branch in [BranchOutcome::NotAsked, BranchOutcome::Deleted { branch: "feat/links".into() }, kept] {
        all.push((0, ServerMsg::WorktreeRemoved { id: 92, branch, generation: 1_794_190_500_000_000 }));
        all.push((0, ServerMsg::HomeRelay { relay: Err(relay::NoRelay::Unnamed) }));
    }
    let taken = Happened::TakenPrivate { terminal: 5, address: "api/3".into(), to: "api-2/3".into(), by: kai.clone() };
    all.push((0, ServerMsg::HistoryAdded { session: 7, entry: HistoryEntry { number: 9, at: 10, what: taken } }));
    for how in [
        InviteEnd::Used { by: "kai".into() },
        InviteEnd::Expired,
        InviteEnd::Revoked,
        InviteEnd::Failed,
        InviteEnd::SessionEnded,
    ] {
        all.push((11, ServerMsg::InviteOver { how }));
    }
    all.push((0, ServerMsg::Invites { id: 67, invites: vec![an_invite()] }));
    all.push((11, ServerMsg::Inviting { id: 68, invite: an_invite(), code: Some("otter-lamp-49-river".into()) }));
    all.push((0, ServerMsg::Machines { id: 74, machines: vec![a_machine(Some(172_800)), a_machine(None)] }));
    all.push((0, ServerMsg::MachineAdded { id: 75, machine: a_machine(Some(0)) }));
    all.extend(every_change().into_iter().zip(1..).map(|(change, seq)| (0, ServerMsg::Event { seq, change })));
    all
}

#[test]
fn every_new_instance_is_its_own() {
    let made: std::collections::BTreeSet<u128> = (0..64).map(|_| new_instance()).collect();
    assert_eq!(made.len(), 64, "{made:?}");
}

#[test]
fn an_id_in_an_address_reads_back_and_is_never_a_name() {
    let id = 0x00a1_b2c3_d4e5_f607;
    assert_eq!(id_address(id), "#00a1b2c3d4e5f607");
    assert_eq!(parse_id(&id_address(id)), Some(id));
    assert_eq!(parse_id(&id_address(u64::MAX)), Some(u64::MAX));
    for not_an_id in ["api", "00a1", "#", "#xyz", "#00a1b2c3d4e5f6070", "# 1"] {
        assert_eq!(parse_id(not_an_id), None, "{not_an_id}");
    }
    let s = session();
    assert_eq!(s.terminals[0].address("api"), "api/1");
    assert_eq!(s.terminals[1].address("api"), "api/tests");
    assert_eq!(s.member(3).map(|m| m.role), Some(Role::Editor));
    assert_eq!(s.driver_of(s.terminals[0].id).map(|m| m.id), Some(3));
    assert!(s.driver_of(s.terminals[1].id).is_none());
    assert_eq!(s.watching(s.terminals[0].id).count(), 1);
}

#[test]
fn roles_are_ordered_by_power() {
    assert!(!Role::Viewer.can_drive());
    assert!(Role::Editor.can_drive() && !Role::Editor.is_owner());
    assert!(Role::Owner.can_drive() && Role::Owner.is_owner());
}
