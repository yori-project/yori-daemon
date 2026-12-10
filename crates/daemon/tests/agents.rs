//! Agents' status in the machine's listing: told to
//! everyone who may see the terminal and to nobody else, with who
//! started it, and its records gone once the program that wrote them has. Real
//! terminals, in this process's holders.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::{Instant, timeout};
use yori_daemon::{Config, Daemon, Grant, Launch, version};
use yori_net::{DeviceKey, PublicKey};
use yori_proto::{
    self as proto, AgentInfo, AgentState, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, Role, ServerMsg, SessionInfo,
    TerminalInfo,
};

/// How long anything here may take to happen: generous, for a busy
/// machine; nothing waits for it to pass.
use crate::support;
use support::eventually;

const WAIT: Duration = Duration::from_secs(30);

struct Client {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    /// The channel of the terminal attached last.
    channel: Option<u16>,
    /// Its listing: the snapshot, every event since applied.
    sessions: Vec<SessionInfo>,
    /// Every session it was ever told of, by name.
    ever: Vec<String>,
}

impl Client {
    async fn connect(daemon: &Arc<Daemon>, name: &str, grant: Grant) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        let (r, w) = tokio::io::split(ours);
        let mut c =
            Client { rd: proto::reader(r), wr: proto::writer(w), channel: None, sessions: vec![], ever: vec![] };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: name.into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(_)) => {}
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    /// A connection proving `key`, let in as this machine's trust store
    /// says (as the network transport hands it over).
    async fn keyed(daemon: &Arc<Daemon>, name: &str, key: &PublicKey) -> Client {
        let admission = daemon.admit(key).expect("a key the trust store lets in");
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve_admitted(r, w, admission));
        let (r, w) = tokio::io::split(ours);
        let mut c =
            Client { rd: proto::reader(r), wr: proto::writer(w), channel: None, sessions: vec![], ever: vec![] };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: name.into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(_)) => {}
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    /// Ask the daemon something and read on to its answer: everything it
    /// had to say before has come. Panics if any of it was an event about
    /// terminal `quiet` that changed nothing of what this client was told
    /// of it: an event that says only that something happened (someone
    /// else saw it). Another change of its listing (its program, read once
    /// a second) may come meanwhile.
    async fn round_trip_hearing_nothing_of(&mut self, quiet: &str) {
        proto::send_on(&mut self.wr, 0, &ClientMsg::Status { id: 77 }).await.unwrap();
        loop {
            let before = self.listed(quiet).cloned();
            match self.next().await {
                // A member is refused it: an answer all the same.
                ServerMsg::Status { id: 77, .. } | ServerMsg::Error { id: Some(77), .. } => return,
                ServerMsg::Event { change: proto::Change::Terminal { terminal, .. }, .. } => {
                    let about = before.as_ref().is_some_and(|b| b.id == terminal.id);
                    assert!(!about || before.as_ref() != Some(&terminal), "told nothing new of {quiet}: {terminal:?}");
                }
                _ => {}
            }
        }
    }

    async fn send(&mut self, msg: ClientMsg) {
        let channel = if msg.is_request() { 0 } else { self.channel.expect("attach a terminal first") };
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    /// The next message, its credit granted back, the listing kept.
    async fn next(&mut self) -> ServerMsg {
        let (channel, msg) = timeout(WAIT, proto::recv_on(&mut self.rd))
            .await
            .expect("timed out waiting for the daemon")
            .unwrap()
            .expect("the daemon hung up");
        match &msg {
            ServerMsg::Attached { .. } => self.channel = Some(channel),
            ServerMsg::Snapshot { sessions, .. } => self.sessions.clone_from(sessions),
            ServerMsg::Event { change, .. } => change.apply(&mut self.sessions),
            _ => {}
        }
        self.ever.extend(self.sessions.iter().map(|s| s.name.clone()));
        if msg.credited() > 0 {
            let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
            proto::send_on(&mut self.wr, channel, &credit).await.unwrap();
        }
        msg
    }

    async fn subscribe(&mut self) {
        self.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
        while !matches!(self.next().await, ServerMsg::Snapshot { .. }) {}
    }

    /// Read on until its listing of `address` satisfies `cond`.
    async fn until(&mut self, address: &str, what: &str, cond: impl Fn(&TerminalInfo) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !self.listed(address).is_some_and(&cond) {
            assert!(Instant::now() < deadline, "{address} never {what}: {:?}", self.listed(address));
            self.next().await;
        }
    }

    fn listed(&self, address: &str) -> Option<&TerminalInfo> {
        let (session, number) = address.split_once('/')?;
        let s = self.sessions.iter().find(|s| s.name == session)?;
        s.terminals.iter().find(|t| t.number.to_string() == number)
    }

    /// A new session in `folder`, its terminal running `argv`: its address.
    async fn create(&mut self, folder: PathBuf, argv: &[&str]) -> String {
        let command = Some(argv.iter().map(|a| a.to_string()).collect());
        let cwd = Some(folder.display().to_string());
        self.send(ClientMsg::Create {
            id: 0,
            name: None,
            command,
            cwd,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
        loop {
            match self.next().await {
                ServerMsg::Created { terminal, .. } => return terminal,
                ServerMsg::Error { message, .. } => panic!("not started: {message}"),
                _ => {}
            }
        }
    }

    async fn attach(&mut self, address: &str) {
        self.send(ClientMsg::Attach { id: 0, terminal: address.into(), cols: 80, rows: 24 }).await;
        while !matches!(self.next().await, ServerMsg::Attached { .. }) {}
    }

    /// Type `text` into the terminal attached last, and read on until its
    /// screen shows `then`.
    async fn types(&mut self, text: &str, then: &str) {
        self.send(ClientMsg::Input(text.as_bytes().to_vec().into())).await;
        let deadline = Instant::now() + WAIT;
        let mut seen = String::new();
        while !seen.contains(then) {
            assert!(Instant::now() < deadline, "never saw {then:?}: {seen:?}");
            if let ServerMsg::Output(b) | ServerMsg::Screen(b) = self.next().await {
                seen.push_str(&String::from_utf8_lossy(&b));
            }
        }
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("yori-agents-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    fn sub(&self, name: &str) -> PathBuf {
        let dir = self.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn agent(t: &TerminalInfo) -> Option<&AgentInfo> {
    t.agent.as_ref()
}

/// A shell that controls jobs, as one in a person's terminal does.
const SHELL: &[&str] = &["/usr/bin/env", "-i", "PS1=$ ", "PATH=/usr/bin:/bin", "/bin/sh", "-i"];

/// A shell's own report stays while the shell has the
/// foreground, whatever of its programs come and go; a tool run from it
/// that reports leaves no record once it has ended.
#[tokio::test]
async fn a_tools_records_go_once_it_has_ended_and_a_shells_own_stay() {
    let d = Daemon::new();
    let folders = Folder::new("stale");
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.subscribe().await;
    let t = alice.create(folders.sub("api"), SHELL).await;
    alice.attach(&t).await;
    alice.types("echo ready-$((6*7))\r", "ready-42").await;
    // The shell's own report.
    alice.types("printf '\\033]7501;state=working:app=sh\\033\\\\'; echo said-$((2*3))\r", "said-6").await;
    alice.until(&t, "said the shell works", |t| agent(t).is_some_and(|a| a.state == AgentState::Working)).await;
    // Another program of the shell's comes and goes: the record stays.
    alice.types("/bin/echo other-$((7*8))\r", "other-56").await;
    alice.types("echo after-$((8*9))\r", "after-72").await;
    assert_eq!(alice.listed(&t).and_then(agent).map(|a| a.state), Some(AgentState::Working));
    // A tool reports from the shell, and waits for a line.
    let tool = "/bin/sh -c 'printf \"\\033]7501;state=blocked:kind=question:app=tool\\033\\\\\\\\\"; read x; echo tool-$((3*5))'\r";
    alice.types(tool, "tool").await;
    alice.until(&t, "said the tool asks", |t| agent(t).is_some_and(|a| a.app.as_deref() == Some("tool"))).await;
    // It ends: its record goes with it.
    alice.types("y\r", "tool-15").await;
    alice.until(&t, "dropped the tool's record", |t| agent(t).is_none()).await;
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
}

/// A terminal's agent status and who started it are told in
/// the listing to the machine's owners and the members of its session,
/// with `you` for the starter's own person, and never to a member of
/// another session; how long its state has held, by the daemon's clock.
#[tokio::test]
async fn status_and_starter_go_to_everyone_who_may_see_the_terminal_and_nobody_else() {
    let d = Daemon::new();
    let folders = Folder::new("listing");
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.subscribe().await;
    let open = alice.create(folders.sub("open"), &["/bin/cat"]).await;
    let secret = alice.create(folders.sub("secret"), &["/bin/cat"]).await;
    let open_id = d.session_id("open").unwrap();
    let mut kai = Client::connect(&d, "kai", Grant::sessions([(open_id, Role::Editor)])).await;
    kai.subscribe().await;
    // Both terminals report: `cat` writes what it reads back to the terminal.
    for t in [&secret, &open] {
        alice.attach(t).await;
        let body = "\x1b]7501;state=working:app=cat:title=VGVzdHM=\x1b\\";
        alice.send(ClientMsg::Input(format!("{body}\r").into_bytes().into())).await;
    }
    alice.until(&secret, "listed its status", |t| agent(t).is_some_and(|a| a.state == AgentState::Working)).await;
    alice.until(&open, "listed its status", |t| agent(t).is_some_and(|a| a.title.as_deref() == Some("Tests"))).await;
    kai.until(&open, "listed its status", |t| agent(t).is_some_and(|a| a.title.as_deref() == Some("Tests"))).await;
    // Who started it, as each is told it.
    let started = |c: &Client, t: &str| c.listed(t).and_then(|t| t.started_by.clone()).map(|p| (p.name, p.you));
    assert_eq!(started(&alice, &open), Some(("alice".into(), true)));
    assert_eq!(started(&kai, &open), Some(("alice".into(), false)));
    // How long it has held: no more than it has been.
    assert!(kai.listed(&open).and_then(agent).is_some_and(|a| a.since <= 2));
    // Kai was never told of the other session, nor anything in it.
    assert!(!kai.ever.iter().any(|s| s == "secret"), "{:?}", kai.ever);
    alice.send(ClientMsg::KillAll { id: 0, session: "open".into() }).await;
    alice.send(ClientMsg::KillAll { id: 0, session: "secret".into() }).await;
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A daemon with a home of its own (so a trust store, and its records
/// written down), its holders in this process.
async fn homed() -> (Scratch, Arc<Daemon>) {
    let mut template = *b"/tmp/yori-XXXXXX\0";
    // SAFETY: a writable NUL-terminated template that outlives the call.
    let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
    let home = Scratch(PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap()));
    let config = Config::new(Some(home.0.clone()), None, version::info("agents"), Launch::InProcess, Vec::new());
    let daemon = Daemon::start(config).await.unwrap();
    (home, daemon)
}

/// What the terminals' records in `home` say each person has seen, once
/// they say `want`, with the turns counted then.
async fn records_say(home: &std::path::Path, want: &[(yori_daemon::state::Seer, u64)], turns: u64) {
    eventually(WAIT, async || {
        let read = yori_daemon::state::load_terminals(home).unwrap().value().unwrap().0;
        let kept: Vec<_> = read.records.iter().map(|r| (r.seen.clone(), r.turns)).collect();
        if kept.iter().any(|(seen, t)| seen == want && *t == turns) { Ok(()) } else { Err(kept) }
    })
    .await
    .unwrap_or_else(|kept| panic!("the records never said {want:?} at {turns}: {kept:?}"));
}

fn seen(t: &TerminalInfo) -> Option<(u64, u64)> {
    agent(t).map(|a| (a.turn, a.seen))
}

/// What a person has seen of a terminal's agent is kept
/// per person (the machine's owners are one, a member is their key),
/// raised only as far as the turns counted and never lowered, told to
/// that person's connections and to nobody else, not even as an event,
/// written down with the turns counted then, and forgotten for someone no
/// longer trusted.
#[tokio::test]
async fn seen_is_kept_per_person_raised_only_as_far_as_the_turns_and_told_only_to_that_person() {
    use yori_daemon::state::Seer;
    let (home, d) = homed().await;
    let folders = Folder::new("seen");
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.subscribe().await;
    let t = alice.create(folders.sub("api"), &["/bin/cat"]).await;
    let kai_key = DeviceKey::generate().unwrap().public();
    d.trust_member(&kai_key, "kai", d.session_id("api").unwrap(), Role::Editor).await.unwrap();
    let mut kai = Client::keyed(&d, "kai", &kai_key).await;
    kai.subscribe().await;
    let mut kais_other = Client::keyed(&d, "kai", &kai_key).await;
    kais_other.subscribe().await;
    let mut desk = Client::connect(&d, "desk", Grant::Machine).await;
    desk.subscribe().await;

    // A turn ends: `cat` writes the reports back to its terminal.
    alice.attach(&t).await;
    let report = |state: &str| format!("\x1b]7501;state={state}:app=cat\x1b\\\r").into_bytes();
    alice.send(ClientMsg::Input(report("working").into())).await;
    alice.send(ClientMsg::Input(report("done").into())).await;
    let ended = |t: &TerminalInfo| {
        agent(t).is_some_and(|a| a.state == AgentState::Done) && seen(t) == Some((1, 0)) && t.program.is_some()
    };
    for c in [&mut alice, &mut desk, &mut kai, &mut kais_other] {
        c.until(&t, "ended a turn nobody saw", ended).await;
    }

    // Alice says she saw further than there is: kept as far as the turns.
    alice.send(ClientMsg::Seen { turn: 7 }).await;
    desk.until(&t, "told its person saw it", |t| seen(t) == Some((1, 1))).await;
    alice.until(&t, "told she saw it", |t| seen(t) == Some((1, 1))).await;
    // Kai was told nothing: not even that something changed.
    kai.round_trip_hearing_nothing_of(&t).await;
    assert_eq!(kai.listed(&t).and_then(seen), Some((1, 0)));
    // Lower again: nothing changes.
    alice.send(ClientMsg::Seen { turn: 0 }).await;
    desk.round_trip_hearing_nothing_of(&t).await;
    assert_eq!(desk.listed(&t).and_then(seen), Some((1, 1)));
    records_say(&home.0, &[(Seer::Owners, 1)], 1).await;

    // A report for a channel Kai hasn't attached is dropped.
    proto::send_on(&mut kai.wr, 9, &ClientMsg::Seen { turn: 1 }).await.unwrap();
    kai.round_trip_hearing_nothing_of(&t).await;
    // Kai sees it: his, on both his connections; Alice's stays hers.
    kai.attach(&t).await;
    kai.send(ClientMsg::Seen { turn: 1 }).await;
    kais_other.until(&t, "told kai saw it", |t| seen(t) == Some((1, 1))).await;
    desk.round_trip_hearing_nothing_of(&t).await;
    records_say(&home.0, &[(Seer::Owners, 1), (Seer::Key(*kai_key.as_bytes()), 1)], 1).await;

    // Another turn ends: unseen by both.
    alice.send(ClientMsg::Input(report("working").into())).await;
    alice.send(ClientMsg::Input(report("idle").into())).await;
    desk.until(&t, "ended another turn", |t| seen(t) == Some((2, 1))).await;
    kais_other.until(&t, "ended another turn", |t| seen(t) == Some((2, 1))).await;

    // Kai no longer trusted: what he had seen is forgotten.
    alice.send(ClientMsg::Untrust { id: 0, who: "kai".into(), session: None, check: false }).await;
    records_say(&home.0, &[(Seer::Owners, 1)], 2).await;
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
}
