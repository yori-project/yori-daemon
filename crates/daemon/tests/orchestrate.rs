//! Orchestration: whose authority a call has, an
//! agent's typing under one driver, reading a screen as text
//! and helpers. Real terminals, in this process's holders.
//!
//! A call from inside a terminal is made by a real process in it: this
//! test binary, started again as the terminal's program
//! ([`a_client_in_a_terminal`], ignored when run on its own), which
//! connects to the daemon's socket, asks what `YORI_TEST_ASK` says, and
//! prints each answer. The daemon finds the terminal from that process's
//! environment, never from anything it says.

use crate::support::hand_over::{hand_over, successor};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{Instant, timeout};
use yori_daemon::{Config, Daemon, Grant, Launch, version};
use yori_proto::{
    self as proto, ClientMsg, Greeting, Hello, KeyPress, NamedKey, PROTOCOL_VERSION, Refusal, Role, ServerMsg,
    SessionInfo, TerminalInfo, TerminalState,
};

/// How long anything here may take to happen: generous, for a busy
/// machine; nothing waits for it to pass.
pub(crate) const WAIT: Duration = Duration::from_secs(30);

type Rd = Box<dyn AsyncRead + Unpin + Send>;
type Wr = Box<dyn AsyncWrite + Unpin + Send>;

pub(crate) struct Client {
    rd: proto::Reader<Rd>,
    wr: proto::Writer<Wr>,
    channel: Option<u16>,
    sessions: Vec<SessionInfo>,
    /// The terminal's output, as it came.
    pub(crate) seen: String,
    /// Who drives the terminal attached, as its last `Presence` said.
    driver: Option<u64>,
    next_id: u64,
}

impl Client {
    pub(crate) async fn over(r: Rd, w: Wr, name: &str) -> Client {
        let mut c = Client {
            rd: proto::reader(r),
            wr: proto::writer(w),
            channel: None,
            sessions: vec![],
            seen: String::new(),
            driver: None,
            next_id: 100,
        };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: name.into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(_)) => {}
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    /// A connection from this process, with `grant` (no terminal of its
    /// own, as a transport in this process makes it).
    pub(crate) async fn connect(daemon: &Arc<Daemon>, name: &str, grant: Grant) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        let (r, w) = tokio::io::split(ours);
        Client::over(Box::new(r), Box::new(w), name).await
    }

    /// A connection on the daemon's socket, from this process.
    pub(crate) async fn on_socket(path: &Path) -> Client {
        let (r, w) = tokio::net::UnixStream::connect(path).await.unwrap().into_split();
        Client::over(Box::new(r), Box::new(w), "outside").await
    }

    pub(crate) async fn send(&mut self, msg: ClientMsg) {
        let channel = if msg.is_request() { 0 } else { self.channel.expect("attach a terminal first") };
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    pub(crate) async fn next(&mut self) -> ServerMsg {
        let (channel, msg) = timeout(WAIT, proto::recv_on(&mut self.rd))
            .await
            .expect("timed out waiting for the daemon")
            .unwrap()
            .expect("the daemon hung up");
        match &msg {
            ServerMsg::Attached { screen, .. } => {
                self.channel = Some(channel);
                // What it showed before, as its redraw has it.
                self.seen.push_str(&String::from_utf8_lossy(screen));
            }
            ServerMsg::Snapshot { sessions, .. } => self.sessions.clone_from(sessions),
            ServerMsg::Event { change, .. } => change.apply(&mut self.sessions),
            ServerMsg::Output(b) | ServerMsg::Screen(b) => self.seen.push_str(&String::from_utf8_lossy(b)),
            ServerMsg::Presence(p) => self.driver = p.driver,
            _ => {}
        }
        if msg.credited() > 0 {
            let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
            proto::send_on(&mut self.wr, channel, &credit).await.unwrap();
        }
        msg
    }

    /// Send request `ask` (given an id) and read on until it is answered.
    pub(crate) async fn ask(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        self.next_id += 1;
        let id = self.next_id;
        self.send(ask(id)).await;
        loop {
            let msg = self.next().await;
            if msg.id() == Some(id) {
                return msg;
            }
        }
    }

    pub(crate) async fn subscribe(&mut self) {
        self.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    }

    pub(crate) async fn create(&mut self, folder: &Path, argv: &[&str]) -> String {
        let command = Some(argv.iter().map(|a| a.to_string()).collect());
        let cwd = Some(folder.display().to_string());
        match self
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
            .await
        {
            ServerMsg::Created { terminal, .. } => terminal,
            other => panic!("not started: {other:?}"),
        }
    }

    pub(crate) async fn start(&mut self, session: &str, argv: &[&str]) -> String {
        let command = Some(argv.iter().map(|a| a.to_string()).collect());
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
            other => panic!("not started: {other:?}"),
        }
    }

    pub(crate) async fn attach(&mut self, address: &str) {
        self.seen.clear();
        self.send(ClientMsg::Attach { id: 0, terminal: address.into(), cols: 80, rows: 24 }).await;
        while !matches!(self.next().await, ServerMsg::Attached { .. }) {}
    }

    pub(crate) async fn detach(&mut self) {
        self.send(ClientMsg::Close).await;
        while !matches!(self.next().await, ServerMsg::Closed) {}
        self.channel = None;
    }

    /// Read on until the terminal attached has shown `text`.
    pub(crate) async fn sees(&mut self, text: &str) {
        let deadline = Instant::now() + WAIT;
        while !self.seen.contains(text) {
            assert!(Instant::now() < deadline, "never saw {text:?}: {:?}", self.seen);
            self.next().await;
        }
    }

    pub(crate) async fn until(&mut self, address: &str, what: &str, cond: impl Fn(&TerminalInfo) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !listed(&self.sessions, address).is_some_and(&cond) {
            assert!(Instant::now() < deadline, "{address} never {what}: {:?}", listed(&self.sessions, address));
            self.next().await;
        }
    }

    pub(crate) async fn send_text(&mut self, terminal: &str, text: &str) -> ServerMsg {
        self.ask(|id| ClientMsg::Send { id, terminal: terminal.into(), text: text.into(), enter: true }).await
    }
}

