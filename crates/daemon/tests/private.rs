//! The private move through the daemon: a session's
//! Owner takes a terminal of a shared session into a new session of their
//! own, in one step. The others' channels on it are closed and their
//! subscriptions hear a terminal removed, never told who moved it or where
//! it went (silent); control of it ends; its pane
//! leaves the shared session's tabs; no history records it; and the
//! terminal runs on, the same, in its new session, after a planned restart
//! and a crash too. Every refusal changes nothing, a tab's only pane's
//! among them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Config, Daemon, Grant, Launch, state, version};
use yori_proto::{
    self as proto, Arrange, Axis, Change, ClientMsg, ControlHow, Greeting, Happened, Hello, PROTOCOL_VERSION, Part,
    Role, ServerMsg, SessionInfo, Tab,
};

const WAIT: Duration = Duration::from_secs(30);

/// A private scratch home `/tmp/yori-XXXXXX`, deleted on drop once its
/// daemons have stopped writing.
struct Scratch(PathBuf, Vec<Arc<Daemon>>);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        Scratch(PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap()), Vec::new())
    }

    async fn daemon(&mut self, build: &str) -> Arc<Daemon> {
        let config = Config::new(Some(self.0.clone()), None, version::info(build), Launch::InProcess);
        let d = Daemon::start(config).await.unwrap();
        self.1.push(d.clone());
        d
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for d in &self.1 {
            d.stop_writing();
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Client {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next_id: u64,
    /// What its subscription says: the last snapshot and every event since.
    sessions: Vec<SessionInfo>,
    changes: Vec<Change>,
    /// Everything that came on a terminal's channel, in order.
    on_channels: Vec<(u16, ServerMsg)>,
    /// The version it said hello in: what it is sent is in that shape.
    version: u32,
}

impl Client {
    async fn connect(daemon: &Arc<Daemon>, name: &str, grant: Grant, version: u32) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        Client::said_hello(ours, name, version).await
    }

    /// A device proving `key`, as the network transport hands it over.
    async fn keyed(daemon: &Arc<Daemon>, name: &str, key: &yori_net::PublicKey) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve_admitted(r, w, daemon.admit(key).unwrap()));
        Client::said_hello(ours, name, PROTOCOL_VERSION).await
    }

    /// Hello said on `ours` as `name`, in `version`.
    async fn said_hello(ours: DuplexStream, name: &str, version: u32) -> Client {
        let (r, w) = tokio::io::split(ours);
        let mut c = Client {
            rd: proto::reader(r),
            wr: proto::writer(w),
            next_id: 1,
            sessions: Vec::new(),
            changes: Vec::new(),
            on_channels: Vec::new(),
            version,
        };
        proto::send_hello(&mut c.wr, &Hello { version, name: name.into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(w)) => assert!(w.capabilities.iter().any(|c| c == "private-move"), "{w:?}"),
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    async fn owner(daemon: &Arc<Daemon>, name: &str) -> Client {
        Client::connect(daemon, name, Grant::Machine, PROTOCOL_VERSION).await
    }

    /// A member with `role` in `session`, in it (`Join`): it is shared.
    async fn member(daemon: &Arc<Daemon>, name: &str, session: &str, role: Role, version: u32) -> Client {
        let id = daemon.session_id(session).expect("no such session");
        let mut c = Client::connect(daemon, name, Grant::sessions([(id, role)]), version).await;
        let session = session.to_string();
        let joined = c.ask(|id| ClientMsg::Join { id, session }).await;
        assert!(matches!(joined, ServerMsg::Joined { .. }), "{joined:?}");
        c
    }

    /// The next message: one on channel 0 taken into its listing, any
    /// other kept with its channel.
    async fn next(&mut self) -> (u16, ServerMsg) {
        let frame = timeout(WAIT, proto::recv_frame(&mut self.rd))
            .await
            .expect("timed out waiting for the daemon")
            .unwrap()
            .expect("the daemon hung up");
        // As a client of its version reads it (protocol.md, the other side's shape).
        let (channel, msg) = proto::decode_server_on(&frame, self.version).unwrap();
        match (channel, &msg) {
            (0, ServerMsg::Snapshot { sessions, .. }) => self.sessions.clone_from(sessions),
            (0, ServerMsg::Event { change, .. }) => {
                change.apply(&mut self.sessions);
                self.changes.push(change.clone());
            }
            (0, _) => {}
            (n, m) => self.on_channels.push((n, m.clone())),
        }
        (channel, msg)
    }

    /// Ask, and wait for the answer to it (on any channel): what comes
    /// meanwhile is taken in.
    async fn ask(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        let id = self.next_id;
        self.next_id += 1;
        proto::send_on(&mut self.wr, 0, &msg(id)).await.unwrap();
        loop {
            let (_, answer) = self.next().await;
            if answer.id() == Some(id) {
                return answer;
            }
        }
    }

    async fn subscribe(&mut self) {
        let answer = self.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
        assert!(matches!(answer, ServerMsg::Snapshot { .. }), "{answer:?}");
    }

    /// A fresh snapshot: the sessions as the daemon lists them now.
    async fn fresh(&mut self) -> Vec<SessionInfo> {
        self.subscribe().await;
        self.sessions.clone()
    }

    /// A new session `name` (a folder of that name in `home`) running `cat`.
    async fn create(&mut self, home: &Path, name: &str) {
        let folder = home.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let cwd = Some(folder.display().to_string());
        let command = Some(vec!["cat".to_string()]);
        let answer = self
            .ask(|id| ClientMsg::Create {
                id,
                name: None,
                command,
                cwd,
                cols: 80,
                rows: 24,
                keep: None,
                conversation: None,
            })
            .await;
        assert!(matches!(answer, ServerMsg::Created { .. }), "{answer:?}");
    }

    async fn start_in(&mut self, session: &str) -> String {
        let command = Some(vec!["cat".to_string()]);
        let start = |id| ClientMsg::Start {
            id,
            session: session.into(),
            name: None,
            command,
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        };
        match self.ask(start).await {
            ServerMsg::Created { terminal, .. } => terminal,
            other => panic!("expected Created, got {other:?}"),
        }
    }

    /// Attach `address`: the channel it is on.
    async fn attach(&mut self, address: &str) -> u16 {
        let address = address.to_string();
        let id = self.next_id;
        self.next_id += 1;
        let attach = ClientMsg::Attach { id, terminal: address, cols: 80, rows: 24 };
        proto::send_on(&mut self.wr, 0, &attach).await.unwrap();
        loop {
            match self.next().await {
                (n, ServerMsg::Attached { id: answered, .. }) if answered == id => return n,
                (0, ServerMsg::Error { id: Some(answered), message }) if answered == id => panic!("{message}"),
                _ => {}
            }
        }
    }

    /// `MovePrivate`: the new session and the terminal's address there, or
    /// the daemon's words.
    async fn move_private(&mut self, address: &str) -> Result<(u64, String), String> {
        let terminal = address.to_string();
        match self.ask(|id| ClientMsg::MovePrivate { id, terminal }).await {
            ServerMsg::MovedPrivate { session, terminal, .. } => Ok((session, terminal)),
            ServerMsg::Error { message, .. } => Err(message),
            other => panic!("expected MovedPrivate, got {other:?}"),
        }
    }

    /// Wait until channel `n` has been sent something `done` picks.
    async fn until_on(&mut self, n: u16, done: impl Fn(&ServerMsg) -> bool) {
        while !self.on_channels.iter().any(|(c, m)| *c == n && done(m)) {
            self.next().await;
        }
    }

    /// Wait until its listing passes `done`.
    async fn until(&mut self, done: impl Fn(&Client) -> bool) {
        while !done(self) {
            self.next().await;
        }
    }

    fn session(&self, name: &str) -> Option<&SessionInfo> {
        self.sessions.iter().find(|s| s.name == name)
    }

    fn terminal(&self, session: &str, number: u32) -> u64 {
        let s = self.session(session).unwrap_or_else(|| panic!("no session {session}"));
        s.terminals.iter().find(|t| t.number == number).expect("no such terminal").id
    }

    async fn history(&mut self, session: &str) -> Vec<Happened> {
        let session = session.to_string();
        match self.ask(|id| ClientMsg::SessionHistory { id, session, before: None, limit: 200 }).await {
            ServerMsg::SessionHistory { entries, .. } => entries.into_iter().map(|e| e.what).collect(),
            other => panic!("expected SessionHistory, got {other:?}"),
        }
    }

    async fn kill_all(&mut self, session: &str) {
        let session = session.to_string();
        self.ask(|id| ClientMsg::KillAll { id, session }).await;
    }
}

/// The Owner moves `api/2`, which Kai (an Editor) drives and
/// Vera (a Viewer) watches. In one step: control ends (Kai told how), its
/// pane leaves `api`'s tabs, Kai's and Vera's channels close without a word
/// of who moved it, their subscriptions hear a terminal removed from `api`
/// and nothing of `api-2`; the Owner's hears of `api-2` first, then of it
/// leaving, and adds up to a fresh snapshot. The terminal runs on under the
/// same id, the Owner's channel on it carrying on, and no history records it.
#[tokio::test]
async fn an_owner_moves_a_terminal_of_a_shared_session_to_a_new_private_one_in_one_step() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d, "alice").await;
    alice.create(&home.0, "api").await;
    assert_eq!(alice.start_in("api").await, "api/2");
    alice.subscribe().await;
    let (one, two) = (alice.terminal("api", 1), alice.terminal("api", 2));
    let mut kai = Client::member(&d, "kai", "api", Role::Editor, PROTOCOL_VERSION).await;
    kai.subscribe().await;
    let at_kai = kai.attach("api/2").await;
    let mut vera = Client::member(&d, "vera", "api", Role::Viewer, PROTOCOL_VERSION).await;
    vera.subscribe().await;
    let at_vera = vera.attach("api/2").await;
    // Shared now, so `api` keeps a structure: its first tab
    // from Alice's device, then a split showing `api/2`.
    let tabs = vec![Tab { id: 10, parts: vec![Part::Pane { id: 11, terminal: one }] }];
    assert!(matches!(
        alice.ask(|id| ClientMsg::Arrange { id, session: "api".into(), edit: Arrange::Begin { tabs } }).await,
        ServerMsg::Done { .. }
    ));
    let split = Arrange::Split { pane: 11, axis: Axis::Right, split: 20, new: 21, terminal: two };
    assert!(matches!(
        alice.ask(|id| ClientMsg::Arrange { id, session: "api".into(), edit: split }).await,
        ServerMsg::Done { .. }
    ));
    let at_alice = alice.attach("api/2").await;
    // Kai attached it first, nobody driving: he drives it.
    alice.until(|c| c.session("api").is_some_and(|s| s.driver_of(two).is_some_and(|m| m.name == "kai"))).await;

    let (private, address) = alice.move_private("api/2").await.unwrap();
    assert_eq!(address, "api-2/2", "named after api with the first free number; the terminal keeps its number");

    // Kai, who drove it, and Vera: their channels close, and nothing on
    // them says why, how control ended or who moved it (silent).
    let names_the_move = |m: &ServerMsg| {
        matches!(m, ServerMsg::TakenPrivate { .. } | ServerMsg::Error { .. })
            || matches!(m, ServerMsg::ControlMoved(c) if matches!(&c.how, ControlHow::TakenPrivate { .. }))
    };
    kai.until_on(at_kai, |m| matches!(m, ServerMsg::Closed)).await;
    vera.until_on(at_vera, |m| matches!(m, ServerMsg::Closed)).await;
    for (member, at) in [(&kai, at_kai), (&vera, at_vera)] {
        let told: Vec<&ServerMsg> = member.on_channels.iter().filter(|(c, _)| *c == at).map(|(_, m)| m).collect();
        assert!(!told.iter().any(|m| names_the_move(m)), "{told:#?}");
    }
    // Their subscriptions: a terminal removed from `api`, nobody named.
    for member in [&mut kai, &mut vera] {
        member.until(|c| c.session("api").is_some_and(|s| s.terminals.iter().all(|t| t.id != two))).await;
        assert!(!member.changes.iter().any(|c| matches!(c, Change::TakenPrivate { .. })), "{:#?}", member.changes);
        assert!(
            member.changes.iter().any(|c| matches!(c, Change::TerminalRemoved { terminal, .. } if *terminal == two)),
            "{:#?}",
            member.changes
        );
        assert!(member.session("api-2").is_none(), "a member hears nothing of the private session");
        assert!(!member.changes.iter().any(|c| matches!(c, Change::SessionAdded(s) if s.id == private)));
    }
    // Alice: `api-2` first, with it, then it leaving `api`, to there.
    alice.until(|c| c.changes.iter().any(|c| matches!(c, Change::TakenPrivate { .. }))).await;
    let added = alice.changes.iter().position(|c| matches!(c, Change::SessionAdded(s) if s.id == private));
    let left = alice.changes.iter().position(|c| {
        matches!(c, Change::TakenPrivate { terminal, to: Some(to), by, .. } if *terminal == two && *to == private && by.you)
    });
    assert!(added.is_some() && added < left, "{:#?}", alice.changes);
    let listed = alice.session("api-2").expect("api-2 is listed");
    assert_eq!(listed.terminals.iter().map(|t| t.id).collect::<Vec<_>>(), [two], "the same terminal, by its id");
    assert!(listed.driver_of(two).is_none(), "control ended");
    assert!(listed.member(kai_id(&kai)).is_none() && listed.members.iter().all(|m| m.role == Role::Owner));
    // Its pane left `api`'s tabs in the same step; an edit naming it says so.
    alice
        .until(|c| c.session("api").is_some_and(|s| s.structure.tabs.first().is_some_and(|t| t.parts.len() == 1)))
        .await;
    let parts = &alice.session("api").unwrap().structure.tabs[0].parts;
    assert_eq!(parts, &vec![Part::Pane { id: 11, terminal: one }]);
    let close =
        alice.ask(|id| ClientMsg::Arrange { id, session: "api".into(), edit: Arrange::ClosePane { pane: 21 } }).await;
    assert!(
        matches!(&close, ServerMsg::Error { message, .. } if message == "that pane was closed: its terminal api/2 was moved to a private session"),
        "{close:?}"
    );
    let mut bob = Client::owner(&d, "bob").await;
    assert_eq!(alice.sessions, bob.fresh().await, "its events add up to a fresh snapshot");

    // The same program, uninterrupted: Alice's channel carries on, and her
    // first key takes it.
    proto::send_on(&mut alice.wr, at_alice, &ClientMsg::Input(b"after-move\r".to_vec().into())).await.unwrap();
    alice
        .until_on(at_alice, |m| matches!(m, ServerMsg::Output(b) if String::from_utf8_lossy(b).contains("after-move")))
        .await;
    let moved_after = |c: &Client, n: u16| {
        c.on_channels.iter().any(|(ch, m)| {
            *ch == n && matches!(m, ServerMsg::Output(b) if String::from_utf8_lossy(b).contains("after-move"))
        })
    };
    assert!(!moved_after(&kai, at_kai) && !moved_after(&vera, at_vera), "nothing of it after the move reaches them");

    // No history records the move, nor control ending with it.
    for session in ["api", "api-2"] {
        let history = alice.history(session).await;
        let of_the_move = |h: &Happened| {
            matches!(h, Happened::TakenPrivate { .. })
                || matches!(h, Happened::Control { moved, .. } if matches!(&moved.how, ControlHow::TakenPrivate { .. }))
        };
        assert!(!history.iter().any(of_the_move), "{history:#?}");
    }
    alice.kill_all("api").await;
    alice.kill_all("api-2").await;
}

