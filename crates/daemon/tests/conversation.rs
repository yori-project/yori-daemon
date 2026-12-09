//! An agent's conversation: `Create` and `Start` say it, the daemon checks it and refuses
//! the same conversation running twice on the machine (two starts at once
//! included), tells it in the listing while its program runs, records it
//! with the folder on the history's `TerminalStarted`, and keeps it
//! across a planned restart. Real terminals, in this process's holders.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::{Instant, timeout};
use yori_daemon::{Config, Daemon, Grant, Launch, state, version};
use yori_proto::{
    self as proto, ClientMsg, Conversation, Greeting, Happened, Hello, HistoryEntry, PROTOCOL_VERSION, ServerMsg,
    SessionInfo, TerminalInfo,
};

const WAIT: Duration = Duration::from_secs(30);

/// A private scratch home, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
        Scratch(home)
    }

    /// A folder `name` in it, made.
    fn folder(&self, name: &str) -> String {
        let dir = self.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir.display().to_string()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn daemon(home: &Scratch, build: &str) -> Arc<Daemon> {
    let mut config = Config::new(Some(home.0.clone()), None, version::info(build), Launch::InProcess);
    config.any_port = true;
    Daemon::start(config).await.unwrap()
}

/// The stand-in agent's conversation `id`.
fn conversation(id: &str) -> Conversation {
    Conversation { program: "an-agent".into(), id: id.into() }
}

/// A program that waits for a line, with `id` one whole argument, as an
/// agent started with its conversation's id is.
fn agent(id: &str) -> Option<Vec<String>> {
    Some(["/bin/sh", "-c", "read line", "an-agent", "--session-id", id].map(String::from).to_vec())
}

/// A `Create` in `cwd` running [`agent`] with `with`'s id and `with`.
fn create(cwd: &str, with: Conversation) -> impl FnOnce(u64) -> ClientMsg {
    let (command, cwd) = (agent(&with.id), Some(cwd.to_string()));
    move |id| ClientMsg::Create {
        id,
        name: None,
        command,
        cwd,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: Some(with),
    }
}

/// A `Start` in `session`, its folder the daemon's choice, running
/// [`agent`] with `with`'s id and `with`.
fn start(session: &str, with: Conversation) -> impl FnOnce(u64) -> ClientMsg {
    let (command, session) = (agent(&with.id), session.to_string());
    move |id| ClientMsg::Start {
        id,
        session,
        name: None,
        command,
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: Some(with),
    }
}

/// The machine's owner on its socket, subscribed, its listing kept.
struct Client {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    version: u32,
    next_id: u64,
    sessions: Vec<SessionInfo>,
}

impl Client {
    async fn owner(d: &Arc<Daemon>) -> Client {
        Client::speaking(d, PROTOCOL_VERSION).await
    }

    /// A member proving `key`, as the network transport hands it over.
    async fn keyed(d: &Arc<Daemon>, key: &yori_net::PublicKey) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(d.clone().serve_admitted(r, w, d.admit(key).unwrap())));
        Client::said_hello(ours, PROTOCOL_VERSION, false).await
    }

    /// Read on until the daemon hangs up.
    async fn hung_up(&mut self) {
        while let Ok(Some(_)) = timeout(WAIT, proto::recv_frame(&mut self.rd)).await.expect("the daemon is quiet") {}
    }

    async fn speaking(d: &Arc<Daemon>, version: u32) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(d.clone().serve(r, w, Grant::Machine)));
        Client::said_hello(ours, version, true).await
    }

    /// Hello said on `ours`, in `version`, and if `subscribe`, subscribed.
    async fn said_hello(ours: DuplexStream, version: u32, subscribe: bool) -> Client {
        let (r, w) = tokio::io::split(ours);
        let mut c = Client { rd: proto::reader(r), wr: proto::writer(w), version, next_id: 1, sessions: vec![] };
        proto::send_hello(&mut c.wr, &Hello { version, name: "alice".into() }).await.unwrap();
        assert!(matches!(proto::recv_greeting(&mut c.rd).await.unwrap(), Some(Greeting::Welcome(_))));
        if subscribe {
            let subscribed = c.request(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
            assert!(matches!(subscribed, ServerMsg::Snapshot { .. }), "{subscribed:?}");
        }
        c
    }

    /// Send `ask` with a fresh id, in this client's version's shape: the id.
    async fn send(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        proto::send_client_on(&mut self.wr, 0, &ask(id), self.version).await.unwrap();
        id
    }

    /// The next message, read in this client's version's shape, its
    /// listing kept.
    async fn next(&mut self) -> ServerMsg {
        let frame = timeout(WAIT, proto::recv_frame(&mut self.rd)).await.expect("the daemon is quiet").unwrap();
        let (_, msg) = proto::decode_server_on(&frame.expect("the daemon hung up"), self.version).unwrap();
        match &msg {
            ServerMsg::Snapshot { sessions, .. } => self.sessions.clone_from(sessions),
            ServerMsg::Event { change, .. } => change.apply(&mut self.sessions),
            _ => {}
        }
        msg
    }

    /// The answer to request `id`.
    async fn answer(&mut self, id: u64) -> ServerMsg {
        loop {
            let msg = self.next().await;
            if msg.id() == Some(id) && !matches!(msg, ServerMsg::Snapshot { id: None, .. }) {
                return msg;
            }
        }
    }

    async fn request(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        let id = self.send(ask).await;
        self.answer(id).await
    }

    /// Start a terminal as `ask` says: its address.
    async fn started(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> String {
        match self.request(ask).await {
            ServerMsg::Created { terminal, .. } => terminal,
            other => panic!("not started: {other:?}"),
        }
    }

    /// The daemon's refusal of `ask`.
    async fn refused(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> String {
        match self.request(ask).await {
            ServerMsg::Error { message, .. } => message,
            other => panic!("not refused: {other:?}"),
        }
    }

    fn listed(&self, address: &str) -> Option<&TerminalInfo> {
        let (session, number) = address.split_once('/')?;
        let s = self.sessions.iter().find(|s| s.name == session)?;
        s.terminals.iter().find(|t| t.number.to_string() == number)
    }

    /// Read on until the listing of `address` passes `check`.
    async fn until(&mut self, address: &str, what: &str, check: impl Fn(&TerminalInfo) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !self.listed(address).is_some_and(&check) {
            assert!(Instant::now() < deadline, "{address} never {what}: {:?}", self.listed(address));
            self.next().await;
        }
    }

    /// End `address`'s program, and read on until it is listed ended.
    async fn end(&mut self, address: &str) {
        let terminal = address.to_string();
        let ended = self.request(|id| ClientMsg::Kill { id, terminal }).await;
        assert!(matches!(ended, ServerMsg::Done { .. }), "{ended:?}");
        self.until(address, "ended", |t| t.state != proto::TerminalState::Running).await;
    }

    /// `session`'s history.
    async fn history(&mut self, session: &str) -> Vec<HistoryEntry> {
        let session = session.to_string();
        match self.request(|id| ClientMsg::SessionHistory { id, session, before: None, limit: 500 }).await {
            ServerMsg::SessionHistory { entries, .. } => entries,
            other => panic!("{other:?}"),
        }
    }
}

/// The conversation and folder `history` recorded with `address`'s start.
fn recorded(history: &[HistoryEntry], address: &str) -> (Option<Conversation>, Option<String>) {
    history
        .iter()
        .find_map(|e| match &e.what {
            Happened::TerminalStarted { address: a, conversation, folder, .. } if a == address => {
                Some((conversation.clone(), folder.clone()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{address} never recorded started: {history:#?}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_conversation_is_listed_while_its_program_runs_and_recorded_with_its_folder() {
    let home = Scratch::new();
    let d = daemon(&home, "conversation").await;
    let mut alice = Client::owner(&d).await;
    let web = home.folder("api/web");
    let first = alice.started(create(&web, conversation("c-1"))).await;
    alice.until(&first, "listed its conversation", |t| t.conversation == Some(conversation("c-1"))).await;
    // Started with no folder: the daemon's home is where it ran.
    let session = first.split('/').next().unwrap().to_string();
    let second = alice.started(start(&session, conversation("c-2"))).await;
    alice.until(&second, "listed its conversation", |t| t.conversation == Some(conversation("c-2"))).await;
    // A terminal without one: none, and nothing more recorded.
    let shell = alice
        .started(|id| ClientMsg::Create {
            id,
            name: None,
            command: None,
            cwd: Some(web.clone()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    alice.until(&shell, "listed", |t| t.conversation.is_none()).await;

    let history = alice.history(&session).await;
    assert_eq!(recorded(&history, &first), (Some(conversation("c-1")), Some(web)));
    assert_eq!(recorded(&history, &second), (Some(conversation("c-2")), std::env::var("HOME").ok()));
    let other = shell.split('/').next().unwrap().to_string();
    assert_eq!(recorded(&alice.history(&other).await, &shell), (None, None));

    // Its program ended, its conversation ended with it: listed no more,
    // and it may start again.
    alice.end(&first).await;
    alice.until(&first, "cleared its conversation", |t| t.conversation.is_none()).await;
    let again = alice.started(start(&session, conversation("c-1"))).await;
    for address in [second, again, shell] {
        alice.end(&address).await;
    }
}

/// The folder recorded is the one the
/// holder started the program in, as it says: asked for one that isn't a
/// folder, the program runs in the holder's home, and that is recorded.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_asked_for_a_folder_that_isnt_one_records_the_folder_its_program_started_in() {
    let home = Scratch::new();
    let d = daemon(&home, "conversation").await;
    let mut alice = Client::owner(&d).await;
    let gone = home.0.join("gone").display().to_string();
    let started = alice.started(create(&gone, conversation("c-1"))).await;
    let session = started.split('/').next().unwrap().to_string();
    let history = alice.history(&session).await;
    assert_eq!(recorded(&history, &started), (Some(conversation("c-1")), std::env::var("HOME").ok()));
    alice.end(&started).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_that_isnt_one_whole_argument_or_well_formed_is_refused_with_nothing_started() {
    let home = Scratch::new();
    let d = daemon(&home, "conversation").await;
    let mut alice = Client::owner(&d).await;
    let api = home.folder("api");
    let not_an_argument = |id| ClientMsg::Create {
        id,
        name: None,
        command: Some(vec!["/bin/sh".into(), "-c".into(), "read line".into(), "an-agent".into(), "--id=c-1".into()]),
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: Some(conversation("c-1")),
    };
    assert_eq!(alice.refused(not_an_argument).await, "a conversation's id must be one whole argument of its command");
    let too_long = "x".repeat(proto::MAX_CONVERSATION_ID + 1);
    for id in [too_long.as_str(), "a b", "é"] {
        let refusal = alice.refused(create(&api, conversation(id))).await;
        assert!(refusal.contains("printable characters without spaces"), "{id:?}: {refusal}");
    }
    let unshaped = Conversation { program: "An Agent".into(), id: "c-1".into() };
    assert!(alice.refused(create(&api, unshaped)).await.contains("catalog id"));
    assert!(alice.sessions.is_empty(), "nothing started: {:?}", alice.sessions);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_running_on_the_machine_is_refused_and_of_two_starts_at_once_one_starts() {
    let home = Scratch::new();
    let d = daemon(&home, "conversation").await;
    let mut alice = Client::owner(&d).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-1"))).await;
    let session = first.split('/').next().unwrap().to_string();
    // Running in another session of the machine counts too.
    let elsewhere = home.folder("web");
    assert_eq!(
        alice.refused(create(&elsewhere, conversation("c-1"))).await,
        format!("that conversation is running in {first}")
    );
    assert_eq!(
        alice.refused(start(&session, conversation("c-1"))).await,
        format!("that conversation is running in {first}")
    );

    // Two starts at once: Kai asks while Alice's is begun but not started
    // yet (held as it writes the sessions file down, before its program
    // runs or is listed). Its place holds the conversation: Kai is
    // refused, and Alice's starts once let go.
    let held = d.pause_before_writing();
    let mut kai = Client::owner(&d).await;
    let asked = alice.send(start(&session, conversation("c-2"))).await;
    held.reached.notified().await;
    let also = kai.send(start(&session, conversation("c-2"))).await;
    held.let_go();
    let (a, b) = tokio::join!(alice.answer(asked), kai.answer(also));
    let ServerMsg::Created { terminal, .. } = a else { panic!("{a:?}") };
    let ServerMsg::Error { message, .. } = b else { panic!("{b:?}") };
    assert_eq!(message, format!("that conversation is running in {terminal}"));
    for address in [first, terminal] {
        alice.end(&address).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_conversation_is_kept_across_a_planned_restart_and_still_runs_once() {
    let home = Scratch::new();
    let old = daemon(&home, "aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-1"))).await;
    let successor = version::info("bbbbbbbbbbbb");
    let handed = alice.request(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    drop(alice);

    let new = daemon(&home, "bbbbbbbbbbbb").await;
    let mut alice = Client::owner(&new).await;
    alice.until(&first, "listed its conversation", |t| t.conversation == Some(conversation("c-1"))).await;
    let session = first.split('/').next().unwrap().to_string();
    assert_eq!(
        alice.refused(start(&session, conversation("c-1"))).await,
        format!("that conversation is running in {first}")
    );
    alice.end(&first).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_of_the_version_before_starts_terminals_and_is_told_no_conversation() {
    let home = Scratch::new();
    let d = daemon(&home, "conversation").await;
    let mut alice = Client::owner(&d).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-1"))).await;
    // Its `Create` has no conversation, read in its own shape.
    let mut older = Client::speaking(&d, proto::CONVERSATION_SINCE - 1).await;
    let shell = older
        .started(|id| ClientMsg::Create {
            id,
            name: None,
            command: None,
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    older.until(&first, "listed", |t| t.conversation.is_none()).await;
    for address in [first, shell] {
        alice.end(&address).await;
    }
}

/// The starts of `address` `history` records.
fn starts_of(history: &[HistoryEntry], address: &str) -> usize {
    history.iter().filter(|e| matches!(&e.what, Happened::TerminalStarted { address: a, .. } if a == address)).count()
}

/// Hand `alice`'s daemon over to build `to`: the next daemon, started.
async fn planned_restart(home: &Scratch, alice: &mut Client, to: &str) -> Arc<Daemon> {
    let successor = version::info(to);
    let handed = alice.request(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    daemon(home, to).await
}

/// A planned restart that overtakes a
/// start (its program running in its holder, nothing of it listed or
/// recorded yet) leaves the next daemon knowing it as the old one would
/// have: listed with its conversation, a second start of it refused, and
/// its start recorded once, with the folder its holder said it started in.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_a_planned_restart_overtakes_is_known_to_the_next_daemon_with_its_conversation() {
    let home = Scratch::new();
    let old = daemon(&home, "aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-0"))).await;
    let session = first.split('/').next().unwrap().to_string();
    let held = old.pause_before_recording_start();
    let mut kai = Client::owner(&old).await;
    kai.send(start(&session, conversation("c-1"))).await;
    held.reached.notified().await;
    let new = planned_restart(&home, &mut alice, "bbbbbbbbbbbb").await;
    held.let_go();
    drop((alice, kai));

    let mut bob = Client::owner(&new).await;
    let overtaken = format!("{session}/2");
    bob.until(&overtaken, "listed with its conversation", |t| t.conversation == Some(conversation("c-1"))).await;
    assert_eq!(
        bob.refused(start(&session, conversation("c-1"))).await,
        format!("that conversation is running in {overtaken}")
    );
    let history = bob.history(&session).await;
    assert_eq!(starts_of(&history, &overtaken), 1, "{history:#?}");
    assert_eq!(recorded(&history, &overtaken), (Some(conversation("c-1")), std::env::var("HOME").ok()));
    for address in [first, overtaken] {
        bob.end(&address).await;
    }
}

/// A terminal adopted from an entry still
/// pending whose start the old daemon did record (it said it started in
/// its history before handing over, but not yet in the sessions file nor
/// its record) is never recorded starting twice.
#[tokio::test(flavor = "multi_thread")]
async fn an_adopted_start_the_old_daemon_recorded_is_never_recorded_again() {
    let home = Scratch::new();
    let old = daemon(&home, "aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-1"))).await;
    let session = first.split('/').next().unwrap().to_string();
    let successor = version::info("bbbbbbbbbbbb");
    let handed = alice.request(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    // As a handover that came before its record and its entry's last
    // write left them: no record, the entry pending.
    let mut file = state::load_sessions(&home.0).unwrap().value().unwrap();
    file.sessions.iter_mut().flat_map(|s| &mut s.terminals).for_each(|e| e.pending = true);
    state::save_sessions(&home.0, &file, &mut Default::default()).unwrap();
    state::save_terminals(&home.0, &state::Terminals::default(), &mut Default::default()).unwrap();

    let new = daemon(&home, "bbbbbbbbbbbb").await;
    let mut bob = Client::owner(&new).await;
    bob.until(&first, "listed with its conversation", |t| t.conversation == Some(conversation("c-1"))).await;
    let history = bob.history(&session).await;
    assert_eq!(starts_of(&history, &first), 1, "{history:#?}");
    bob.end(&first).await;
}

/// As [`a_start_a_planned_restart_overtakes_is_known_to_the_next_daemon_with_its_conversation`],
/// for a `Create`: its new session, which has no terminal listed yet,
/// comes back with it.
#[tokio::test(flavor = "multi_thread")]
async fn a_create_a_planned_restart_overtakes_is_known_to_the_next_daemon_with_its_conversation() {
    let home = Scratch::new();
    let old = daemon(&home, "aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old).await;
    let held = old.pause_before_recording_start();
    let mut kai = Client::owner(&old).await;
    kai.send(create(&home.folder("web"), conversation("c-1"))).await;
    held.reached.notified().await;
    let new = planned_restart(&home, &mut alice, "bbbbbbbbbbbb").await;
    held.let_go();
    drop((alice, kai));

    let mut bob = Client::owner(&new).await;
    bob.until("web/1", "listed with its conversation", |t| t.conversation == Some(conversation("c-1"))).await;
    assert_eq!(
        bob.refused(create(&home.folder("api"), conversation("c-1"))).await,
        "that conversation is running in web/1"
    );
    let history = bob.history("web").await;
    assert_eq!(starts_of(&history, "web/1"), 1, "{history:#?}");
    assert_eq!(recorded(&history, "web/1"), (Some(conversation("c-1")), Some(home.folder("web"))));
    bob.end("web/1").await;
}

/// A start is recorded in its history
/// before it is listed, so a planned restart between the two finds it
/// recorded and still pending in the sessions file: the next daemon lists
/// it and never records it again (never zero times, never twice).
#[tokio::test(flavor = "multi_thread")]
async fn a_planned_restart_between_a_starts_record_and_its_listing_records_it_once() {
    let home = Scratch::new();
    let old = daemon(&home, "aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-0"))).await;
    let session = first.split('/').next().unwrap().to_string();
    let held = old.pause_before_listing_start();
    let mut kai = Client::owner(&old).await;
    kai.send(start(&session, conversation("c-1"))).await;
    held.reached.notified().await;
    let new = planned_restart(&home, &mut alice, "bbbbbbbbbbbb").await;
    held.let_go();
    drop((alice, kai));

    let mut bob = Client::owner(&new).await;
    let second = format!("{session}/2");
    bob.until(&second, "listed with its conversation", |t| t.conversation == Some(conversation("c-1"))).await;
    let history = bob.history(&session).await;
    assert_eq!(starts_of(&history, &second), 1, "{history:#?}");
    for address in [first, second] {
        bob.end(&address).await;
    }
}

/// The terminals the sessions file has written down as pending.
fn pending_on_disk(home: &Scratch) -> Vec<u64> {
    let file = state::load_sessions(&home.0).unwrap().value().unwrap();
    file.sessions.iter().flat_map(|s| &s.terminals).filter(|e| e.pending).map(|e| e.id).collect()
}

/// A program that can't be started.
fn missing(id: u64, session: &str) -> ClientMsg {
    let command = Some(vec!["/no/such/program".to_string()]);
    ClientMsg::Start {
        id,
        session: session.into(),
        name: None,
        command,
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    }
}

/// Write the sessions file again: `address` kept, by `c`.
async fn write_again(c: &mut Client, address: &str) {
    let terminal = address.to_string();
    let kept = c.request(|id| ClientMsg::Keep { id, terminal, keep: true }).await;
    assert!(matches!(kept, ServerMsg::Done { .. }), "{kept:?}");
}

/// A start's entry is kept by its session
/// only while its start is: refused, it is in no later write of the
/// sessions file.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_starts_entry_is_in_no_later_write() {
    let home = Scratch::new();
    let d = daemon(&home, "conversation").await;
    let mut alice = Client::owner(&d).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-0"))).await;
    let session = first.split('/').next().unwrap().to_string();
    let refused = alice.refused(|id| missing(id, &session)).await;
    assert!(refused.contains("no/such/program"), "{refused}");
    write_again(&mut alice, &first).await;
    assert_eq!(pending_on_disk(&home), Vec::<u64>::new());
    alice.end(&first).await;
}

/// As [`a_refused_starts_entry_is_in_no_later_write`], when even the write
/// that takes the refused start out of the sessions file fails: the next
/// write that can be made leaves it out.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_starts_entry_is_in_no_later_write_even_when_taking_it_out_failed() {
    use std::os::unix::fs::PermissionsExt as _;
    // SAFETY: geteuid has no memory effects. Root writes into a read-only folder anyway.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: running as root");
        return;
    }
    let home = Scratch::new();
    let d = daemon(&home, "conversation").await;
    let mut alice = Client::owner(&d).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-0"))).await;
    let session = first.split('/').next().unwrap().to_string();
    // Written down; then `state/` turns read-only before it is refused.
    let held = d.pause_before_applying();
    let asked = alice.send(|id| missing(id, &session)).await;
    held.reached.notified().await;
    let dir = home.0.join("state");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    held.let_go();
    let answer = alice.answer(asked).await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(answer, ServerMsg::Error { .. }), "{answer:?}");
    write_again(&mut alice, &first).await;
    assert_eq!(pending_on_disk(&home), Vec::<u64>::new());
    alice.end(&first).await;
}

/// As [`a_refused_starts_entry_is_in_no_later_write`], for a request
/// dropped while its entry is being written down (its member's access was
/// taken away, which closes their connection and drops its requests).
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_starts_entry_is_in_no_later_write() {
    let home = Scratch::new();
    let d = daemon(&home, "conversation").await;
    let mut alice = Client::owner(&d).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-0"))).await;
    let session = first.split('/').next().unwrap().to_string();
    let key = yori_net::DeviceKey::generate().unwrap().public();
    d.trust_member(&key, "kai", d.session_id(&session).unwrap(), yori_proto::Role::Editor).await.unwrap();
    let mut kai = Client::keyed(&d, &key).await;
    let held = d.pause_before_applying();
    let command = Some(vec!["/bin/cat".to_string()]);
    let start = |id| ClientMsg::Start {
        id,
        session: session.clone(),
        name: None,
        command,
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    kai.send(start).await;
    held.reached.notified().await;
    alice.send(|id| ClientMsg::Untrust { id, who: "kai".into(), session: None, check: false }).await;
    kai.hung_up().await;
    held.let_go();
    write_again(&mut alice, &first).await;
    assert_eq!(pending_on_disk(&home), Vec::<u64>::new());
    alice.end(&first).await;
}

/// A start dropped while its entry is being written down (its member's
/// access was taken away) leaves its session as it was before it began:
/// ending all its terminals isn't refused as if one were still starting.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_start_leaves_its_session_free_to_end_them_all() {
    let home = Scratch::new();
    let d = daemon(&home, "conversation").await;
    let mut alice = Client::owner(&d).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-0"))).await;
    let session = first.split('/').next().unwrap().to_string();
    let key = yori_net::DeviceKey::generate().unwrap().public();
    d.trust_member(&key, "kai", d.session_id(&session).unwrap(), yori_proto::Role::Editor).await.unwrap();
    let mut kai = Client::keyed(&d, &key).await;
    let held = d.pause_before_applying();
    let (command, in_session) = (Some(vec!["/bin/cat".to_string()]), session.clone());
    let start = |id| ClientMsg::Start {
        id,
        session: in_session,
        name: None,
        command,
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    kai.send(start).await;
    held.reached.notified().await;
    alice.send(|id| ClientMsg::Untrust { id, who: "kai".into(), session: None, check: false }).await;
    kai.hung_up().await;
    held.let_go();
    let ended = alice.request(|id| ClientMsg::KillAll { id, session }).await;
    assert!(matches!(ended, ServerMsg::Done { .. }), "{ended:?}");
    alice.until(&first, "ended", |t| t.state != proto::TerminalState::Running).await;
}

/// A start the old daemon finishes after a planned restart overtook it
/// never writes `terminals.state` again: what the next daemon recorded
/// there meanwhile (a terminal it started) is still there afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_finished_after_its_daemon_handed_over_leaves_the_next_daemons_records_alone() {
    let home = Scratch::new();
    let old = daemon(&home, "aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old).await;
    let first = alice.started(create(&home.folder("api"), conversation("c-0"))).await;
    let session = first.split('/').next().unwrap().to_string();
    let held = old.pause_before_recording_start();
    let mut kai = Client::owner(&old).await;
    let overtaken = kai.send(start(&session, conversation("c-1"))).await;
    held.reached.notified().await;
    let new = planned_restart(&home, &mut alice, "bbbbbbbbbbbb").await;
    let mut bob = Client::owner(&new).await;
    let third = bob.started(start(&session, conversation("c-2"))).await;
    held.let_go();
    kai.answer(overtaken).await;

    let (records, _) = state::load_terminals(&home.0).unwrap().value().unwrap();
    let names: Vec<String> = records.records.iter().map(|r| r.name.clone()).collect();
    assert!(names.contains(&third), "{third} isn't recorded: {names:?}");
    for address in [first, format!("{session}/2"), third] {
        bob.end(&address).await;
    }
}