/// The terminal at `address` (`session/number` or `session/name`).
pub(crate) fn listed<'a>(sessions: &'a [SessionInfo], address: &str) -> Option<&'a TerminalInfo> {
    let (session, which) = address.split_once('/')?;
    let s = sessions.iter().find(|s| s.name == session)?;
    s.terminals.iter().find(|t| t.number.to_string() == which || t.name.as_deref() == Some(which))
}

pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new(name: &str) -> Scratch {
        // Short: a socket path has a limit.
        let dir = PathBuf::from(format!("/tmp/yori-o{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    pub(crate) fn sub(&self, name: &str) -> PathBuf {
        let dir = self.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(crate) fn socket(&self) -> PathBuf {
        self.0.join("d.sock")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A daemon serving its socket in `scratch`, as `yori daemon` does.
pub(crate) fn daemon_on_socket(scratch: &Scratch) -> Arc<Daemon> {
    let d = Daemon::new();
    let listener = Daemon::bind_unix(&scratch.socket()).unwrap();
    tokio::spawn(d.clone().serve_unix(listener));
    d
}

/// The command that runs this test binary as a client inside a terminal,
/// asking what `asks` says ([`a_client_in_a_terminal`]).
pub(crate) fn client_in_terminal(socket: &Path, asks: &str) -> Vec<String> {
    let exe = std::env::current_exe().unwrap().display().to_string();
    vec![
        "/usr/bin/env".into(),
        format!("YORI_TEST_SOCKET={}", socket.display()),
        format!("YORI_TEST_ASK={asks}"),
        exe,
        "--exact".into(),
        "orchestrate::a_client_in_a_terminal".into(),
        "--ignored".into(),
        "--nocapture".into(),
    ]
}

/// Not a test: a client run inside a terminal by the tests here. It asks
/// each of `YORI_TEST_ASK`'s `;`-separated requests on the socket
/// `YORI_TEST_SOCKET` and prints `ANSWER <n>: <answer>` for each, then
/// `ASKED ALL`, and waits for a line before it ends (so its terminal runs
/// on while the test looks).
#[tokio::test]
#[ignore = "run inside a terminal by the other tests"]
async fn a_client_in_a_terminal() {
    let (Ok(socket), Ok(asks)) = (std::env::var("YORI_TEST_SOCKET"), std::env::var("YORI_TEST_ASK")) else { return };
    let mut c = Client::on_socket(Path::new(&socket)).await;
    for (n, ask) in asks.split(';').enumerate() {
        let (what, arg) = ask.split_once(':').unwrap_or((ask, ""));
        if what == "wait" {
            // Until a line comes: the test arms what it needs first.
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            println!("ANSWER {n}: waited");
            continue;
        }
        let answer = match what {
            "caller" => c.ask(|id| ClientMsg::Caller { id }).await,
            "run" => {
                let (name, outlive) = (Some(arg.to_string()).filter(|a| !a.is_empty()), false);
                c.ask(|id| ClientMsg::Run { id, name, command: vec!["/bin/cat".into()], cwd: None, outlive }).await
            }
            "outlive" => {
                let name = Some(arg.to_string());
                c.ask(|id| ClientMsg::Run { id, name, command: vec!["/bin/cat".into()], cwd: None, outlive: true })
                    .await
            }
            "kill" => c.ask(|id| ClientMsg::Kill { id, terminal: arg.into() }).await,
            "read" => c.ask(|id| ClientMsg::Read { id, terminal: arg.into(), history: 0 }).await,
            "create" => {
                let command = Some(vec!["/bin/cat".to_string()]);
                c.ask(|id| ClientMsg::Create {
                    id,
                    name: None,
                    command,
                    cwd: None,
                    cols: 80,
                    rows: 24,
                    keep: None,
                    conversation: None,
                })
                .await
            }
            "chat" => c.ask(|id| ClientMsg::ChatWatch { id, session: arg.into() }).await,
            other => panic!("no ask {other}"),
        };
        let shown = match answer {
            ServerMsg::Error { message, .. } => format!("error {message}"),
            ServerMsg::Refused { refusal, .. } => format!("refused {refusal:?}"),
            ServerMsg::Caller { caller, .. } => format!("caller {:?}", caller.map(|c| c.address)),
            ServerMsg::Ran { helper, .. } => format!("ran {}", helper.address),
            ServerMsg::Text { .. } => "text".to_string(),
            ServerMsg::ChatWatching { .. } => "chat watched".to_string(),
            ServerMsg::ChatRefused { refusal, .. } => format!("chat refused {refusal:?}"),
            other => format!("{other:?}"),
        };
        println!("ANSWER {n}: {shown}");
    }
    println!("ASKED ALL");
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
}

/// A call from inside a terminal acts as its starter, found
/// from the calling process: the machine's owner's terminal, as the owner
/// (its caller is that terminal); a member's, as the member and nothing
/// more (their own helper, never the owner's terminal, another session or
/// a new one); a process outside every terminal here, as the owner, with
/// no caller (so `Run` is refused).
#[tokio::test]
async fn a_call_from_a_terminal_acts_as_its_starter_and_no_more() {
    let scratch = Scratch::new("who");
    let d = daemon_on_socket(&scratch);
    let socket = scratch.socket();
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.subscribe().await;
    let api = alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    alice.create(&scratch.sub("secret"), &["/bin/cat"]).await;

    // The owner's terminal: its caller is itself, and it is the owner.
    let asks = client_in_terminal(&socket, "caller;read:secret;chat:api");
    let argv: Vec<&str> = asks.iter().map(String::as_str).collect();
    let mine = alice.start("api", &argv).await;
    alice.attach(&mine).await;
    alice.sees("ASKED ALL").await;
    assert!(alice.seen.contains(&format!("ANSWER 0: caller Some({mine:?})")), "{}", alice.seen);
    assert!(alice.seen.contains("ANSWER 1: text"), "the owner reads any session: {}", alice.seen);
    // This machine's own user's terminal may use chat.
    assert!(alice.seen.contains("ANSWER 2: chat watched"), "{}", alice.seen);
    alice.detach().await;

    // Kai, an Editor of `api`: his terminal's calls are his.
    let api_id = d.session_id("api").unwrap();
    let mut kai = Client::connect(&d, "kai", Grant::sessions([(api_id, Role::Editor)])).await;
    kai.subscribe().await;
    let asks = client_in_terminal(&socket, &format!("run:k;kill:api/k;kill:{api};read:secret;create;caller;chat:api"));
    let argv: Vec<&str> = asks.iter().map(String::as_str).collect();
    let kais = kai.start("api", &argv).await;
    kai.attach(&kais).await;
    kai.sees("ASKED ALL").await;
    let seen = kai.seen.clone();
    assert!(seen.contains("ANSWER 0: ran api/k"), "his helper: {seen}");
    assert!(seen.contains("ANSWER 1: Done"), "his to end: {seen}");
    assert!(seen.contains("ANSWER 2: error editors can end only the terminals they started"), "{seen}");
    assert!(seen.contains("ANSWER 3: refused NotFound"), "another session is unknown to him: {seen}");
    assert!(seen.contains("ANSWER 4: error only an owner can start new sessions"), "{seen}");
    // His keys aren't on this machine: his terminal's calls can't use chat,
    // though he may from his own device.
    assert!(seen.contains("ANSWER 6: chat refused NotThisHome"), "{seen}");
    kai.until("api/k", "listed as Kai's helper", |t| {
        t.started_by.as_ref().is_some_and(|p| p.name == "kai") && t.parent.is_some()
    })
    .await;
    alice.until(&api, "kept running", |t| t.state == TerminalState::Running).await;
    // The session history says which terminal started the helper, for
    // whom.
    let history = |id| ClientMsg::SessionHistory { id, session: "api".into(), before: None, limit: 200 };
    let ServerMsg::SessionHistory { entries, .. } = alice.ask(history).await else { panic!("no history") };
    let helper = entries.iter().find_map(|e| match &e.what {
        proto::Happened::HelperStarted { address, parent_address, by, .. } => {
            Some((address.clone(), parent_address.clone(), by.name.clone()))
        }
        _ => None,
    });
    assert_eq!(helper, Some(("api/k".to_string(), kais.clone(), "kai".to_string())), "{entries:#?}");

    // From outside every terminal: the owner, with no caller.
    let mut outside = Client::on_socket(&socket).await;
    match outside.ask(|id| ClientMsg::Caller { id }).await {
        ServerMsg::Caller { caller: None, .. } => {}
        other => panic!("{other:?}"),
    }
    let run = |id| ClientMsg::Run { id, name: None, command: vec!["/bin/cat".into()], cwd: None, outlive: false };
    match outside.ask(run).await {
        ServerMsg::Refused { refusal: Refusal::NotInTerminal, .. } => {}
        other => panic!("{other:?}"),
    }
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
    alice.send(ClientMsg::KillAll { id: 0, session: "secret".into() }).await;
}

/// The terminal is the one whose token the calling process
/// carries in its environment, and only the daemon's own terminals' count:
/// a process outside every terminal carrying Kai's terminal's token acts as
/// Kai; one carrying a token no terminal here has is outside every one.
#[tokio::test]
async fn the_terminal_is_the_one_whose_token_the_calling_process_carries() {
    let scratch = Scratch::new("tok");
    let d = daemon_on_socket(&scratch);
    let socket = scratch.socket();
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.subscribe().await;
    let api = alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    let api_id = d.session_id("api").unwrap();
    let mut kai = Client::connect(&d, "kai", Grant::sessions([(api_id, Role::Editor)])).await;
    kai.subscribe().await;
    let kais = kai.start("api", &["/bin/sh", "-c", "echo token=$YORI_TERMINAL_TOKEN.; exec cat"]).await;
    kai.attach(&kais).await;
    kai.sees("token=").await;
    let deadline = Instant::now() + WAIT;
    let token = loop {
        let after = kai.seen.split("token=").nth(1).unwrap_or_default();
        if let Some((token, _)) = after.split_once('.') {
            break token.to_string();
        }
        assert!(Instant::now() < deadline, "no token: {}", kai.seen);
        kai.next().await;
    };
    assert_eq!(token.len(), 32, "{}", kai.seen);

    let (socket, ask) = (socket.clone(), format!("caller;kill:{api};chat:api"));
    let run_as = move |token: &str| {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "orchestrate::a_client_in_a_terminal", "--ignored", "--nocapture"]);
        child.env("YORI_TEST_SOCKET", &socket).env("YORI_TEST_ASK", &ask);
        child.env("YORI_TERMINAL_TOKEN", token).stdin(std::process::Stdio::null());
        child.output().unwrap()
    };
    let as_kai = tokio::task::spawn_blocking({
        let run = run_as.clone();
        let token = token.clone();
        move || run(&token)
    })
    .await
    .unwrap();
    let said = String::from_utf8_lossy(&as_kai.stdout);
    assert!(said.contains(&format!("ANSWER 0: caller Some({kais:?})")), "{said}");
    assert!(said.contains("ANSWER 1: error editors can end only"), "Kai's authority: {said}");

    // Its program ended, still listed: a process of it left over is
    // still Kai's, never the owner.
    kai.ask(|id| ClientMsg::Kill { id, terminal: kais.clone() }).await;
    kai.until(&kais, "ended", |t| matches!(t.state, TerminalState::Exited { .. })).await;
    let after = tokio::task::spawn_blocking({
        let run = run_as.clone();
        let token = token.clone();
        move || run(&token)
    })
    .await
    .unwrap();
    let said = String::from_utf8_lossy(&after.stdout);
    assert!(said.contains("ANSWER 1: error editors can end only"), "still Kai's: {said}");
    assert!(said.contains("ANSWER 2: chat refused NotThisHome"), "{said}");

    // Removed since: a process left over from it is still a call from
    // inside a terminal of Kai's, though no terminal is listed for it, so
    // it never acts as Kai's own device in chat.
    let removed = alice.ask(|id| ClientMsg::Remove { id, terminal: kais.clone() }).await;
    assert!(matches!(removed, ServerMsg::Done { .. }), "{removed:?}");
    let left_over = tokio::task::spawn_blocking({
        let run = run_as.clone();
        let token = token.clone();
        move || run(&token)
    })
    .await
    .unwrap();
    let said = String::from_utf8_lossy(&left_over.stdout);
    assert!(said.contains("ANSWER 0: caller None"), "its terminal is gone: {said}");
    assert!(said.contains("ANSWER 2: chat refused NotThisHome"), "{said}");

    // Fresh, never a fixed one: another test's daemon ends every process
    // carrying a token its records name once their holder is gone.
    let nobodys = yori_daemon::holder::sweep::new_token().unwrap();
    let as_nobody = tokio::task::spawn_blocking(move || run_as(&nobodys)).await.unwrap();
    let said = String::from_utf8_lossy(&as_nobody.stdout);
    assert!(said.contains("ANSWER 0: caller None"), "{said}");
    assert!(said.contains("ANSWER 1: Done"), "outside every terminal: the owner: {said}");
    assert!(said.contains("ANSWER 2: chat watched"), "{said}");
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
}

/// A helper is listed with its parent and its parent's
/// starter, ends with its parent's program unless it outlives it, and a
/// parent's running helpers are bounded.
#[tokio::test]
async fn helpers_end_with_their_parent_unless_they_outlive_it_and_are_bounded() {
    let scratch = Scratch::new("help");
    let d = daemon_on_socket(&scratch);
    let socket = scratch.socket();
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.subscribe().await;
    alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    // Its program asks for two helpers, one to outlive it, then for more
    // past the bound; each answer is shown, then it waits for a line.
    let mut asks = vec!["run:a".to_string(), "outlive:o".to_string()];
    asks.extend((0..proto::MAX_HELPERS).map(|n| format!("run:x{n}")));
    let argv = client_in_terminal(&socket, &asks.join(";"));
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let parent = alice.start("api", &argv).await;
    alice.attach(&parent).await;
    alice.sees("ASKED ALL").await;
    // Its own two and thirty more: the 32 a parent may have running.
    let last = asks.len() - 1;
    assert!(alice.seen.contains(&format!("ANSWER {last}: refused TooManyHelpers {{ most: 32 }}")), "{}", alice.seen);
    assert!(alice.seen.contains(&format!("ANSWER {}: ran api/x29", last - 2)), "{}", alice.seen);
    let parent_id = listed(&alice.sessions, &parent).unwrap().id;
    alice.until("api/a", "listed as a helper", |t| t.parent == Some(parent_id)).await;
    alice.until("api/o", "listed as a helper", |t| t.parent == Some(parent_id)).await;
    let starter = listed(&alice.sessions, "api/a").and_then(|t| t.started_by.clone());
    assert_eq!(starter.map(|p| p.name), Some("alice".into()));
    // Its program ends: its helpers end, but the one that outlives it.
    alice.send(ClientMsg::Input(b"\r".to_vec().into())).await;
    alice.until(&parent, "ended", |t| matches!(t.state, TerminalState::Exited { .. })).await;
    alice.until("api/a", "ended with its parent", |t| matches!(t.state, TerminalState::Exited { .. })).await;
    alice.until("api/x0", "ended with its parent", |t| matches!(t.state, TerminalState::Exited { .. })).await;
    alice.until("api/o", "ran on", |t| t.state == TerminalState::Running).await;
    // Removing the parent removes its exited helpers with it.
    alice.ask(|id| ClientMsg::Remove { id, terminal: parent.clone() }).await;
    let deadline = Instant::now() + WAIT;
    while listed(&alice.sessions, "api/a").is_some() || listed(&alice.sessions, "api/x0").is_some() {
        assert!(Instant::now() < deadline, "its exited helpers weren't removed with it");
        alice.next().await;
    }
    assert!(listed(&alice.sessions, "api/o").is_some_and(|t| t.state == TerminalState::Running));
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
}

/// D26: an agent's send never takes control; with
/// nobody driving it is delivered and nobody drives after; refused while
/// another person drives (saying who), for a Viewer, and for a terminal of
/// a session the caller can't see; delivered only once nobody has typed
/// for a second; pasted bracketed when the program asked, keys in its
/// modes. A Viewer may read the screen, which changes nothing of
/// presence.
#[tokio::test]
async fn an_agent_types_only_as_its_person_may_and_never_takes_control() {
    let scratch = Scratch::new("type");
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.subscribe().await;
    let t = alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    alice.create(&scratch.sub("secret"), &["/bin/cat"]).await;
    let api = d.session_id("api").unwrap();
    let mut kai = Client::connect(&d, "kai", Grant::sessions([(api, Role::Editor)])).await;
    let mut mia = Client::connect(&d, "mia", Grant::sessions([(api, Role::Viewer)])).await;

    // Alice drives: Kai's send is refused, nothing typed.
    alice.attach(&t).await;
    alice.send(ClientMsg::Input(b"x".to_vec().into())).await;
    alice.sees("x").await;
    match kai.send_text(&t, "nope").await {
        ServerMsg::Refused { refusal: Refusal::DrivenBy { by }, .. } => {
            assert_eq!((by.name, by.you), ("alice".into(), false))
        }
        other => panic!("{other:?}"),
    }
    // A Viewer may not; another session is unknown to Kai.
    match mia.send_text(&t, "nope").await {
        ServerMsg::Refused { refusal: Refusal::NotAllowed, .. } => {}
        other => panic!("{other:?}"),
    }
    match kai.send_text("secret", "nope").await {
        ServerMsg::Refused { refusal: Refusal::NotFound, .. } => {}
        other => panic!("{other:?}"),
    }
    // Alice's own agent (her person) types as she does, once she has paused.
    let typed = Instant::now();
    alice.send(ClientMsg::Input(b"y".to_vec().into())).await;
    let mut hers = Client::connect(&d, "alice-agent", Grant::Machine).await;
    match hers.send_text(&t, "mine").await {
        ServerMsg::Done { .. } => {}
        other => panic!("{other:?}"),
    }
    assert!(typed.elapsed() >= proto::QUIET - Duration::from_millis(50), "waited {:?}", typed.elapsed());
    alice.sees("xymine").await;
    // Again within the minute: counted on the same entry.
    match hers.send_text(&t, "again").await {
        ServerMsg::Done { .. } => {}
        other => panic!("{other:?}"),
    }
    alice.sees("again").await;
    // The session history says who typed into it, never what.
    let history = |id| ClientMsg::SessionHistory { id, session: "api".into(), before: None, limit: 200 };
    let ServerMsg::SessionHistory { entries, .. } = alice.ask(history).await else { panic!("no history") };
    let typed: Vec<String> = entries
        .iter()
        .filter_map(|e| match &e.what {
            proto::Happened::TypedInto { address, by, from, times, .. } => {
                Some(format!("{} {address} {from:?} {times}", by.name))
            }
            _ => None,
        })
        .collect();
    assert_eq!(typed, [format!("alice-agent {t} None 2")]);
    assert!(!format!("{entries:?}").contains("mine"), "never what was typed");

    // Nobody drives: Kai's send is delivered, and nobody drives after.
    alice.detach().await;
    match kai.send_text(&t, "free").await {
        ServerMsg::Done { .. } => {}
        other => panic!("{other:?}"),
    }
    mia.attach(&t).await;
    mia.sees("free").await;
    assert_eq!(mia.driver, None, "nobody drives: the agent took nothing");
    mia.detach().await;

    // A Viewer reads, unattached; the screen as text.
    let mut noa = Client::connect(&d, "noa", Grant::sessions([(api, Role::Viewer)])).await;
    match noa.ask(|id| ClientMsg::Read { id, terminal: t.clone(), history: 0 }).await {
        ServerMsg::Text { text, .. } => assert!(text.lines.iter().any(|l| l.contains("free")), "{text:?}"),
        other => panic!("{other:?}"),
    }
    alice.subscribe().await;
    let members: Vec<String> = alice.sessions.iter().flat_map(|s| &s.members).map(|m| m.name.clone()).collect();
    assert!(!members.contains(&"noa".to_string()), "reading joins nobody to the session: {members:?}");

    // Bracketed paste and keys in the program's modes.
    let modes =
        alice.start("api", &["/bin/sh", "-c", "stty -echo; printf '\\033[?2004h\\033[?1hready\\n'; exec cat -v"]).await;
    alice.attach(&modes).await;
    alice.sees("ready").await;
    alice.detach().await;
    match kai.send_text(&modes, "pasted").await {
        ServerMsg::Done { .. } => {}
        other => panic!("{other:?}"),
    }
    let up = KeyPress { key: NamedKey::Up, ctrl: false, alt: false, shift: false };
    let enter = KeyPress { key: NamedKey::Enter, ctrl: false, alt: false, shift: false };
    match kai.ask(|id| ClientMsg::Keys { id, terminal: modes.clone(), keys: vec![up, enter] }).await {
        ServerMsg::Done { .. } => {}
        other => panic!("{other:?}"),
    }
    alice.attach(&modes).await;
    alice.sees("^[[200~pasted^[[201~").await;
    alice.sees("^[OA").await;
    // An ended one: refused, nothing sent.
    alice.ask(|id| ClientMsg::Kill { id, terminal: modes.clone() }).await;
    alice.until(&modes, "ended", |t| matches!(t.state, TerminalState::Exited { .. })).await;
    match kai.send_text(&modes, "late").await {
        ServerMsg::Refused { refusal: Refusal::Ended, .. } => {}
        other => panic!("{other:?}"),
    }
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
    alice.send(ClientMsg::KillAll { id: 0, session: "secret".into() }).await;
}

/// Helpers go with their parent: moving an agent takes its helpers with
/// it, in the same step, each still its helper there, one that has ended
/// too, a member's channel on one closed without a word of who moved it;
/// a helper alone is refused (its parent decides), and so is the agent
/// while its going would close a tab of the shared layout, each changing
/// nothing.
#[tokio::test]
async fn an_agents_helpers_go_with_it_to_a_private_session_and_a_helper_alone_is_refused() {
    let scratch = Scratch::new("priv");
    let d = daemon_on_socket(&scratch);
    let socket = scratch.socket();
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.subscribe().await;
    alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    let argv = client_in_terminal(&socket, "run:h;run:e");
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let parent = alice.start("api", &argv).await;
    alice.attach(&parent).await;
    alice.sees("ASKED ALL").await;
    alice.until("api/h", "listed as a helper", |t| t.parent.is_some()).await;
    alice.until("api/e", "listed as a helper", |t| t.parent.is_some()).await;
    let parent_id = listed(&alice.sessions, &parent).unwrap().id;
    // Shared: Kai is in it, with the helper open.
    let id = d.session_id("api").unwrap();
    let mut kai = Client::connect(&d, "kai", Grant::sessions([(id, Role::Editor)])).await;
    kai.ask(|id| ClientMsg::Join { id, session: "api".into() }).await;
    kai.attach("api/h").await;
    let words = |msg: ServerMsg| match msg {
        ServerMsg::Error { message, .. } => message,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let helper = alice.ask(|id| ClientMsg::MovePrivate { id, terminal: "api/h".into() }).await;
    assert_eq!(words(helper), format!("api/h is a helper of {parent}: it moves only with it"));
    // A private move never closes a tab of the shared layout ("Refuse the
    // move"). The agent and its helper are all of a tab's panes: refused,
    // nothing moved.
    let id_of = |c: &Client, at: &str| listed(&c.sessions, at).unwrap().id;
    let (first, helper_id) = (id_of(&alice, "api/1"), id_of(&alice, "api/h"));
    let tabs = vec![
        proto::Tab { id: 10, parts: vec![proto::Part::Pane { id: 11, terminal: first }] },
        proto::Tab { id: 12, parts: vec![proto::Part::Pane { id: 13, terminal: parent_id }] },
    ];
    for edit in [
        proto::Arrange::Begin { tabs },
        proto::Arrange::Split { pane: 13, axis: proto::Axis::Right, split: 20, new: 21, terminal: helper_id },
    ] {
        let done = alice.ask(|id| ClientMsg::Arrange { id, session: "api".into(), edit: edit.clone() }).await;
        assert!(matches!(done, ServerMsg::Done { .. }), "{done:?}");
    }
    let of = parent.clone();
    let both = alice.ask(|id| ClientMsg::MovePrivate { id, terminal: of }).await;
    assert_eq!(words(both), format!("{parent} and its helpers are all of a tab's panes: they can't leave api"));
    // Its helper alone in a tab, the agent in none: refused, naming it.
    let closed = alice
        .ask(|id| ClientMsg::Arrange { id, session: "api".into(), edit: proto::Arrange::ClosePane { pane: 13 } })
        .await;
    assert!(matches!(closed, ServerMsg::Done { .. }), "{closed:?}");
    let of = parent.clone();
    let alone = alice.ask(|id| ClientMsg::MovePrivate { id, terminal: of }).await;
    assert_eq!(words(alone), format!("api/h, a helper of {parent}, is its tab's only pane: {parent} can't leave api"));
    assert!(listed(&alice.sessions, "api/h").is_some() && d.session_id("api-2").is_none(), "nothing moved");
    // The helper's pane closed, both are in no tab: they go.
    let closed = alice
        .ask(|id| ClientMsg::Arrange { id, session: "api".into(), edit: proto::Arrange::ClosePane { pane: 21 } })
        .await;
    assert!(matches!(closed, ServerMsg::Done { .. }), "{closed:?}");
    // One helper ended: it goes too, still listed, ended.
    alice.ask(|id| ClientMsg::Kill { id, terminal: "api/e".into() }).await;
    alice.until("api/e", "ended", |t| matches!(t.state, TerminalState::Exited { .. })).await;
    // Ana has its last screen open, her pane waiting to be closed.
    let mut ana = Client::connect(&d, "ana", Grant::sessions([(id, Role::Viewer)])).await;
    ana.attach("api/e").await;
    while !matches!(ana.next().await, ServerMsg::Exited { .. }) {}
    // Now the agent goes, and its helper with it.
    let of = parent.clone();
    let moved = alice.ask(|id| ClientMsg::MovePrivate { id, terminal: of }).await;
    assert!(matches!(&moved, ServerMsg::MovedPrivate { terminal, .. } if terminal.starts_with("api-2/")), "{moved:?}");
    alice.until("api-2/h", "listed there, still its helper", |t| t.parent == Some(parent_id)).await;
    alice
        .until("api-2/e", "listed there, ended, still its helper", |t| {
            t.parent == Some(parent_id) && matches!(t.state, TerminalState::Exited { .. })
        })
        .await;
    assert!(listed(&alice.sessions, "api/e").is_none());
    assert!(listed(&alice.sessions, "api/h").is_none() && listed(&alice.sessions, &parent).is_none());
    let mut told = Vec::new();
    loop {
        let msg = kai.next().await;
        let closed = matches!(msg, ServerMsg::Closed);
        told.push(msg);
        if closed {
            break;
        }
    }
    // Kai drove the helper (he attached it first): his channel on it
    // closes, with no word of how control ended or of who moved it (silent).
    let names_the_move = |m: &ServerMsg| {
        matches!(m, ServerMsg::TakenPrivate { .. } | ServerMsg::Error { .. })
            || matches!(m, ServerMsg::ControlMoved(c) if matches!(&c.how, proto::ControlHow::TakenPrivate { .. }))
    };
    assert!(!told.iter().any(names_the_move), "{told:#?}");
    // Her pane on the ended one closes too, as silently.
    let mut told = Vec::new();
    loop {
        let msg = ana.next().await;
        let closed = matches!(msg, ServerMsg::Closed);
        told.push(msg);
        if closed {
            break;
        }
    }
    assert!(!told.iter().any(names_the_move), "{told:#?}");
    alice.send(ClientMsg::KillAll { id: 0, session: "api-2".into() }).await;
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
}

/// A daemon with a home in `scratch` (`home`), as build `build`, serving
/// its socket there, as `yori daemon` does: one that hands over.
pub(crate) async fn homed_daemon(scratch: &Scratch, build: &str) -> Arc<Daemon> {
    homed_daemon_settling(scratch, build, None).await
}

/// How long a hand-over in a test waits for a start held mid-way: it
/// never settles while held, so the hand-over goes on once this is up.
pub(crate) const SETTLE: Duration = Duration::from_millis(100);

/// [`homed_daemon`], waiting at most `within` for starts in flight to
/// settle, where given.
pub(crate) async fn homed_daemon_settling(scratch: &Scratch, build: &str, within: Option<Duration>) -> Arc<Daemon> {
    let home = scratch.sub("home");
    let socket = scratch.socket();
    let mut config = Config::new(Some(home), Some(socket.clone()), version::info(build), Launch::InProcess, Vec::new());
    config.starts_settle_within = within;
    let d = Daemon::start(config).await.unwrap();
    let listener = Daemon::bind_unix(&socket).unwrap();
    tokio::spawn(d.clone().serve_unix(listener));
    d
}

/// A helper's start that a planned
/// restart overtakes is recorded by the next daemon as its parent's
/// helper (`HelperStarted`), as the old daemon would have, and once.
#[tokio::test(flavor = "multi_thread")]
async fn a_helper_a_planned_restart_overtakes_is_recorded_as_its_parents_helper() {
    let scratch = Scratch::new("hr");
    let old = homed_daemon_settling(&scratch, "aaaaaaaaaaaa", Some(SETTLE)).await;
    let mut alice = Client::connect(&old, "alice", Grant::Machine).await;
    alice.subscribe().await;
    let asks = client_in_terminal(&scratch.socket(), "wait;run:helper");
    let asks: Vec<&str> = asks.iter().map(String::as_str).collect();
    let parent = alice.create(&scratch.sub("api"), &asks).await;
    alice.attach(&parent).await;
    // The helper's start is held once its program runs; then the planned restart.
    let held = old.pause_before_recording_start();
    alice.send(ClientMsg::Input(b"\r".to_vec().into())).await;
    held.reached.notified().await;
    let handed = hand_over(&old, successor("bbbbbbbbbbbb"), false).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    let new = homed_daemon(&scratch, "bbbbbbbbbbbb").await;
    held.let_go();
    drop(alice);

    let mut bob = Client::connect(&new, "bob", Grant::Machine).await;
    bob.subscribe().await;
    bob.until("api/helper", "listed as the parent's helper", |t| t.parent.is_some()).await;
    let history = |id| ClientMsg::SessionHistory { id, session: "api".into(), before: None, limit: 200 };
    let ServerMsg::SessionHistory { entries, .. } = bob.ask(history).await else { panic!("no history") };
    let starts: Vec<(String, Option<String>)> = entries
        .iter()
        .filter_map(|e| match &e.what {
            proto::Happened::HelperStarted { address, parent_address, .. } => {
                Some((address.clone(), Some(parent_address.clone())))
            }
            proto::Happened::TerminalStarted { address, .. } => Some((address.clone(), None)),
            _ => None,
        })
        .filter(|(address, _)| address == "api/helper")
        .collect();
    assert_eq!(starts, [("api/helper".to_string(), Some(parent))], "{entries:#?}");
    for t in ["api/helper", "api/1"] {
        bob.ask(|id| ClientMsg::Kill { id, terminal: t.into() }).await;
    }
}