/// Issue #258: a move dropped part-way (its device's key no longer
/// trusted while the move's records are being written) leaves everything
/// as it was before it began: the records as they were, and the new
/// session's name free, so the next move takes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_move_dropped_part_way_leaves_the_records_and_the_new_sessions_name_as_they_were() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d, "alice").await;
    alice.create(&home.0, "api").await;
    alice.start_in("api").await;
    let _kai = Client::member(&d, "kai", "api", Role::Editor, PROTOCOL_VERSION).await;
    let key = yori_net::DeviceKey::generate().unwrap().public();
    let added = alice.ask(|id| ClientMsg::TrustAdd { id, key: *key.as_bytes(), name: "laptop".into() }).await;
    assert!(matches!(added, ServerMsg::Trusted { .. }), "{added:?}");
    let mut laptop = Client::keyed(&d, "laptop", &key).await;
    let before = state::load_terminals(&home.0).unwrap().value();

    // The laptop's move, stopped as it writes the records; then its key
    // is no longer trusted, which drops the move with its connection.
    let held = LetGo(d.pause_before_writing_records());
    let terminal = "api/2".to_string();
    proto::send_on(&mut laptop.wr, 0, &ClientMsg::MovePrivate { id: 1, terminal }).await.unwrap();
    held.0.reached.notified().await;
    let untrusted = alice.ask(|id| ClientMsg::Untrust { id, who: "laptop".into(), session: None, check: false }).await;
    assert!(matches!(untrusted, ServerMsg::Untrusted { .. }), "{untrusted:?}");
    while timeout(WAIT, proto::recv_frame(&mut laptop.rd))
        .await
        .expect("the daemon is quiet")
        .is_ok_and(|f| f.is_some())
    {}

    // Its write, let go, ends before the next one starts (one at a time),
    // and the dropped move wrote its records back too: the next write is
    // held as it starts, and the file is looked at then. Alice's move only
    // begins after: the laptop's write reads the records as it writes them,
    // so a move begun while it was still under way could be in the file.
    let next = LetGo(d.pause_before_writing_records());
    drop(held);
    timeout(WAIT, next.0.reached.notified()).await.expect("the records are written again");
    assert_eq!(state::load_terminals(&home.0).unwrap().value(), before, "the records as they were");
    drop(next);
    let terminal = "api/2".to_string();
    proto::send_on(&mut alice.wr, 0, &ClientMsg::MovePrivate { id: 99, terminal }).await.unwrap();
    loop {
        match alice.next().await {
            (0, ServerMsg::MovedPrivate { id: 99, terminal, .. }) => {
                assert_eq!(terminal, "api-2/2", "the dropped move's name is free");
                break;
            }
            (0, ServerMsg::Error { id: Some(99), message }) => panic!("{message}"),
            _ => {}
        }
    }
    alice.kill_all("api").await;
    alice.kill_all("api-2").await;
}

/// A test hook's hold, let go when dropped: a test that fails while one
/// holds a write still lets its home be removed, which waits for writes.
struct LetGo(Arc<yori_daemon::test_hooks::holds::HoldEnded>);

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.let_go();
    }
}

fn kai_id(kai: &Client) -> u64 {
    kai.session("api").and_then(|s| s.members.iter().find(|m| m.you)).map(|m| m.id).expect("kai is in api")
}

/// An Editor and a Viewer are refused; so is a terminal of a
/// solo session, one that has ended, a session's only terminal, and a
/// terminal that is its tab's only pane; each
/// in the daemon's words, changing nothing: the listing and the history
/// are as they were.
#[tokio::test]
async fn only_an_owner_moves_a_running_terminal_out_of_a_shared_session_and_a_refusal_changes_nothing() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d, "alice").await;
    alice.create(&home.0, "api").await;
    alice.start_in("api").await;
    alice.create(&home.0, "solo").await;
    alice.start_in("solo").await;
    alice.create(&home.0, "one").await;
    let mut kai = Client::member(&d, "kai", "api", Role::Editor, PROTOCOL_VERSION).await;
    let mut vera = Client::member(&d, "vera", "api", Role::Viewer, PROTOCOL_VERSION).await;
    let _ana = Client::member(&d, "ana", "one", Role::Editor, PROTOCOL_VERSION).await;
    // One that has ended, in the shared session.
    assert_eq!(alice.start_in("api").await, "api/3");
    alice.subscribe().await;
    alice.ask(|id| ClientMsg::Kill { id, terminal: "api/3".into() }).await;
    alice
        .until(|c| {
            c.session("api").is_some_and(|s| {
                s.terminals.iter().any(|t| t.number == 3 && matches!(t.state, proto::TerminalState::Exited { .. }))
            })
        })
        .await;
    // `api`'s layout: `api/1` and `api/3` split in one tab, `api/2` alone
    // in a tab of its own.
    let (one, two, three) = (alice.terminal("api", 1), alice.terminal("api", 2), alice.terminal("api", 3));
    let tabs = vec![
        Tab { id: 10, parts: vec![Part::Pane { id: 11, terminal: one }] },
        Tab { id: 12, parts: vec![Part::Pane { id: 13, terminal: two }] },
    ];
    assert!(matches!(
        alice.ask(|id| ClientMsg::Arrange { id, session: "api".into(), edit: Arrange::Begin { tabs } }).await,
        ServerMsg::Done { .. }
    ));
    let split = Arrange::Split { pane: 11, axis: Axis::Right, split: 20, new: 21, terminal: three };
    assert!(matches!(
        alice.ask(|id| ClientMsg::Arrange { id, session: "api".into(), edit: split }).await,
        ServerMsg::Done { .. }
    ));
    let before = alice.fresh().await;

    let owners_only = "only an owner of api can move api/2 to a private session";
    assert_eq!(kai.move_private("api/2").await.unwrap_err(), owners_only);
    assert_eq!(vera.move_private("api/2").await.unwrap_err(), owners_only);
    assert_eq!(alice.move_private("solo/2").await.unwrap_err(), "solo isn't shared: solo/2 is private already");
    assert_eq!(
        alice.move_private("api/3").await.unwrap_err(),
        "api/3 has ended: only a running terminal moves to a private session"
    );
    assert_eq!(alice.move_private("one").await.unwrap_err(), "one/1 is the only terminal of one: it can't leave it");
    // A tab's only pane never leaves a shared session, though the session
    // has other tabs.
    assert_eq!(alice.move_private("api/2").await.unwrap_err(), "api/2 is its tab's only pane: it can't leave api");
    assert_eq!(alice.move_private("api/9").await.unwrap_err(), "no terminal \"api/9\": api has api/1, api/2, api/3");

    assert_eq!(alice.fresh().await, before, "nothing changed");
    for session in ["api", "solo", "one"] {
        let history = alice.history(session).await;
        assert!(!history.iter().any(|h| matches!(h, Happened::TakenPrivate { .. })), "{history:#?}");
    }
    assert!(d.session_id("api-2").is_none() && d.session_id("solo-2").is_none(), "no session was made");
    for session in ["api", "solo", "one"] {
        alice.kill_all(session).await;
    }
}

/// Protocol 27 is the move's: a client of 25 watching the terminal hears it
/// leave its session as removed, as everyone who may not see it there does, and
/// its channel close, with no word of why; it is never sent what it can't read.
#[tokio::test]
async fn a_client_of_25_hears_a_terminal_taken_private_as_removed_and_no_word_of_why() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d, "alice").await;
    alice.create(&home.0, "api").await;
    alice.start_in("api").await;
    let mut kai = Client::member(&d, "kai", "api", Role::Editor, proto::ORCHESTRATE_SINCE).await;
    kai.subscribe().await;
    let two = kai.terminal("api", 2);
    let at = kai.attach("api/2").await;
    alice.move_private("api/2").await.unwrap();
    kai.until_on(at, |m| matches!(m, ServerMsg::Closed)).await;
    let told: Vec<&ServerMsg> = kai.on_channels.iter().filter(|(c, _)| *c == at).map(|(_, m)| m).collect();
    assert!(!told.iter().any(|m| matches!(m, ServerMsg::Error { .. })), "{told:#?}");
    assert!(!told.iter().any(|m| m.since() > proto::ORCHESTRATE_SINCE), "{told:#?}");
    kai.until(|c| c.session("api").is_some_and(|s| s.terminals.iter().all(|t| t.id != two))).await;
    assert!(kai.changes.iter().any(|c| matches!(c, Change::TerminalRemoved { terminal, .. } if *terminal == two)));
    assert!(!kai.changes.iter().any(|c| c.since() > proto::ORCHESTRATE_SINCE), "{:#?}", kai.changes);
    alice.kill_all("api").await;
    alice.kill_all("api-2").await;
}

/// The move is written down before it is answered: after a planned
/// restart, and after a crash (the next daemon finding only the state
/// files), the terminal is in its private session, with its id and
/// number, never back in the shared one.
#[tokio::test]
async fn a_terminal_taken_private_stays_private_after_a_restart_and_a_crash() {
    let mut home = Scratch::new();
    let old = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old, "alice").await;
    alice.create(&home.0, "api").await;
    alice.start_in("api").await;
    alice.subscribe().await;
    let two = alice.terminal("api", 2);
    let _kai = Client::member(&old, "kai", "api", Role::Editor, PROTOCOL_VERSION).await;
    let (private, _) = alice.move_private("api/2").await.unwrap();
    let where_it_is = |list: &[SessionInfo]| {
        list.iter()
            .flat_map(|s| s.terminals.iter().map(move |t| (s.id, s.name.clone(), t.id, t.number)))
            .filter(|(_, _, t, _)| *t == two)
            .collect::<Vec<_>>()
    };
    let expected = vec![(private, "api-2".to_string(), two, 2)];
    assert_eq!(where_it_is(&alice.fresh().await), expected);

    let successor = version::info("bbbbbbbbbbbb");
    let answer = alice.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(answer, ServerMsg::HandoverOk { .. }), "{answer:?}");
    drop(alice);
    let new = home.daemon("bbbbbbbbbbbb").await;
    let mut bob = Client::owner(&new, "bob").await;
    assert_eq!(where_it_is(&bob.fresh().await), expected, "after a planned restart");

    // A crash: the next daemon has only the records and the sessions file.
    let successor = version::info("cccccccccccc");
    let answer = bob.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(answer, ServerMsg::HandoverOk { .. }), "{answer:?}");
    drop(bob);
    std::fs::remove_file(state::restart_file(&home.0)).unwrap();
    let after = home.daemon("cccccccccccc").await;
    let mut carol = Client::owner(&after, "carol").await;
    assert_eq!(where_it_is(&carol.fresh().await), expected, "after a crash");
    carol.kill_all("api").await;
    carol.kill_all("api-2").await;
}
