//! Control per terminal: members are in the session;
//! each terminal has its own watchers and its own driver, and follows its
//! own driver's size. One member may drive several terminals; closing a
//! terminal's channel stops driving that one only; `Leave` closes every
//! channel in the session. Asking, handing over, taking and handing back
//! work per terminal, by today's roles; every refusal is an `Error` and
//! changes nothing. Every owner here subscribes as it connects, and what
//! the tests say about members (who watches and drives what) is read from
//! its listing as the snapshot and the events since have built it, which
//! must come to equal a fresh snapshot. Driving is between people, not
//! windows (D26), and asks end in ways both sides are told:
//! those tests are last, some on a daemon with a home whose trust store
//! lets their keys in.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Admission, Config, Daemon, Grant, Launch, SessionGrants, version};
use yori_net::{DeviceKey, PublicKey};
use yori_proto::{
    self as proto, AskOutcome, Change, ClientMsg, Greeting, Hello, MemberInfo, PROTOCOL_VERSION, Presence, Role,
    ServerMsg, SessionInfo,
};

/// How long anything a test waits for may take: its terminals run real
/// programs, which a loaded machine can be slow to start.
const WAIT: Duration = Duration::from_secs(30);

/// What one channel has been shown.
#[derive(Default)]
struct Shown {
    /// The terminal's address, as `Attached` said.
    address: String,
    /// Every byte of output and redraw, as text.
    seen: String,
    presence: Option<Presence>,
    /// Who drove it, as each `Presence` said, in order.
    drivers: Vec<Option<u64>>,
    /// Who looked at it, as each `Presence` said, in order.
    lookers: Vec<Vec<u64>>,
    /// Who asked to drive it, as each `Presence` said, in order.
    askers: Vec<Vec<u64>>,
    /// Who asked this client (as its driver) for control, in order.
    asked_by: Vec<u64>,
    /// How this client's asks ended (`AskEnded`), in order.
    ask_ended: Vec<AskOutcome>,
    /// The asks of this client (as its driver) that ended, and how
    /// (`AskWithdrawn`), in order.
    withdrawn: Vec<(u64, AskOutcome)>,
    /// `Closed` came: the channel's last message.
    closed: bool,
    /// `Exited` or `Lost` came: the channel waits to be closed.
    ended: bool,
    /// How control moved, as each `ControlMoved` said, in order.
    moved: Vec<proto::ControlMove>,
    /// The notices it was told as values, in order.
    notices: Vec<proto::Notice>,
    /// The notices it was told in words (an `Error` without an id), in
    /// order.
    worded: Vec<String>,
}

/// One connection, with any number of terminals attached, each on its own
/// channel. It always keeps up: credit goes back for everything it reads.
struct Client {
    id: u64,
    daemon: Arc<Daemon>,
    role: Role,
    /// A viewer's or editor's grant, given each session as they attach
    /// to it (as an invite would); `None` for the machine's owner.
    grants: Option<SessionGrants>,
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next_id: u64,
    channels: BTreeMap<u16, Shown>,
    /// Answers on channel 0 (and refused attaches), by request id.
    answers: BTreeMap<u64, ServerMsg>,
    /// Answers on terminal channels, by request id.
    channel_answers: BTreeMap<u64, (u16, ServerMsg)>,
    /// An owner's sessions, as its snapshot and every event since say
    /// (each event checked to come with the next seq), and those events.
    listing: Vec<SessionInfo>,
    seq: u64,
    changes: Vec<Change>,
    /// The protocol version it said hello in: what it is sent is read in
    /// that version's shape.
    version: u32,
    /// How many times it was told who has access changed (`AccessChanged`).
    accesses: usize,
    /// Messages it couldn't read in its version, passed over as its client
    /// does: none, from a daemon that keeps from it what it can't read.
    unreadable: usize,
}

impl Client {
    async fn connect(daemon: &Arc<Daemon>, name: &str, role: Role) -> Client {
        Client::connect_with(daemon, name, role, None).await
    }

    /// A connection proving `key`, let in as this machine's trust store
    /// says (as the network transport hands it over): a device is an owner
    /// of the machine and subscribes; a member has the `role` its trust
    /// entry gives it in its sessions.
    async fn keyed(daemon: &Arc<Daemon>, name: &str, key: &PublicKey, role: Role) -> Client {
        let admission = daemon.admit(key).expect("a key the trust store lets in");
        Client::connect_with(daemon, name, role, Some(admission)).await
    }

    async fn connect_with(daemon: &Arc<Daemon>, name: &str, role: Role, admission: Option<Admission>) -> Client {
        Client::connect_speaking(daemon, name, role, admission, PROTOCOL_VERSION).await
    }

    /// A client of an older version, `version`: it says hello in it and
    /// reads what it is sent in that version's shape, byte for byte.
    async fn connect_speaking(
        daemon: &Arc<Daemon>,
        name: &str,
        role: Role,
        admission: Option<Admission>,
        version: u32,
    ) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        let grants = match admission {
            Some(admission) => {
                tokio::spawn(daemon.clone().serve_admitted(r, w, admission));
                None
            }
            None => {
                let grants = (role != Role::Owner).then(SessionGrants::default);
                let grant = grants.clone().map_or(Grant::Machine, Grant::Sessions);
                tokio::spawn(daemon.clone().serve(r, w, grant));
                grants
            }
        };
        let (r, w) = tokio::io::split(ours);
        let mut c = Client {
            id: 0,
            daemon: daemon.clone(),
            role,
            grants,
            rd: proto::reader(r),
            wr: proto::writer(w),
            next_id: 1,
            channels: BTreeMap::new(),
            answers: BTreeMap::new(),
            channel_answers: BTreeMap::new(),
            listing: Vec::new(),
            seq: 0,
            changes: Vec::new(),
            version,
            unreadable: 0,
            accesses: 0,
        };
        proto::send_hello(&mut c.wr, &Hello { version, name: name.into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(w)) => c.id = w.client_id,
            other => panic!("expected Welcome, got {other:?}"),
        }
        if role == Role::Owner {
            c.subscribe().await;
        }
        c
    }

    /// Subscribe (again): its listing is a fresh snapshot, returned.
    async fn subscribe(&mut self) -> Vec<SessionInfo> {
        match self.request(|id| ClientMsg::Subscribe { id, session: None, after: None }).await {
            ServerMsg::Snapshot { sessions, .. } => sessions,
            other => panic!("expected a snapshot, got {other:?}"),
        }
    }

    fn fresh_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    async fn send_on(&mut self, channel: u16, msg: ClientMsg) {
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    /// Read one message and note what it shows.
    async fn read(&mut self) {
        let frame = timeout(WAIT, proto::recv_frame(&mut self.rd))
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for the daemon; the listing is {:#?}", self.listing))
            .unwrap()
            .expect("the daemon hung up");
        self.took(&frame).await;
    }

    /// Note what one frame shows, read as its version reads it. A message
    /// an older version can't read is passed over, as its client does.
    async fn took(&mut self, frame: &[u8]) {
        let (channel, msg) = match proto::decode_server_on(frame, self.version) {
            Ok(got) => got,
            Err(e) if self.version < PROTOCOL_VERSION => {
                self.unreadable += 1;
                return eprintln!("version {}: {e:#}", self.version);
            }
            Err(e) => panic!("{e:#}"),
        };
        if let (true, ServerMsg::Presence(_)) = (self.version < PROTOCOL_VERSION, &msg) {
            let shaped = proto::encode_server_on(channel, &msg, self.version).unwrap();
            assert_eq!(shaped, frame, "a presence in version {}'s shape, byte for byte", self.version);
        }
        self.note(channel, msg).await;
    }

    /// Note what one message shows.
    async fn note(&mut self, channel: u16, msg: ServerMsg) {
        let credited = msg.credited();
        if credited > 0 {
            self.send_on(channel, ClientMsg::Credit { bytes: u32::try_from(credited).unwrap() }).await;
        }
        if channel == 0 {
            match &msg {
                ServerMsg::Snapshot { seq, sessions, .. } => (self.listing, self.seq) = (sessions.clone(), *seq),
                ServerMsg::Event { seq, change } => {
                    assert_eq!(*seq, self.seq + 1, "events come in order, none missing: {change:?}");
                    self.seq = *seq;
                    change.apply(&mut self.listing);
                    self.changes.push(change.clone());
                }
                _ => {}
            }
            if let ServerMsg::AccessChanged = msg {
                self.accesses += 1;
            }
            if let Some(id) = msg.id() {
                self.answers.insert(id, msg);
            }
            return;
        }
        if let ServerMsg::Attached { id, terminal, .. } = &msg {
            let id = *id;
            self.channels.insert(channel, Shown { address: terminal.clone(), ..Shown::default() });
            self.answers.insert(id, msg.clone());
        }
        let Some(shown) = self.channels.get_mut(&channel) else { return };
        match msg {
            ServerMsg::Attached { screen, .. } => shown.seen.push_str(&String::from_utf8_lossy(&screen)),
            ServerMsg::Output(b) | ServerMsg::Screen(b) => shown.seen.push_str(&String::from_utf8_lossy(&b)),
            ServerMsg::Presence(p) => {
                shown.drivers.push(p.driver);
                shown.lookers.push(p.members.iter().filter(|m| m.looking).map(|m| m.id).collect());
                shown.askers.push(p.members.iter().filter(|m| m.asking).map(|m| m.id).collect());
                shown.presence = Some(p);
            }
            ServerMsg::ControlRequested { by } => shown.asked_by.push(by),
            ServerMsg::AskEnded { outcome } => shown.ask_ended.push(outcome),
            ServerMsg::AskWithdrawn { by, outcome } => shown.withdrawn.push((by, outcome)),
            ServerMsg::Closed => shown.closed = true,
            ServerMsg::Exited { .. } | ServerMsg::Lost => shown.ended = true,
            ServerMsg::ControlMoved(m) => shown.moved.push(m),
            ServerMsg::Notice(n) => shown.notices.push(n),
            ServerMsg::Error { id: None, message } => shown.worded.push(message),
            ServerMsg::Done { id } => {
                self.channel_answers.insert(id, (channel, ServerMsg::Done { id }));
            }
            ServerMsg::Error { id: Some(id), message } => {
                self.channel_answers.insert(id, (channel, ServerMsg::Error { id: Some(id), message }));
            }
            ServerMsg::Refused { id, refusal } => {
                self.channel_answers.insert(id, (channel, ServerMsg::Refused { id, refusal }));
            }
            _ => {}
        }
    }

    /// Send `ask` (given a fresh id) on channel 0 and wait for its answer.
    async fn request(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        let id = self.fresh_id();
        self.send_on(0, ask(id)).await;
        loop {
            if let Some(answer) = self.answers.remove(&id) {
                return answer;
            }
            self.read().await;
        }
    }

    /// Attach `address`: the channel it is on.
    async fn attach(&mut self, address: &str) -> u16 {
        if let Some(grants) = &self.grants {
            let session = address.split('/').next().unwrap();
            grants.give(self.daemon.session_id(session).expect("no such session to be granted"), self.role);
        }
        let terminal = address.to_string();
        match self.request(|id| ClientMsg::Attach { id, terminal, cols: 80, rows: 24 }).await {
            ServerMsg::Attached { .. } => {}
            other => panic!("{address} wasn't attached: {other:?}"),
        }
        let (n, _) = self.channels.iter().rev().find(|(_, s)| s.address == address && !s.closed).unwrap();
        *n
    }

    /// Send a terminal's request (given a fresh id) on `channel`: `Ok` if
    /// it was done, the refusal's message if not.
    async fn control(&mut self, channel: u16, ask: impl FnOnce(u64) -> ClientMsg) -> Result<(), String> {
        let id = self.fresh_id();
        self.send_on(channel, ask(id)).await;
        loop {
            if let Some((on, answer)) = self.channel_answers.remove(&id) {
                assert_eq!(on, channel, "answered on the channel it came on");
                return match answer {
                    ServerMsg::Done { .. } => Ok(()),
                    ServerMsg::Error { message, .. } => Err(message),
                    // A refusal as a value, in this test's
                    // words: the daemon's own to an older client.
                    ServerMsg::Refused { refusal: proto::Refusal::NotNow { by, seconds }, .. } => {
                        Err(format!("{} said not now: ask again in {seconds} s", by.name))
                    }
                    other => panic!("{other:?}"),
                };
            }
            self.read().await;
        }
    }

    async fn take(&mut self, channel: u16) -> Result<(), String> {
        self.control(channel, |id| ClientMsg::TakeControl { id }).await
    }

    async fn give(&mut self, channel: u16, to: u64) -> Result<(), String> {
        self.control(channel, |id| ClientMsg::GiveControl { id, to }).await
    }

    async fn resize(&mut self, channel: u16, cols: u16, rows: u16) {
        self.control(channel, |id| ClientMsg::Resize { id, cols, rows }).await.unwrap();
    }

    /// Say whether it looks at the terminal on `channel` now.
    async fn looks(&mut self, channel: u16, looking: bool) {
        self.send_on(channel, ClientMsg::Looking { looking }).await;
    }

    /// Read whatever comes for `d`, then stop.
    async fn read_for(&mut self, d: Duration) {
        let until = tokio::time::Instant::now() + d;
        while tokio::time::Instant::now() < until {
            let left = until - tokio::time::Instant::now();
            let Ok(got) = timeout(left, proto::recv_frame(&mut self.rd)).await else { return };
            let frame = got.unwrap().expect("the daemon hung up");
            self.took(&frame).await;
        }
    }

    /// A barrier on the terminal of `channel`, which runs `cat` and this
    /// client drives: it types a mark no one typed before and reads until
    /// `cat` has sent it back. A terminal's watchers are sent what happens
    /// to it in order, so anything it was to send them before the mark (a
    /// presence, an ask, a notice) has come once the mark has; each other
    /// watcher waits for it with `until_seen`. The mark.
    async fn marks(&mut self, channel: u16) -> String {
        static MARKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let mark = format!("mark-{}.", MARKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        self.until_drives(channel, true).await;
        self.types(channel, &mark).await;
        self.until_seen(channel, &mark).await;
        mark
    }

    async fn types(&mut self, channel: u16, text: &str) {
        self.send_on(channel, ClientMsg::Input(text.as_bytes().to_vec().into())).await;
    }

    async fn close(&mut self, channel: u16) {
        self.send_on(channel, ClientMsg::Close).await;
        while !self.channels[&channel].closed {
            self.read().await;
        }
    }

    /// Read until channel `channel` shows what `cond` wants.
    async fn until(&mut self, channel: u16, mut cond: impl FnMut(&Shown) -> bool) {
        while !cond(&self.channels[&channel]) {
            self.read().await;
        }
    }

    async fn until_seen(&mut self, channel: u16, text: &str) {
        self.until(channel, |s| s.seen.contains(text)).await;
    }

    async fn until_driver(&mut self, channel: u16, driver: Option<u64>) {
        self.until(channel, |s| s.presence.as_ref().is_some_and(|p| p.driver == driver)).await;
    }

    async fn until_size(&mut self, channel: u16, size: (u16, u16)) {
        self.until(channel, |s| s.presence.as_ref().is_some_and(|p| (p.cols, p.rows) == size)).await;
    }

    fn seen(&self, channel: u16) -> &str {
        &self.channels[&channel].seen
    }

    fn presence(&self, channel: u16) -> &Presence {
        self.channels[&channel].presence.as_ref().expect("no presence yet")
    }

    /// Read until its listing (an owner's: the snapshot and the events
    /// since) satisfies `cond`.
    async fn until_listed(&mut self, cond: impl Fn(&[SessionInfo]) -> bool) {
        while !cond(&self.listing) {
            self.read().await;
        }
    }

    /// Read until its listing equals a fresh snapshot, taken now on a
    /// connection of its own (in no session, so it changes nothing): once
    /// everything asked so far is answered, the events this owner has been
    /// sent add up to what the daemon says now. That listing.
    async fn settled(&mut self) -> Vec<SessionInfo> {
        let fresh = Client::connect(&self.daemon, "observer", Role::Owner).await.listing;
        self.until_listed(|l| l == fresh.as_slice()).await;
        fresh
    }

    /// `session` as this owner's events have it, once settled.
    async fn session(&mut self, session: &str) -> SessionInfo {
        let listing = self.settled().await;
        listing.into_iter().find(|s| s.name == session).unwrap_or_else(|| panic!("no {session} listed"))
    }

    /// Who drives each of `session`'s terminals, in order, once settled.
    async fn drivers(&mut self, session: &str) -> Vec<Option<u64>> {
        drivers(&self.session(session).await)
    }

    /// A round trip on this connection: once answered, the daemon has
    /// dealt with everything sent before it (input, sizes, control).
    /// (`Status`: answered, or refused for anyone but the machine's owner.)
    async fn round_trip(&mut self) {
        self.request(|id| ClientMsg::Status { id }).await;
    }

    /// Send a request on channel 0 and expect it refused.
    async fn refused(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> String {
        match self.request(ask).await {
            ServerMsg::Error { message, .. } => message,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}

/// A session (`session`) with two terminals running `cat`, `session/1` and
/// `session/2`, started by `owner`.
async fn two_terminals(owner: &mut Client) -> (String, String) {
    let command = Some(vec!["cat".to_string()]);
    let create = |id| ClientMsg::Create {
        id,
        name: None,
        command,
        cwd: Some("/".into()),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal: one, .. } = owner.request(create).await else { panic!("not created") };
    let session = one.split('/').next().unwrap().to_string();
    let command = Some(vec!["cat".to_string()]);
    let start = |id| ClientMsg::Start {
        id,
        session,
        name: None,
        command,
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal: two, .. } = owner.request(start).await else { panic!("not started") };
    (one, two)
}

/// End every terminal of `session`.
async fn end(owner: &mut Client, session: &str) {
    let session = session.to_string();
    let answer = owner.request(|id| ClientMsg::KillAll { id, session }).await;
    assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
}

/// End every terminal of `session`, wait until each is listed as exited, then
/// remove them all: the session goes with its last.
async fn end_and_remove(owner: &mut Client, session: &str) {
    end(owner, session).await;
    let exited = |t: &yori_proto::TerminalInfo| matches!(t.state, yori_proto::TerminalState::Exited { .. });
    owner.until_listed(|l| l.iter().filter(|s| s.name == session).all(|s| s.terminals.iter().all(exited))).await;
    let ids: Vec<u64> = owner.listing.iter().filter(|s| s.name == session).flat_map(ids).collect();
    for t in ids {
        let terminal = yori_proto::id_address(t);
        let answer = owner.request(|id| ClientMsg::Remove { id, terminal }).await;
        assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    }
}

/// The terminal ids of `session`, by number.
fn ids(s: &SessionInfo) -> Vec<u64> {
    s.terminals.iter().map(|t| t.id).collect()
}

/// Who drives each of the session's terminals, in order, as its members say.
fn drivers(s: &SessionInfo) -> Vec<Option<u64>> {
    s.terminals.iter().map(|t| s.driver_of(t.id).map(|m| m.id)).collect()
}

fn member(s: &SessionInfo, id: u64) -> &MemberInfo {
    s.member(id).unwrap_or_else(|| panic!("{id} isn't a member of {}: {:?}", s.name, s.members))
}

#[tokio::test]
async fn two_members_drive_two_terminals_and_each_ones_keys_reach_only_their_own() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut bob = Client::connect(&d, "bob", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await; // nobody drives one: she does
    let b2 = bob.attach(&two).await; // nobody drives two: he does
    let a2 = alice.attach(&two).await;
    let b1 = bob.attach(&one).await;
    bob.until_driver(b1, Some(alice.id)).await;
    alice.until_driver(a2, Some(bob.id)).await;
    alice.until_driver(a1, Some(alice.id)).await;
    bob.until_driver(b2, Some(bob.id)).await;

    // Keys into the terminal the other drives are dropped.
    bob.types(b1, "bob-into-one\r").await;
    alice.types(a2, "alice-into-two\r").await;
    bob.round_trip().await;
    alice.round_trip().await;
    alice.types(a1, "alice-into-one\r").await;
    bob.types(b2, "bob-into-two\r").await;
    bob.until_seen(b1, "alice-into-one").await;
    alice.until_seen(a2, "bob-into-two").await;
    alice.until_seen(a1, "alice-into-one").await;
    bob.until_seen(b2, "bob-into-two").await;
    for seen in [alice.seen(a1), bob.seen(b1)] {
        assert!(!seen.contains("bob-into-one") && !seen.contains("two"), "one shows only alice's keys: {seen:?}");
    }
    for seen in [alice.seen(a2), bob.seen(b2)] {
        assert!(!seen.contains("alice-into-two") && !seen.contains("one"), "two shows only bob's keys: {seen:?}");
    }
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn one_member_drives_two_terminals_at_once() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Editor).await;
    let mut owner = Client::connect(&d, "owner", Role::Owner).await;
    let (one, two) = two_terminals(&mut owner).await;
    let a1 = alice.attach(&one).await;
    let a2 = alice.attach(&two).await;
    alice.until_driver(a1, Some(alice.id)).await;
    alice.until_driver(a2, Some(alice.id)).await;
    // Someone attaching later watches both.
    let o1 = owner.attach(&one).await;
    let o2 = owner.attach(&two).await;
    owner.until_driver(o1, Some(alice.id)).await;
    owner.until_driver(o2, Some(alice.id)).await;
    alice.types(a1, "first-terminal\r").await;
    alice.types(a2, "second-terminal\r").await;
    owner.until_seen(o1, "first-terminal").await;
    owner.until_seen(o2, "second-terminal").await;
    assert!(!owner.seen(o1).contains("second-terminal"), "{:?}", owner.seen(o1));
    assert!(!owner.seen(o2).contains("first-terminal"), "{:?}", owner.seen(o2));
    let s = owner.session("session").await;
    assert_eq!(member(&s, alice.id).driving, ids(&s), "she drives both");
    assert_eq!(member(&s, owner.id).driving, Vec::<u64>::new());
    end(&mut owner, "session").await;
}

#[tokio::test]
async fn each_terminal_follows_its_own_drivers_size() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut bob = Client::connect(&d, "bob", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let b2 = bob.attach(&two).await;
    let a2 = alice.attach(&two).await;
    let b1 = bob.attach(&one).await;
    alice.resize(a1, 100, 30).await;
    bob.resize(b2, 90, 20).await;
    // A watcher's window changes neither.
    alice.resize(a2, 60, 15).await;
    bob.resize(b1, 70, 18).await;
    alice.until_size(a1, (100, 30)).await;
    bob.until_size(b2, (90, 20)).await;
    let s = alice.session("session").await;
    let sizes: Vec<(u16, u16)> = s.terminals.iter().map(|t| (t.cols, t.rows)).collect();
    assert_eq!(sizes, [(100, 30), (90, 20)]);
    bob.until_size(b1, (100, 30)).await;
    alice.until_size(a2, (90, 20)).await;

    // Handing one over makes it its new driver's size; the other keeps its own.
    alice.give(a1, bob.id).await.unwrap();
    alice.until_size(a1, (70, 18)).await;
    let s = alice.session("session").await;
    let sizes: Vec<(u16, u16)> = s.terminals.iter().map(|t| (t.cols, t.rows)).collect();
    assert_eq!(sizes, [(70, 18), (90, 20)]);
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn closing_a_channel_stops_driving_that_terminal_only() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut vera = Client::connect(&d, "vera", Role::Viewer).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let a2 = alice.attach(&two).await;
    let v1 = vera.attach(&one).await;
    let v2 = vera.attach(&two).await;
    vera.until_driver(v1, Some(alice.id)).await;
    vera.until_driver(v2, Some(alice.id)).await;

    alice.close(a1).await;
    vera.until_driver(v1, None).await;
    // She still drives the other: her keys reach it.
    alice.types(a2, "still-driving-two\r").await;
    vera.until_seen(v2, "still-driving-two").await;
    assert_eq!(vera.presence(v2).driver, Some(alice.id));
    // She is still in the session, watching only the other.
    let s = alice.session("session").await;
    let ids = ids(&s);
    assert_eq!(member(&s, alice.id).watching, [ids[1]]);
    assert_eq!(member(&s, alice.id).driving, [ids[1]]);
    let p = vera.presence(v1);
    let her = p.member(alice.id).expect("she is still a member of the session");
    assert!(!her.watching && !her.driving, "{p:?}");
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn leave_closes_every_channel_in_the_session_and_no_other() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    // Another session, with one terminal.
    let command = Some(vec!["cat".to_string()]);
    let create = |id| ClientMsg::Create {
        id,
        name: None,
        command,
        cwd: Some("/".into()),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal: other, .. } = alice.request(create).await else { panic!() };
    assert_eq!(other, "session-2/1");
    let k1 = kai.attach(&one).await;
    let k2 = kai.attach(&two).await;
    let k3 = kai.attach(&other).await;
    let a1 = alice.attach(&one).await;
    alice.until_driver(a1, Some(kai.id)).await;

    let answer = kai.request(|id| ClientMsg::Leave { id, session: "session".into() }).await;
    assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    // Both its channels there were closed before the answer came; the other session's wasn't.
    assert!(kai.channels[&k1].closed && kai.channels[&k2].closed);
    assert!(!kai.channels[&k3].closed);
    alice.until_driver(a1, None).await;
    alice.until(a1, |s| s.presence.as_ref().is_some_and(|p| p.member(kai.id).is_none())).await;
    let s = alice.session("session").await;
    assert!(s.member(kai.id).is_none(), "{:?}", s.members);
    assert!(alice.changes.contains(&Change::MemberLeft { session: s.id, member: kai.id }), "{:?}", alice.changes);
    assert_eq!(drivers(&s), [None, None]);
    // Still a member of the other, driving its terminal.
    let s = alice.session("session-2").await;
    assert_eq!(member(&s, kai.id).driving, ids(&s));
    kai.types(k3, "still-in-the-other\r").await;
    kai.until_seen(k3, "still-in-the-other").await;
    // Their numbers are free again: the next attach takes the lowest.
    assert_eq!(kai.attach(&two).await, k1);
    // Leaving a session one isn't in is done too, and changes nothing.
    let mut olga = Client::connect(&d, "olga", Role::Owner).await;
    // Once what runs there is known (its output asked for a read), so the
    // listing changes only by what olga does.
    let known =
        |l: &[SessionInfo]| l.iter().filter(|s| s.name == "session-2").all(|s| s.terminals[0].program.is_some());
    alice.until_listed(known).await;
    let before = alice.session("session-2").await;
    let answer = olga.request(|id| ClientMsg::Leave { id, session: "session-2".into() }).await;
    assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    assert_eq!(alice.session("session-2").await, before);

    // Hanging up leaves every session, closing everything.
    drop(kai);
    let a3 = alice.attach(&other).await;
    let me = alice.id;
    let kai_gone = move |s: &Shown| s.presence.as_ref().is_some_and(|p| p.members.iter().all(|m| m.id == me));
    alice.until(a3, kai_gone).await;
    for session in [alice.session("session").await, alice.session("session-2").await] {
        assert_eq!(session.members.iter().map(|m| m.id).collect::<Vec<_>>(), [alice.id], "{session:?}");
    }
    end(&mut alice, "session").await;
    end(&mut alice, "session-2").await;
}

#[tokio::test]
async fn asking_handing_over_and_taking_work_per_terminal() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut mia = Client::connect(&d, "mia", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let m2 = mia.attach(&two).await; // nobody drives two: mia does
    let a2 = alice.attach(&two).await;
    let k1 = kai.attach(&one).await;
    let k2 = kai.attach(&two).await;
    kai.until_driver(k1, Some(alice.id)).await;
    kai.until_driver(k2, Some(mia.id)).await;

    // An editor asks for one: only its driver is asked, on that terminal's channel.
    kai.take(k1).await.unwrap();
    alice.until(a1, |s| s.asked_by == [kai.id]).await;
    assert_eq!(alice.drivers("session").await, [Some(alice.id), Some(mia.id)], "asking doesn't move control");
    assert!(mia.channels[&m2].asked_by.is_empty(), "asked about the other terminal");
    // The driver hands that one over; mia still drives the other.
    alice.give(a1, kai.id).await.unwrap();
    alice.until_driver(a1, Some(kai.id)).await;
    assert_eq!(alice.drivers("session").await, [Some(kai.id), Some(mia.id)]);
    // An owner takes the other without asking; the first stays with kai.
    alice.take(a2).await.unwrap();
    kai.until_driver(k2, Some(alice.id)).await;
    assert_eq!(alice.drivers("session").await, [Some(kai.id), Some(alice.id)]);
    assert!(mia.channels[&m2].asked_by.is_empty(), "an owner takes, never asks");
    // Handing back is per terminal too.
    kai.control(k1, |id| ClientMsg::ReleaseControl { id }).await.unwrap();
    alice.until_driver(a1, None).await;
    assert_eq!(alice.drivers("session").await, [None, Some(alice.id)]);
    // Nobody drives the first: an editor who asks gets it at once.
    kai.take(k1).await.unwrap();
    alice.until_driver(a1, Some(kai.id)).await;
    let s = alice.session("session").await;
    let ids = ids(&s);
    assert_eq!(member(&s, kai.id).driving, [ids[0]]);
    assert_eq!(member(&s, alice.id).driving, [ids[1]]);
    assert_eq!(member(&s, mia.id).driving, Vec::<u64>::new());
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn a_viewer_can_never_drive_any_terminal() {
    let d = Daemon::new();
    let mut owner = Client::connect(&d, "owner", Role::Owner).await;
    let mut vera = Client::connect(&d, "vera", Role::Viewer).await;
    let (one, two) = two_terminals(&mut owner).await;
    // First to attach a terminal nobody drives, she still only watches.
    let v1 = vera.attach(&one).await;
    let v2 = vera.attach(&two).await;
    vera.until(v1, |s| s.presence.is_some()).await;
    assert_eq!(vera.presence(v1).driver, None);
    for channel in [v1, v2] {
        let e = vera.take(channel).await.unwrap_err();
        assert!(e.contains("viewers can't drive"), "{e}");
        let e = vera.give(channel, vera.id).await.unwrap_err();
        assert!(e.contains("only the driver or an owner"), "{e}");
    }
    // Not even when handed it.
    let o1 = owner.attach(&one).await;
    owner.until_driver(o1, Some(owner.id)).await;
    let e = owner.give(o1, vera.id).await.unwrap_err();
    assert_eq!(e, "vera is a viewer");
    vera.types(v1, "from-vera\r").await;
    vera.round_trip().await;
    owner.types(o1, "from-owner\r").await;
    vera.until_seen(v1, "from-owner").await;
    assert!(!vera.seen(v1).contains("from-vera"), "{:?}", vera.seen(v1));
    let s = owner.session("session").await;
    assert_eq!(member(&s, vera.id).driving, Vec::<u64>::new());
    assert_eq!(member(&s, vera.id).watching, ids(&s));
    end(&mut owner, "session").await;
}

#[tokio::test]
async fn an_editor_asks_the_driver_and_takes_only_a_terminal_nobody_drives() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let k1 = kai.attach(&one).await;
    let k2 = kai.attach(&two).await;
    kai.until_driver(k1, Some(alice.id)).await;
    kai.until_driver(k2, Some(kai.id)).await; // nobody drove it
    kai.take(k1).await.unwrap();
    alice.until(a1, |s| s.asked_by == [kai.id]).await;
    assert_eq!(alice.drivers("session").await, [Some(alice.id), Some(kai.id)], "asked, not taken");
    // An editor can't hand over a terminal they don't drive.
    let e = kai.give(k1, kai.id).await.unwrap_err();
    assert!(e.contains("only the driver or an owner"), "{e}");
    // But may hand over the one they drive.
    let a2 = alice.attach(&two).await;
    kai.give(k2, alice.id).await.unwrap();
    alice.until_driver(a2, Some(alice.id)).await;
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn refusals_change_nothing() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut vera = Client::connect(&d, "vera", Role::Viewer).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let k1 = kai.attach(&one).await;
    let k2 = kai.attach(&two).await;
    let v1 = vera.attach(&one).await;
    vera.until_driver(v1, Some(alice.id)).await;
    // Every presence has come: two's says vera is in the session.
    kai.until(k2, |s| s.presence.as_ref().is_some_and(|p| p.member(vera.id).is_some())).await;
    let before = alice.session("session").await;
    let told = alice.changes.len();
    let presences = (vera.presence(v1).clone(), kai.presence(k2).clone());

    assert!(vera.take(v1).await.is_err());
    assert!(vera.give(v1, vera.id).await.is_err());
    assert!(kai.give(k1, kai.id).await.is_err(), "kai doesn't drive it");
    assert!(alice.give(a1, vera.id).await.is_err(), "a viewer can't be handed it");
    assert!(alice.give(a1, 999_999).await.is_err(), "nobody by that id watches it");
    assert!(kai.give(k2, alice.id).await.is_err(), "alice doesn't watch two");
    let e = kai.control(k1, |id| ClientMsg::Resize { id, cols: 0, rows: 5 }).await.unwrap_err();
    assert!(e.contains("at least one column"), "{e}");
    let e = vera.refused(|id| ClientMsg::Leave { id, session: "nowhere".into() }).await;
    assert_eq!(e, "no session called \"nowhere\"");

    alice.round_trip().await;
    kai.round_trip().await;
    vera.round_trip().await;
    assert_eq!(alice.session("session").await, before, "the member list is as it was");
    assert_eq!((vera.presence(v1).clone(), kai.presence(k2).clone()), presences, "and so are the presences");
    // No refusal was an event: the next one alice is sent is her own resize.
    alice.resize(a1, 81, 24).await;
    alice.until_listed(|l| l[0].terminals[0].cols == 81).await;
    assert!(
        matches!(&alice.changes[told..], [Change::Terminal { terminal, .. }] if terminal.cols == 81),
        "{:?}",
        &alice.changes[told..]
    );
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn a_member_with_no_grant_for_a_session_cant_join_attach_or_leave_it() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let (one, _) = two_terminals(&mut alice).await;
    // Kai's grant gives him nothing in it (he never attached, so the
    // harness never granted him the session).
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let missing = "no session called \"session\"";
    let e = kai.refused(|id| ClientMsg::Join { id, session: "session".into() }).await;
    assert_eq!(e, missing);
    let e = kai.refused(|id| ClientMsg::Leave { id, session: "session".into() }).await;
    assert_eq!(e, missing);
    let terminal = one.clone();
    let e = kai.refused(|id| ClientMsg::Attach { id, terminal, cols: 80, rows: 24 }).await;
    assert!(e.starts_with(missing), "{e}");
    let s = alice.session("session").await;
    assert!(s.member(kai.id).is_none(), "{:?}", s.members);
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn the_member_list_and_presence_say_who_watches_and_drives_each_terminal() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut vera = Client::connect(&d, "vera", Role::Viewer).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let k2 = kai.attach(&two).await;
    let v1 = vera.attach(&one).await;
    vera.until_driver(v1, Some(alice.id)).await;
    kai.until_driver(k2, Some(kai.id)).await;
    // Bob joins the session and watches nothing.
    let mut bob = Client::connect(&d, "bob", Role::Owner).await;
    let ServerMsg::Joined { session: joined, .. } =
        bob.request(|id| ClientMsg::Join { id, session: "session".into() }).await
    else {
        panic!("bob wasn't joined")
    };
    let ids = ids(&joined);
    let state = |s: &SessionInfo, id: u64| (member(s, id).watching.clone(), member(s, id).driving.clone());
    assert_eq!(state(&joined, alice.id), (vec![ids[0]], vec![ids[0]]));
    assert_eq!(state(&joined, kai.id), (vec![ids[1]], vec![ids[1]]));
    assert_eq!(state(&joined, vera.id), (vec![ids[0]], vec![]));
    assert_eq!(state(&joined, bob.id), (vec![], vec![]));
    assert_eq!(member(&joined, vera.id).role, Role::Viewer);
    // Each terminal's presence lists the whole session, with whether each
    // member watches and drives that terminal.
    // Members are listed by id, which is random: compared as sets.
    let flags = |p: &Presence| -> Vec<(String, bool, bool)> {
        let mut f: Vec<_> = p.members.iter().map(|m| (m.name.clone(), m.watching, m.driving)).collect();
        f.sort();
        f
    };
    let has_bob = |s: &Shown| s.presence.as_ref().is_some_and(|p| p.member(bob.id).is_some());
    alice.until(a1, has_bob).await;
    kai.until(k2, has_bob).await;
    let one_says = [("alice", true, true), ("kai", false, false), ("vera", true, false), ("bob", false, false)];
    let two_says = [("alice", false, false), ("kai", true, true), ("vera", false, false), ("bob", false, false)];
    let named = |says: &[(&str, bool, bool)]| -> Vec<(String, bool, bool)> {
        let mut n: Vec<_> = says.iter().map(|(n, w, d)| (n.to_string(), *w, *d)).collect();
        n.sort();
        n
    };
    assert_eq!(flags(alice.presence(a1)), named(&one_says));
    assert_eq!(flags(kai.presence(k2)), named(&two_says));
    // The listing's members agree, terminal by terminal.
    let watching = |t: u64| joined.watching(t).map(|m| m.id).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(drivers(&joined), [Some(alice.id), Some(kai.id)]);
    assert_eq!(watching(ids[0]), [alice.id, vera.id].into());
    assert_eq!(watching(ids[1]), [kai.id].into());
    // So do alice's events.
    assert_eq!(alice.session("session").await, joined);

    // Attaching moves bob's state, and the terminal he attached says so.
    let b1 = bob.attach(&one).await;
    let me = bob.id;
    bob.until(b1, |s| s.presence.as_ref().and_then(|p| p.member(me)).is_some_and(|m| m.watching)).await;
    // Bob is another connection of this machine's owners, as alice is: one
    // person, so he drives it with her (D26).
    let s = alice.session("session").await;
    assert_eq!(state(&s, bob.id), (vec![ids[0]], vec![ids[0]]));
    end(&mut alice, "session").await;
}

/// The member's grant gives them `role` in `session` from now on, and
/// they join it again (as an invite changed and accepted would).
async fn regranted(c: &mut Client, session: &str, role: Role) {
    let id = c.daemon.session_id(session).unwrap();
    c.grants.as_ref().expect("a member with a grant of sessions").give(id, role);
    let session = session.to_string();
    let answer = c.request(|id| ClientMsg::Join { id, session }).await;
    assert!(matches!(answer, ServerMsg::Joined { .. }), "{answer:?}");
}

#[tokio::test]
async fn a_driver_whose_role_becomes_viewer_stops_driving_and_cant_take_control() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let k1 = kai.attach(&one).await; // nobody drives it: he does
    let k2 = kai.attach(&two).await;
    let a1 = alice.attach(&one).await;
    alice.until_driver(a1, Some(kai.id)).await;
    kai.until_driver(k2, Some(kai.id)).await;

    regranted(&mut kai, "session", Role::Viewer).await;
    // Every terminal he drove is driven by nobody now, and says he is a viewer.
    let me = kai.id;
    let demoted = move |s: &Shown| {
        s.presence.as_ref().is_some_and(|p| p.driver.is_none() && p.member(me).is_some_and(|m| m.role == Role::Viewer))
    };
    alice.until(a1, demoted).await;
    kai.until(k2, demoted).await;
    assert_eq!(alice.drivers("session").await, [None, None]);
    let e = kai.take(k1).await.unwrap_err();
    assert!(e.contains("viewers can't drive"), "{e}");
    let e = alice.give(a1, kai.id).await.unwrap_err();
    assert_eq!(e, "kai is a viewer");
    kai.types(k1, "from-viewer-kai\r").await;
    kai.round_trip().await;
    alice.take(a1).await.unwrap();
    alice.types(a1, "from-alice\r").await;
    kai.until_seen(k1, "from-alice").await;
    assert!(!kai.seen(k1).contains("from-viewer-kai"), "{:?}", kai.seen(k1));
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn a_viewer_whose_role_becomes_editor_may_drive() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut vera = Client::connect(&d, "vera", Role::Viewer).await;
    let (one, _) = two_terminals(&mut alice).await;
    let v1 = vera.attach(&one).await;
    vera.until(v1, |s| s.presence.is_some()).await;
    assert!(vera.take(v1).await.is_err(), "a viewer");

    regranted(&mut vera, "session", Role::Editor).await;
    // Nobody drives it: as an editor now, she takes it.
    vera.take(v1).await.unwrap();
    vera.until_driver(v1, Some(vera.id)).await;
    assert_eq!(vera.presence(v1).member(vera.id).map(|m| m.role), Some(Role::Editor));
    vera.types(v1, "from-editor-vera\r").await;
    vera.until_seen(v1, "from-editor-vera").await;
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn leave_closes_a_channel_whose_terminal_ended_with_its_session() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let command = Some(vec!["cat".to_string()]);
    let create = |id| ClientMsg::Create {
        id,
        name: None,
        command,
        cwd: Some("/".into()),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal: only, .. } = alice.request(create).await else { panic!() };
    let k1 = kai.attach(&only).await;
    end_and_remove(&mut alice, "session").await;
    kai.until(k1, |s| s.ended).await;
    // Its session went with its last terminal, once it was removed, and
    // its members with it (alice's events say so); his channel waits for
    // `Close`.
    alice.until_listed(|l| l.is_empty()).await;
    assert!(matches!(alice.changes.last(), Some(Change::SessionRemoved { .. })), "{:?}", alice.changes);
    assert!(!kai.channels[&k1].closed);
    let answer = kai.request(|id| ClientMsg::Leave { id, session: "session".into() }).await;
    assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    assert!(kai.channels[&k1].closed, "closed before the answer");
    // Nothing more to tell: alice's listing is still a fresh snapshot's.
    assert!(alice.settled().await.is_empty());
    // Once it is closed, leaving it again is refused like any session that doesn't exist.
    let e = kai.refused(|id| ClientMsg::Leave { id, session: "session".into() }).await;
    assert_eq!(e, "no session called \"session\"");
}

/// `change` says member `who` (as `role`) now watches `watching` and drives `driving`.
fn says(change: &Change, who: u64, role: Role, watching: &[u64], driving: &[u64]) -> bool {
    matches!(change, Change::Member { member, .. }
        if member.id == who && member.role == role && member.watching == watching && member.driving == driving)
}

impl Client {
    /// Read until one of the events since the `from`th satisfies `want`.
    async fn until_told(&mut self, from: usize, want: impl Fn(&Change) -> bool) {
        while !self.changes[from..].iter().any(&want) {
            self.read().await;
        }
    }
}

#[tokio::test]
async fn every_change_of_control_is_an_event_and_the_events_add_up_to_a_fresh_snapshot() {
    let d = Daemon::new();
    // Alice and olga subscribe as they connect, and keep their listings
    // from their events alone. Olga is another connection of this
    // machine's owners: the same person as alice (D26). Mia is an editor.
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut olga = Client::connect(&d, "olga", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut mia = Client::connect(&d, "mia", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await; // nobody drives one: she does
    let k1 = kai.attach(&one).await;
    let k2 = kai.attach(&two).await; // nobody drives two: he does
    let s = alice.session("session").await;
    let (session, t1, t2) = (s.id, s.terminals[0].id, s.terminals[1].id);
    assert_eq!(drivers(&s), [Some(alice.id), Some(kai.id)]);

    // An editor asking is no event; the driver handing over is.
    let from = alice.changes.len();
    kai.take(k1).await.unwrap();
    alice.until(a1, |s| !s.asked_by.is_empty()).await;
    alice.give(a1, kai.id).await.unwrap();
    alice.until_told(from, |c| says(c, kai.id, Role::Editor, &[t1, t2], &[t1, t2])).await;
    let me = alice.id;
    alice.until_told(from, |c| says(c, me, Role::Owner, &[t1], &[])).await;

    // An owner taking control: every connection of hers watching it drives.
    let o1 = olga.attach(&one).await;
    let from = alice.changes.len();
    olga.take(o1).await.unwrap();
    alice.until_told(from, |c| says(c, olga.id, Role::Owner, &[t1], &[t1])).await;
    alice.until_told(from, |c| says(c, me, Role::Owner, &[t1], &[t1])).await;
    alice.until_told(from, |c| says(c, kai.id, Role::Editor, &[t1, t2], &[t2])).await;

    // The driver detaching (both her connections); then an editor taking
    // what nobody drives.
    let from = alice.changes.len();
    olga.close(o1).await;
    alice.close(a1).await;
    alice.until_told(from, |c| says(c, olga.id, Role::Owner, &[], &[])).await;
    alice.until_told(from, |c| says(c, me, Role::Owner, &[], &[])).await;
    kai.take(k1).await.unwrap();
    alice.until_told(from, |c| says(c, kai.id, Role::Editor, &[t1, t2], &[t1, t2])).await;
    // Mia asking is no event either.
    let m1 = mia.attach(&one).await;
    mia.take(m1).await.unwrap();
    kai.until(k1, |s| !s.asked_by.is_empty()).await;

    // His role refreshed to Viewer: he stops driving both, and no event
    // ever shows a Viewer driving.
    let from = alice.changes.len();
    regranted(&mut kai, "session", Role::Viewer).await;
    alice.until_told(from, |c| says(c, kai.id, Role::Viewer, &[t1, t2], &[])).await;
    let viewer_driving = |c: &Change| matches!(c, Change::Member { member, .. } if member.role == Role::Viewer && !member.driving.is_empty());
    assert!(!alice.changes[from..].iter().any(viewer_driving), "{:?}", &alice.changes[from..]);

    // Leaving.
    let from = alice.changes.len();
    let answer = kai.request(|id| ClientMsg::Leave { id, session: "session".into() }).await;
    assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    alice.until_told(from, |c| *c == Change::MemberLeft { session, member: kai.id }).await;
    assert!(kai.channels[&k1].closed && kai.channels[&k2].closed);

    // Both subscribers' listings, built from their events, are a fresh snapshot's.
    let fresh = alice.settled().await;
    assert_eq!(olga.settled().await, fresh);
    let s = &fresh[0];
    let members: std::collections::BTreeSet<u64> = s.members.iter().map(|m| m.id).collect();
    assert_eq!(members, [alice.id, olga.id, mia.id].into());
    assert_eq!(drivers(s), [None, None]);

    // Its terminals ending: the session goes, with every member, for both.
    end_and_remove(&mut alice, "session").await;
    alice.until_told(0, |c| *c == Change::SessionRemoved { session }).await;
    assert!(alice.settled().await.is_empty());
    assert!(olga.settled().await.is_empty());
}

#[tokio::test]
async fn leave_closes_the_channels_of_a_session_that_ends_as_it_is_left() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let command = Some(vec!["cat".to_string()]);
    let create = |id| ClientMsg::Create {
        id,
        name: None,
        command,
        cwd: Some("/".into()),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal: only, .. } = alice.request(create).await else { panic!() };
    let k1 = kai.attach(&only).await;
    // His `Leave` stops before it looks for the session; meanwhile its
    // last terminal ends and the session goes.
    let pause = d.pause_in_leave();
    let id = kai.fresh_id();
    kai.send_on(0, ClientMsg::Leave { id, session: "session".into() }).await;
    pause.reached.notified().await;
    end_and_remove(&mut alice, "session").await;
    alice.until_listed(|l| l.is_empty()).await;
    pause.go.notify_one();
    let answer = loop {
        if let Some(answer) = kai.answers.remove(&id) {
            break answer;
        }
        kai.read().await;
    };
    assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    assert!(kai.channels[&k1].closed, "its channel there closed before the answer");
}

/// Lets an ended terminal go on into leaving its session, even if the test fails.
struct LetGo(Arc<yori_daemon::test_hooks::holds::HoldEnded>);

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.let_go();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_terminal_attached_after_its_program_ended_says_it_exited() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let command = Some(vec!["cat".to_string()]);
    let create = |id| ClientMsg::Create {
        id,
        name: None,
        command,
        cwd: Some("/".into()),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal: only, .. } = alice.request(create).await else { panic!() };
    // Its program ends; it stops before its session has it as exited,
    // still there to attach.
    let hold = LetGo(d.pause_before_removing_ended());
    let terminal = only.clone();
    let answer = alice.request(|id| ClientMsg::Kill { id, terminal }).await;
    assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    hold.0.reached.notified().await;
    let mut kai = Client::connect(&d, "kai", Role::Owner).await;
    let k1 = kai.attach(&only).await;
    kai.until(k1, |s| s.ended).await;
    // Told who is here before that; nobody drives it, not even the first
    // owner to attach it (nothing to type to, no PTY to resize).
    let p = kai.presence(k1);
    assert_eq!(p.driver, None, "{p:?}");
    assert!(p.member(kai.id).is_some_and(|m| m.watching && !m.driving), "{p:?}");
    // Nor can anyone take it, or be handed it: refused, and nothing changes.
    let before = (alice.session("session").await, kai.presence(k1).clone());
    let told = alice.changes.len();
    let e = kai.take(k1).await.unwrap_err();
    assert_eq!(e, format!("{only} has ended: nobody can drive it"));
    let e = kai.give(k1, kai.id).await.unwrap_err();
    assert_eq!(e, format!("{only} has ended: nobody can drive it"));
    kai.round_trip().await;
    assert_eq!((alice.session("session").await, kai.presence(k1).clone()), before);
    assert_eq!(alice.changes.len(), told, "a refusal was an event: {:?}", &alice.changes[told..]);
    drop(hold);
    // It stays listed, exited, and attaching it then says so too.
    let exited = |t: &yori_proto::TerminalInfo| matches!(t.state, yori_proto::TerminalState::Exited { .. });
    alice.until_listed(|l| l.iter().flat_map(|s| &s.terminals).all(exited) && !l.is_empty()).await;
    let mut lee = Client::connect(&d, "lee", Role::Owner).await;
    let l1 = lee.attach(&only).await;
    lee.until(l1, |s| s.ended).await;
}

// Driving is between people, not windows (D26): every connection of this
// machine's owners (its own socket and each key it trusts as a device) types
// into a terminal, the size following the one that last typed, or resized while
// it looks at it; one member's connections are one person too. With other
// people there, one person drives; when the driver goes nobody drives, and the
// first key from anyone watching who may drive takes it and is sent. Nothing is
// held for a connection that dropped. Members here are let in by the trust
// store over in-memory pipes, by key.

/// A private scratch home `/tmp/yori-XXXXXX`, deleted on drop.
struct Scratch(std::path::PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A daemon with a home of its own (so a trust store), its holders in this
/// process. It never listens on the network: only `yori daemon` does.
async fn homed() -> (Scratch, Arc<Daemon>) {
    let mut template = *b"/tmp/yori-XXXXXX\0";
    // SAFETY: a writable NUL-terminated template that outlives the call.
    let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
    let home = Scratch(std::path::PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap()));
    let config = Config::new(Some(home.0.clone()), None, version::info("control"), Launch::InProcess);
    let daemon = Daemon::start(config).await.unwrap();
    (home, daemon)
}

fn new_key() -> PublicKey {
    DeviceKey::generate().unwrap().public()
}

/// `key`, called `name`, has `role` in the session of the terminal at `address`.
async fn trust(d: &Arc<Daemon>, key: &PublicKey, name: &str, address: &str, role: Role) {
    let session = d.session_id(address.split('/').next().unwrap()).unwrap();
    d.trust_member(key, name, session, role).await.unwrap();
}

impl Client {
    /// Who leads the terminal on `channel` once a round trip says the
    /// daemon has dealt with everything sent so far.
    async fn driver_now(&mut self, channel: u16) -> Option<u64> {
        self.round_trip().await;
        self.until(channel, |s| s.presence.is_some()).await;
        self.presence(channel).driver
    }

    /// Whether its own connection drives the terminal on `channel`, as
    /// the latest presence says.
    fn drives(&self, channel: u16) -> bool {
        self.channels[&channel].presence.as_ref().and_then(|p| p.member(self.id)).is_some_and(|m| m.driving)
    }

    async fn until_drives(&mut self, channel: u16, drives: bool) {
        let me = self.id;
        self.until(channel, |s| s.presence.as_ref().and_then(|p| p.member(me)).is_some_and(|m| m.driving == drives))
            .await;
    }
}

#[tokio::test]
async fn every_window_of_this_machines_owners_types_and_the_size_follows_the_last_that_typed() {
    let d = Daemon::new();
    let mut app = Client::connect(&d, "alice", Role::Owner).await;
    let mut window = Client::connect(&d, "alice", Role::Owner).await;
    let (one, _) = two_terminals(&mut app).await;
    let p1 = app.attach(&one).await; // nobody drives it: the owner does, the app leading
    let w1 = window.attach(&one).await;
    window.until_drives(w1, true).await;
    app.until_drives(p1, true).await;
    assert_eq!(window.presence(w1).driver, Some(app.id), "the first to attach leads");
    // A window that only watches would see no `drives`; both do, and both type.
    app.types(p1, "from-the-app\r").await;
    window.until_seen(w1, "from-the-app").await;
    window.types(w1, "from-the-window\r").await;
    app.until_seen(p1, "from-the-window").await;
    // The window typed last: it leads, and the terminal takes its size.
    window.resize(w1, 100, 30).await;
    app.resize(p1, 90, 20).await; // the app doesn't lead now, nor look: its size waits
    window.types(w1, "x").await;
    app.until_size(p1, (100, 30)).await;
    assert_eq!(app.driver_now(p1).await, Some(window.id));
    // A resize from the app while it looks at the terminal (its focused
    // pane): it leads, at its size.
    app.looks(p1, true).await;
    app.resize(p1, 91, 21).await;
    window.until_size(w1, (91, 21)).await;
    assert_eq!(window.driver_now(w1).await, Some(app.id));
    // Its keys make it the lead again too, at its own size: the window's
    // resize while not looking moves nothing.
    window.resize(w1, 70, 18).await;
    window.types(w1, "y").await;
    app.until_size(p1, (70, 18)).await;
    let s = app.session("session").await;
    assert_eq!(member(&s, app.id).driving, member(&s, window.id).driving, "both drive it");
    end(&mut app, "session").await;
}

#[tokio::test]
async fn an_owners_new_connection_drives_what_its_dropped_one_drove_with_nothing_held() {
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let (one, _) = two_terminals(&mut alice).await;
    // The owner's app on another device (a key trusted as a device), which
    // drops while driving, then starts again: a new connection.
    let laptop = new_key();
    let add = |id| ClientMsg::TrustAdd { id, key: *laptop.as_bytes(), name: "laptop".into() };
    assert!(matches!(alice.request(add).await, ServerMsg::Trusted { .. }));
    let mut first = Client::keyed(&d, "laptop", &laptop, Role::Owner).await;
    let f1 = first.attach(&one).await;
    first.until_drives(f1, true).await;
    drop(first);
    alice.until_listed(|l| l[0].members.len() == 1).await;
    let mut again = Client::keyed(&d, "laptop", &laptop, Role::Owner).await;
    let a1 = again.attach(&one).await;
    again.until_drives(a1, true).await;
    again.types(a1, "typed-after-starting-again\r").await;
    again.until_seen(a1, "typed-after-starting-again").await;
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn a_members_connections_only_watch_while_the_owner_drives_and_their_keys_go_nowhere() {
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let (one, _) = two_terminals(&mut alice).await;
    let kai = new_key();
    trust(&d, &kai, "kai", &one, Role::Editor).await;
    let a1 = alice.attach(&one).await;
    alice.until_drives(a1, true).await;
    let mut app = Client::keyed(&d, "kai", &kai, Role::Editor).await;
    let mut window = Client::keyed(&d, "kai", &kai, Role::Editor).await;
    let k1 = app.attach(&one).await;
    let w1 = window.attach(&one).await;
    for (c, ch) in [(&mut app, k1), (&mut window, w1)] {
        assert_eq!(c.driver_now(ch).await, Some(alice.id));
        assert!(!c.drives(ch));
        c.types(ch, "kai-typed-while-watching\r").await;
        c.round_trip().await;
    }
    alice.types(a1, "alice-after\r").await;
    app.until_seen(k1, "alice-after").await;
    assert!(!app.seen(k1).contains("kai-typed"), "{:?}", app.seen(k1));
    // Handed control, he drives from both of his windows: one person.
    alice.give(a1, app.id).await.unwrap();
    window.until_drives(w1, true).await;
    window.types(w1, "kai-from-his-other-window\r").await;
    alice.until_seen(a1, "kai-from-his-other-window").await;
    alice.round_trip().await;
    assert!(!alice.drives(a1), "alice watches now");
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn with_the_driver_gone_an_editors_first_key_takes_it_and_is_sent_and_a_viewers_never_does() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut vera = Client::connect(&d, "vera", Role::Viewer).await;
    let (one, _) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let k1 = kai.attach(&one).await;
    let v1 = vera.attach(&one).await;
    alice.until_drives(a1, true).await;
    // The driver goes: nobody drives, nothing is held for her.
    alice.close(a1).await;
    kai.until_driver(k1, None).await;
    // A viewer's key never takes.
    vera.types(v1, "from-vera\r").await;
    vera.round_trip().await;
    assert_eq!(vera.driver_now(v1).await, None);
    // The editor's first key takes it, and is sent.
    kai.types(k1, "kais-first-key\r").await;
    vera.until_seen(v1, "kais-first-key").await;
    vera.until_driver(v1, Some(kai.id)).await;
    assert!(!vera.seen(v1).contains("from-vera"), "{:?}", vera.seen(v1));
    end(&mut alice, "session").await;
}

// Asks: kept by the daemon until handed, turned down,
// cancelled, unanswered, moved on to a new driver, or ended; both sides
// told how; bounded.

/// A daemon whose asks end unanswered after `wait`, its holders in this
/// process, with no home.
async fn asks_wait(wait: Duration) -> Arc<Daemon> {
    let mut config = Config::new(None, None, version::info("control"), Launch::InProcess);
    config.ask_wait = wait;
    Daemon::start(config).await.unwrap()
}

impl Client {
    async fn ask_only(&mut self, channel: u16) -> Result<(), String> {
        self.control(channel, |id| ClientMsg::AskControl { id }).await
    }

    async fn cancel(&mut self, channel: u16) -> Result<(), String> {
        self.control(channel, |id| ClientMsg::CancelAsk { id }).await
    }

    async fn not_now(&mut self, channel: u16, by: u64) -> Result<(), String> {
        self.control(channel, |id| ClientMsg::TurnDown { id, by }).await
    }

    async fn until_ended(&mut self, channel: u16, outcome: AskOutcome) {
        self.until(channel, |s| s.ask_ended.contains(&outcome)).await;
    }

    async fn until_withdrawn(&mut self, channel: u16, by: u64, outcome: AskOutcome) {
        self.until(channel, |s| s.withdrawn.contains(&(by, outcome.clone()))).await;
    }

    /// Who asks to drive the terminal on `channel`, as the latest presence says.
    fn askers(&self, channel: u16) -> Vec<u64> {
        let p = self.channels[&channel].presence.as_ref();
        p.map(|p| p.members.iter().filter(|m| m.asking).map(|m| m.id).collect()).unwrap_or_default()
    }
}

#[tokio::test]
async fn an_ask_is_seen_by_every_watcher_and_ends_handed_turned_down_or_cancelled_both_sides_told() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut vera = Client::connect(&d, "vera", Role::Viewer).await;
    let (one, _) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let k1 = kai.attach(&one).await;
    let v1 = vera.attach(&one).await;
    alice.until_drives(a1, true).await;

    // Asked: the driver is asked, and every watcher sees who asks.
    kai.take(k1).await.unwrap();
    alice.until(a1, |s| s.asked_by == [kai.id]).await;
    let kai_id = kai.id;
    vera.until(v1, |s| s.presence.as_ref().is_some_and(|p| p.member(kai_id).is_some_and(|m| m.asking))).await;
    // Asking again while asking changes nothing: one ask, told once.
    kai.take(k1).await.unwrap();
    alice.marks(a1).await;
    assert_eq!(alice.channels[&a1].asked_by, [kai.id]);

    // Not now: he is told, her card goes, and he may not ask again for 10 s.
    alice.not_now(a1, kai.id).await.unwrap();
    // Who said it, as a value: alice, herself to her.
    kai.until_ended(k1, turned_down_by("alice", false)).await;
    alice.until_withdrawn(a1, kai.id, turned_down_by("alice", true)).await;
    vera.until(v1, |s| s.presence.as_ref().is_some_and(|p| p.member(kai_id).is_some_and(|m| !m.asking))).await;
    let e = kai.take(k1).await.unwrap_err();
    assert!(e.starts_with("alice said not now: ask again in "), "{e}");
    assert!(e.ends_with(" s"), "{e}");
    assert!(vera.askers(v1).is_empty());

    // Cancelled, after another member asks (the wait is his alone).
    let mut mia = Client::connect(&d, "mia", Role::Editor).await;
    let m1 = mia.attach(&one).await;
    mia.take(m1).await.unwrap();
    alice.until(a1, |s| s.asked_by.contains(&mia.id)).await;
    mia.cancel(m1).await.unwrap();
    mia.until_ended(m1, AskOutcome::Cancelled).await;
    alice.until_withdrawn(a1, mia.id, AskOutcome::Cancelled).await;
    let e = mia.cancel(m1).await.unwrap_err();
    assert_eq!(e, format!("you aren't asking to drive {one}"));

    // Handed: her ask again, and the driver hands over.
    mia.take(m1).await.unwrap();
    alice.until(a1, |s| s.asked_by.iter().filter(|b| **b == mia.id).count() == 2).await;
    alice.give(a1, mia.id).await.unwrap();
    mia.until_ended(m1, AskOutcome::Handed).await;
    mia.until_drives(m1, true).await;
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn an_ask_moves_with_driving_and_ends_when_the_asker_goes_or_nobody_drives() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut mia = Client::connect(&d, "mia", Role::Editor).await;
    let (one, _) = two_terminals(&mut alice).await;
    let m1 = mia.attach(&one).await; // nobody drives it: mia does
    let k1 = kai.attach(&one).await;
    let a1 = alice.attach(&one).await;
    mia.until_drives(m1, true).await;

    // Kai asks mia; alice, an owner, takes: his ask is put to her, and he
    // is told it moved.
    kai.take(k1).await.unwrap();
    mia.until(m1, |s| s.asked_by == [kai.id]).await;
    alice.take(a1).await.unwrap();
    kai.until_ended(k1, AskOutcome::Moved { to: alice.id }).await;
    alice.until(a1, |s| s.asked_by == [kai.id]).await;
    assert_eq!(kai.askers(k1), [kai.id], "it stays");

    // The asker detaches: the driver's card goes.
    kai.close(k1).await;
    alice.until_withdrawn(a1, kai.id, AskOutcome::Ended).await;

    // Mia asks; the driver hands back to nobody: every ask ends, and the next
    // key takes it.
    mia.take(m1).await.unwrap();
    alice.until(a1, |s| s.asked_by.contains(&mia.id)).await;
    alice.control(a1, |id| ClientMsg::ReleaseControl { id }).await.unwrap();
    mia.until_ended(m1, AskOutcome::Ended).await;
    mia.until_driver(m1, None).await;
    assert!(mia.askers(m1).is_empty());
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn clients_of_older_versions_read_every_presence_in_their_shape_and_still_drive() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    // Kai's client speaks 17 (no `asking`), Vera's 15 (no `looking` either).
    let mut kai = Client::connect_speaking(&d, "kai", Role::Editor, None, 17).await;
    let mut vera = Client::connect_speaking(&d, "vera", Role::Viewer, None, 15).await;
    let mut mia = Client::connect(&d, "mia", Role::Editor).await;
    let (one, _) = two_terminals(&mut alice).await;
    let k1 = kai.attach(&one).await; // nobody drives it: kai does
    kai.until_drives(k1, true).await;
    let v1 = vera.attach(&one).await;
    let m1 = mia.attach(&one).await;
    let a1 = alice.attach(&one).await;
    alice.looks(a1, true).await;
    kai.types(k1, "from-a-client-of-17\r").await;
    alice.until_seen(a1, "from-a-client-of-17").await;
    vera.until_seen(v1, "from-a-client-of-17").await;
    vera.until_driver(v1, Some(kai.id)).await;
    // Mia asks him: he is asked, and those of this version see who asks.
    mia.take(m1).await.unwrap();
    kai.until(k1, |s| s.asked_by == [mia.id]).await;
    alice.until(a1, |s| s.presence.as_ref().is_some_and(|p| p.members.iter().any(|m| m.asking))).await;
    assert!(kai.askers(k1).is_empty(), "version 17 reads nobody asking");
    // He hands over, as version 17 did.
    kai.give(k1, mia.id).await.unwrap();
    mia.until_drives(m1, true).await;
    kai.until_driver(k1, Some(mia.id)).await;
    vera.until_driver(v1, Some(mia.id)).await;
    assert!(!kai.drives(k1));
    // Whoever looks, version 15 reads nobody looking; 17 reads alice.
    let alice_id = alice.id;
    kai.until(k1, |s| s.lookers.last().is_some_and(|l| l.contains(&alice_id))).await;
    vera.round_trip().await;
    assert!(vera.channels[&v1].lookers.iter().all(Vec::is_empty));
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn an_ask_nobody_answers_ends_unanswered_after_its_wait_on_both_sides() {
    let d = asks_wait(Duration::from_millis(600)).await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let (one, _) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let k1 = kai.attach(&one).await;
    alice.until_drives(a1, true).await;
    let asked = std::time::Instant::now();
    kai.take(k1).await.unwrap();
    kai.until_ended(k1, AskOutcome::Unanswered).await;
    alice.until_withdrawn(a1, kai.id, AskOutcome::Unanswered).await;
    assert!(asked.elapsed() >= Duration::from_millis(600), "ended before its wait: {:?}", asked.elapsed());
    assert!(kai.askers(k1).is_empty());
    // Not turned down: he may ask again at once.
    kai.take(k1).await.unwrap();
    alice.until(a1, |s| s.asked_by.len() == 2).await;
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn ask_refusals_and_bounds() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut vera = Client::connect(&d, "vera", Role::Viewer).await;
    let (one, _) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let k1 = kai.attach(&one).await;
    let v1 = vera.attach(&one).await;
    alice.until_drives(a1, true).await;
    // A viewer can't ask; nobody but the driver says not now; a cancel of
    // no ask is refused.
    assert_eq!(vera.take(v1).await.unwrap_err(), "viewers can't drive");
    assert_eq!(vera.ask_only(v1).await.unwrap_err(), "viewers can't drive");
    kai.take(k1).await.unwrap();
    assert_eq!(vera.not_now(v1, kai.id).await.unwrap_err(), "only the driver can say not now");
    assert_eq!(kai.not_now(k1, kai.id).await.unwrap_err(), "only the driver can say not now");
    assert_eq!(alice.not_now(a1, vera.id).await.unwrap_err(), format!("vera isn't asking to drive {one}"));
    assert_eq!(vera.cancel(v1).await.unwrap_err(), format!("you aren't asking to drive {one}"));
    // An owner who'd rather ask asks (`drive.ask`): kai
    // drives now, and her ask doesn't take.
    alice.give(a1, kai.id).await.unwrap();
    kai.until_drives(k1, true).await;
    alice.ask_only(a1).await.unwrap();
    kai.until(k1, |s| s.asked_by == [alice.id]).await;
    assert!(kai.drives(k1));
    alice.cancel(a1).await.unwrap();
    // At most 16 asks wait on one terminal; the 17th is refused.
    let mut askers = Vec::new();
    for i in 0..yori_proto::MAX_ASKS {
        let mut c = Client::connect(&d, &format!("editor-{i}"), Role::Editor).await;
        let ch = c.attach(&one).await;
        c.take(ch).await.unwrap();
        askers.push((c, ch));
    }
    kai.until(k1, |s| s.presence.as_ref().is_some_and(|p| p.members.iter().filter(|m| m.asking).count() == 16)).await;
    let mut late = Client::connect(&d, "late", Role::Editor).await;
    let l1 = late.attach(&one).await;
    let e = late.take(l1).await.unwrap_err();
    assert_eq!(e, format!("16 people already ask to drive {one}: ask again later"));
    // One going makes room.
    let (mut first, ch) = askers.remove(0);
    first.cancel(ch).await.unwrap();
    late.take(l1).await.unwrap();
    end(&mut alice, "session").await;
}

// Looking at a terminal: a client's report of the
// terminal its person looks at, told only to that terminal's watchers.

/// Who looks at the terminal on `channel`, as the latest presence says.
fn lookers(c: &Client, channel: u16) -> Vec<u64> {
    c.channels[&channel].lookers.last().cloned().unwrap_or_default()
}

#[tokio::test]
async fn who_looks_at_a_terminal_is_told_only_to_its_watchers_and_never_as_an_event() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut bob = Client::connect(&d, "bob", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    // Carol is in another session only.
    let command = Some(vec!["cat".to_string()]);
    let create = |id| ClientMsg::Create {
        id,
        name: None,
        command,
        cwd: Some("/".into()),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal: other, .. } = alice.request(create).await else { panic!("not created") };
    let mut carol = Client::connect(&d, "carol", Role::Editor).await;
    let c1 = carol.attach(&other).await;
    let a1 = alice.attach(&one).await;
    let b1 = bob.attach(&one).await;
    let b2 = bob.attach(&two).await;
    alice.settled().await;
    carol.round_trip().await;
    let (events, seq) = (alice.changes.len(), alice.seq);
    let carols = carol.channels[&c1].drivers.len();

    // Bob looks at two, which Alice doesn't watch: she hears nothing of it.
    let bob_id = bob.id;
    bob.looks(b2, true).await;
    bob.until(b2, |s| s.lookers.last().is_some_and(|l| l == &[bob_id])).await;
    alice.round_trip().await;
    assert!(alice.channels[&a1].lookers.iter().all(Vec::is_empty), "{:?}", alice.channels[&a1].lookers);
    // Then at one, which she watches: told there, in its presence.
    bob.looks(b2, false).await;
    bob.looks(b1, true).await;
    alice.until(a1, |s| s.lookers.last().is_some_and(|l| l == &[bob_id])).await;
    let p = alice.presence(a1);
    assert!(p.member(bob_id).is_some_and(|m| m.looking && m.watching), "{p:?}");
    assert!(p.member(alice.id).is_some_and(|m| !m.looking), "{p:?}");

    // Nothing of it is an event, so the history of events never churns
    // with it, and no one in another session hears anything of it.
    let fresh = alice.settled().await;
    assert_eq!((alice.changes.len(), alice.seq), (events, seq), "{:?}", &alice.changes[events..]);
    assert!(fresh.iter().all(|s| s.members.iter().all(|m| m.name != "bob" || !m.watching.is_empty())));
    carol.round_trip().await;
    carol.marks(c1).await;
    assert_eq!(carol.channels[&c1].drivers.len(), carols, "carol heard a presence of another session");
    assert!(carol.channels[&c1].lookers.iter().all(Vec::is_empty));
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn a_report_for_a_terminal_not_watched_changes_nothing_and_one_goes_with_its_channel() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut bob = Client::connect(&d, "bob", Role::Editor).await;
    let (one, _two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let b1 = bob.attach(&one).await;
    alice.round_trip().await;
    let told = alice.channels[&a1].drivers.len();
    // On a channel that isn't open: no answer, no refusal, nothing changed.
    bob.looks(200, true).await;
    bob.round_trip().await;
    assert!(bob.answers.is_empty() && bob.channel_answers.is_empty(), "{:?}", bob.channel_answers);
    alice.marks(a1).await;
    assert_eq!(alice.channels[&a1].drivers.len(), told, "a report for a terminal not watched told nobody");
    // Looking, then the channel closes: no longer looking, nor watching.
    let bob_id = bob.id;
    bob.looks(b1, true).await;
    alice.until(a1, |s| s.lookers.last().is_some_and(|l| l == &[bob_id])).await;
    bob.close(b1).await;
    alice.until(a1, |s| s.presence.as_ref().is_some_and(|p| p.member(bob_id).is_some_and(|m| !m.watching))).await;
    assert_eq!(lookers(&alice, a1), Vec::<u64>::new());
    // Attached again, it starts out not looking: the report went with it.
    let b1 = bob.attach(&one).await;
    alice.until(a1, |s| s.presence.as_ref().is_some_and(|p| p.member(bob_id).is_some_and(|m| m.watching))).await;
    assert_eq!(lookers(&alice, a1), Vec::<u64>::new());
    bob.until(b1, |s| s.presence.is_some()).await;
    assert!(!bob.presence(b1).member(bob_id).unwrap().looking);
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn at_most_four_reports_a_second_are_taken_from_one_connection_and_the_last_is_kept() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut bob = Client::connect(&d, "bob", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let a2 = alice.attach(&two).await;
    let b1 = bob.attach(&one).await;
    let b2 = bob.attach(&two).await;
    alice.round_trip().await;
    let bob_id = bob.id;
    let (from1, from2) = (alice.channels[&a1].lookers.len(), alice.channels[&a2].lookers.len());
    // The second the four are counted in (short in tests).
    let second = yori_proto::timers::get().looking_period;
    // Eleven changes at once on one, and one on two after them: four are
    // taken now, the rest wait, the latest of each terminal winning.
    let sent = tokio::time::Instant::now();
    for i in 0..11 {
        bob.looks(b1, i % 2 == 0).await;
    }
    bob.looks(b2, true).await;
    // What reaches Alice before a second has passed since the first was
    // sent was taken in the first second, however slow the machine: the
    // first was taken after it was sent.
    alice.read_for(second.saturating_sub(sent.elapsed())).await;
    let taken = alice.channels[&a1].lookers.len() - from1;
    assert!(taken <= 4, "{taken} presences within the first second");
    assert_eq!(alice.channels[&a2].lookers.len(), from2, "two's report waits behind one's");
    // Once the second has passed: the last of each, told once each.
    alice.until(a1, |s| s.lookers.last().is_some_and(|l| l == &[bob_id])).await;
    alice.until(a2, |s| s.lookers.last().is_some_and(|l| l == &[bob_id])).await;
    assert!(sent.elapsed() >= second * 9 / 10, "taken after {:?}", sent.elapsed());
    alice.read_for(Duration::from_millis(300)).await;
    assert_eq!(lookers(&alice, a1), [bob_id], "the last one sent is kept");
    assert!(alice.channels[&a1].lookers.len() - from1 <= 5, "{:?}", &alice.channels[&a1].lookers[from1..]);
    assert_eq!(alice.channels[&a2].lookers.len() - from2, 1);
    end(&mut alice, "session").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_latest_report_always_wins_and_none_is_left_waiting_on_a_busy_runtime() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut bob = Client::connect(&d, "bob", Role::Editor).await;
    let (one, _two) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let b1 = bob.attach(&one).await;
    alice.round_trip().await;
    let bob_id = bob.id;
    // Bursts of reports, some within the limit and some past it, each
    // ending on the other answer, sent as the timer that takes the waiting
    // ones may be ending: the last of each burst is what is told, soon,
    // and nothing older is told after it.
    for round in 0..24u32 {
        let last = round % 2 == 0;
        let burst = 3 + (round % 5);
        for i in 0..burst {
            bob.looks(b1, if i + 1 == burst { last } else { i % 2 == 0 }).await;
        }
        // Some rounds wait until the second (short in tests) has nearly
        // passed, so the next burst lands while the timer drains.
        if round % 3 == 0 {
            let second = yori_proto::timers::get().looking_period;
            tokio::time::sleep(second * (950 + round * 7 % 90) / 1000).await;
        }
        let want: Vec<u64> = if last { vec![bob_id] } else { vec![] };
        let deadline = tokio::time::Instant::now() + WAIT;
        while lookers(&alice, a1) != want {
            assert!(tokio::time::Instant::now() < deadline, "round {round}: the last report, {last}, wasn't told");
            alice.read_for(Duration::from_millis(50)).await;
        }
    }
    // Once it is told, nothing older comes after it.
    let settled = lookers(&alice, a1);
    alice.read_for(yori_proto::timers::get().looking_period * 13 / 10).await;
    assert_eq!(lookers(&alice, a1), settled, "an older report was told after the last");
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn a_waiting_report_never_reaches_another_terminal_given_its_channels_number() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut bob = Client::connect(&d, "bob", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a2 = alice.attach(&two).await;
    let b1 = bob.attach(&one).await;
    alice.round_trip().await;
    // Past the limit: the last of these waits for the second (short in
    // tests) to pass.
    for i in 0..6 {
        bob.looks(b1, i % 2 == 1).await;
    }
    // Its channel closes and its number goes to the other terminal.
    bob.close(b1).await;
    let b2 = bob.attach(&two).await;
    assert_eq!(b2, b1, "the number is used again");
    alice.until(a2, |s| s.presence.as_ref().is_some_and(|p| p.member(bob.id).is_some_and(|m| m.watching))).await;
    alice.read_for(yori_proto::timers::get().looking_period * 13 / 10).await;
    assert_eq!(lookers(&alice, a2), Vec::<u64>::new(), "one's report reached two");
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn an_ask_and_its_end_reach_only_that_terminals_watchers() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut mia = Client::connect(&d, "mia", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let mut other = Client::connect(&d, "observer", Role::Owner).await;
    let (three, _) = two_terminals(&mut other).await; // another session
    let (a1, a2, a3) = (alice.attach(&one).await, alice.attach(&two).await, alice.attach(&three).await);
    alice.until_drives(a1, true).await;
    let (k1, k2) = (kai.attach(&one).await, kai.attach(&two).await);
    let (m2, m3) = (mia.attach(&two).await, mia.attach(&three).await);

    // Kai asks for `one`, and takes it back.
    kai.take(k1).await.unwrap();
    alice.until(a1, |s| s.asked_by == [kai.id]).await;
    kai.cancel(k1).await.unwrap();
    kai.until_ended(k1, AskOutcome::Cancelled).await;
    alice.until_withdrawn(a1, kai.id, AskOutcome::Cancelled).await;
    // Each terminal's watchers have been sent all there was before a mark.
    for ch in [a1, a2, a3] {
        let mark = alice.marks(ch).await;
        if ch == a1 {
            kai.until_seen(k1, &mark).await;
        }
        if ch == a2 {
            kai.until_seen(k2, &mark).await;
            mia.until_seen(m2, &mark).await;
        }
        if ch == a3 {
            mia.until_seen(m3, &mark).await;
        }
    }
    // Nothing of it on another terminal of the session, nor another session.
    for ch in [a2, a3] {
        let s = &alice.channels[&ch];
        assert!(s.asked_by.is_empty() && s.withdrawn.is_empty(), "{}", s.address);
        assert!(s.askers.iter().all(Vec::is_empty), "{}", s.address);
    }
    assert!(kai.channels[&k2].ask_ended.is_empty() && kai.channels[&k2].askers.iter().all(Vec::is_empty));
    for ch in [m2, m3] {
        assert!(mia.channels[&ch].askers.iter().all(Vec::is_empty), "{}", mia.channels[&ch].address);
    }
    // Every watcher of `one` saw him ask.
    assert!(alice.channels[&a1].askers.iter().any(|a| a == &[kai.id]));
    end(&mut alice, "session").await;
    end(&mut other, three.split('/').next().unwrap()).await;
}

#[tokio::test]
async fn an_ask_ends_when_the_program_ends_and_when_the_asker_becomes_a_viewer_both_sides_told() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let (a1, a2) = (alice.attach(&one).await, alice.attach(&two).await);
    alice.until_drives(a1, true).await;
    alice.until_drives(a2, true).await;
    let (k1, k2) = (kai.attach(&one).await, kai.attach(&two).await);

    // The program ends while he asks: ended, both sides told.
    kai.take(k1).await.unwrap();
    alice.until(a1, |s| s.asked_by == [kai.id]).await;
    let terminal = one.clone();
    let answer = alice.request(|id| ClientMsg::Kill { id, terminal }).await;
    assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    kai.until_ended(k1, AskOutcome::Ended).await;
    alice.until_withdrawn(a1, kai.id, AskOutcome::Ended).await;

    // He becomes a viewer while he asks: ended, both sides told, and the
    // driver still drives.
    kai.take(k2).await.unwrap();
    alice.until(a2, |s| s.asked_by == [kai.id]).await;
    regranted(&mut kai, "session", Role::Viewer).await;
    kai.until_ended(k2, AskOutcome::Ended).await;
    alice.until_withdrawn(a2, kai.id, AskOutcome::Ended).await;
    assert!(alice.drives(a2));
    assert!(kai.askers(k2).is_empty());
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn the_driver_is_told_every_ask_of_them_that_ends_when_they_hand_over_or_back() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut mia = Client::connect(&d, "mia", Role::Editor).await;
    let (one, _) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    alice.until_drives(a1, true).await;
    let (k1, m1) = (kai.attach(&one).await, mia.attach(&one).await);

    // Handed to kai: her card for him goes (handed); mia's ask moves to him.
    kai.take(k1).await.unwrap();
    mia.take(m1).await.unwrap();
    alice.until(a1, |s| s.asked_by.len() == 2).await;
    alice.give(a1, kai.id).await.unwrap();
    kai.until_ended(k1, AskOutcome::Handed).await;
    alice.until_withdrawn(a1, kai.id, AskOutcome::Handed).await;
    mia.until_ended(m1, AskOutcome::Moved { to: kai.id }).await;
    kai.until(k1, |s| s.asked_by == [mia.id]).await;

    // He hands back to nobody: her ask ends, both sides told.
    kai.control(k1, |id| ClientMsg::ReleaseControl { id }).await.unwrap();
    mia.until_ended(m1, AskOutcome::Ended).await;
    kai.until_withdrawn(k1, mia.id, AskOutcome::Ended).await;
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn every_window_of_the_asker_shows_them_asking_and_any_of_them_cancels() {
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let (one, _) = two_terminals(&mut alice).await;
    let kai = new_key();
    trust(&d, &kai, "kai", &one, Role::Editor).await;
    let a1 = alice.attach(&one).await;
    alice.until_drives(a1, true).await;
    let mut app = Client::keyed(&d, "kai", &kai, Role::Editor).await;
    let mut window = Client::keyed(&d, "kai", &kai, Role::Editor).await;
    let (k1, w1) = (app.attach(&one).await, window.attach(&one).await);
    app.take(k1).await.unwrap();
    let both = [app.id, window.id];
    let asking = move |s: &Shown| {
        s.presence.as_ref().is_some_and(|p| both.iter().all(|id| p.member(*id).is_some_and(|m| m.asking)))
    };
    alice.until(a1, asking).await;
    // His other window sees itself asking: its ⌘J cancels.
    window.until(w1, asking).await;
    // His other window cancels it: one person, one ask.
    window.cancel(w1).await.unwrap();
    app.until_ended(k1, AskOutcome::Cancelled).await;
    alice.until_withdrawn(a1, app.id, AskOutcome::Cancelled).await;
    alice.until(a1, |s| s.presence.as_ref().is_some_and(|p| p.members.iter().all(|m| !m.asking))).await;
    end(&mut alice, "session").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn while_a_keys_trust_changes_its_other_window_never_starts_driving_and_its_lead_still_types() {
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let (one, _) = two_terminals(&mut alice).await;
    let session = d.session_id(one.split('/').next().unwrap()).unwrap();
    let kai = new_key();
    trust(&d, &kai, "kai", &one, Role::Editor).await;
    let mut app = Client::keyed(&d, "kai", &kai, Role::Editor).await;
    let mut window = Client::keyed(&d, "kai", &kai, Role::Editor).await;
    let k1 = app.attach(&one).await; // nobody drives it: kai does, his app leading
    app.until_drives(k1, true).await;
    let w1 = window.attach(&one).await;
    window.until_drives(w1, true).await;
    let a1 = alice.attach(&one).await;
    assert_eq!(alice.driver_now(a1).await, Some(app.id));
    let change = |d: &Arc<Daemon>| {
        let d = d.clone();
        tokio::spawn(async move { d.trust_member(&kai, "kai", session, Role::Editor).await })
    };

    // His key's trust is being changed (its role given again): keys from
    // his other window neither reach the program nor move the lead; his
    // lead's still do.
    let hold = LetGo(d.pause_while_changing_key());
    let changing = change(&d);
    hold.0.reached.notified().await;
    window.types(w1, "from-the-other-window\r").await;
    window.round_trip().await;
    app.types(k1, "from-the-lead\r").await;
    alice.until_seen(a1, "from-the-lead").await;
    assert_eq!(alice.driver_now(a1).await, Some(app.id));
    drop(hold);
    changing.await.unwrap().unwrap();
    window.types(w1, "after-the-change\r").await;
    alice.until_seen(a1, "after-the-change").await;
    assert_eq!(alice.driver_now(a1).await, Some(window.id));
    assert!(!alice.seen(a1).contains("from-the-other-window"), "{:?}", alice.seen(a1));

    // Nobody drives: while it changes again, his first key takes nothing.
    window.control(w1, |id| ClientMsg::ReleaseControl { id }).await.unwrap();
    alice.until_driver(a1, None).await;
    let hold = LetGo(d.pause_while_changing_key());
    let changing = change(&d);
    hold.0.reached.notified().await;
    app.types(k1, "first-key-while-changing\r").await;
    app.round_trip().await;
    assert_eq!(alice.driver_now(a1).await, None);
    drop(hold);
    changing.await.unwrap().unwrap();
    app.types(k1, "first-key-after\r").await;
    alice.until_seen(a1, "first-key-after").await;
    alice.until_driver(a1, Some(app.id)).await;
    assert!(!alice.seen(a1).contains("first-key-while-changing"), "{:?}", alice.seen(a1));
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn a_lowered_keys_other_window_never_drives() {
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let (one, _) = two_terminals(&mut alice).await;
    let session = d.session_id(one.split('/').next().unwrap()).unwrap();
    let kai = new_key();
    trust(&d, &kai, "kai", &one, Role::Editor).await;
    let mut app = Client::keyed(&d, "kai", &kai, Role::Editor).await;
    let mut window = Client::keyed(&d, "kai", &kai, Role::Editor).await;
    let k1 = app.attach(&one).await;
    app.until_drives(k1, true).await;
    let w1 = window.attach(&one).await;
    window.until_drives(w1, true).await;
    let a1 = alice.attach(&one).await;
    // Lowered to a viewer: nobody drives, and neither window of his does
    // by a key or by taking.
    d.trust_member(&kai, "kai", session, Role::Viewer).await.unwrap();
    alice.until_driver(a1, None).await;
    for (c, ch) in [(&mut window, w1), (&mut app, k1)] {
        c.until_drives(ch, false).await;
        c.types(ch, "from-a-viewer\r").await;
        c.round_trip().await;
        let e = c.take(ch).await.unwrap_err();
        assert!(e.contains("viewers can't drive"), "{e}");
    }
    assert_eq!(alice.driver_now(a1).await, None);
    alice.types(a1, "alice-after\r").await;
    alice.until_seen(a1, "alice-after").await;
    assert!(!alice.seen(a1).contains("from-a-viewer"), "{:?}", alice.seen(a1));
    end(&mut alice, "session").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_being_untrusted_never_takes_by_its_first_key_on_its_way_out() {
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let (one, _) = two_terminals(&mut alice).await;
    let laptop = new_key();
    let add = |id| ClientMsg::TrustAdd { id, key: *laptop.as_bytes(), name: "laptop".into() };
    assert!(matches!(alice.request(add).await, ServerMsg::Trusted { .. }));
    let mut lap = Client::keyed(&d, "laptop", &laptop, Role::Owner).await;
    let a1 = alice.attach(&one).await;
    let l1 = lap.attach(&one).await;
    lap.until_drives(l1, true).await;
    alice.control(a1, |id| ClientMsg::ReleaseControl { id }).await.unwrap();
    lap.until_driver(l1, None).await;

    // Alice untrusts the laptop; while that is under way, its first key
    // takes nothing (once gone, it would hand driving to her).
    let hold = LetGo(d.pause_while_changing_key());
    let asked = alice.fresh_id();
    alice.send_on(0, ClientMsg::Untrust { id: asked, who: "laptop".into(), session: None, check: false }).await;
    hold.0.reached.notified().await;
    lap.types(l1, "on-its-way-out\r").await;
    lap.round_trip().await;
    drop(hold);
    while !alice.answers.contains_key(&asked) {
        alice.read().await;
    }
    assert!(!matches!(alice.answers[&asked], ServerMsg::Error { .. }), "{:?}", alice.answers[&asked]);
    assert_eq!(alice.driver_now(a1).await, None);
    alice.types(a1, "alice-after\r").await;
    alice.until_seen(a1, "alice-after").await;
    assert!(!alice.seen(a1).contains("on-its-way-out"), "{:?}", alice.seen(a1));
    end(&mut alice, "session").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_being_untrusted_never_takes_nor_asks_its_way_to_driving() {
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let (one, two) = two_terminals(&mut alice).await;
    let kai = new_key();
    trust(&d, &kai, "kai", &one, Role::Editor).await;
    let mut kai = Client::keyed(&d, "kai", &kai, Role::Editor).await;
    let (k1, k2) = (kai.attach(&one).await, kai.attach(&two).await);
    kai.until_drives(k1, true).await;
    kai.until_drives(k2, true).await;
    let laptop = new_key();
    let add = |id| ClientMsg::TrustAdd { id, key: *laptop.as_bytes(), name: "laptop".into() };
    assert!(matches!(alice.request(add).await, ServerMsg::Trusted { .. }));
    let mut lap = Client::keyed(&d, "laptop", &laptop, Role::Owner).await;
    let (l1, l2) = (lap.attach(&one).await, lap.attach(&two).await);
    lap.until_driver(l1, Some(kai.id)).await;

    // Alice untrusts the laptop; while that is under way, it takes
    // nothing (an owner's take) and asks nothing, and its keys go nowhere.
    let hold = LetGo(d.pause_while_changing_key());
    let asked = alice.fresh_id();
    alice.send_on(0, ClientMsg::Untrust { id: asked, who: "laptop".into(), session: None, check: false }).await;
    hold.0.reached.notified().await;
    let e = lap.take(l1).await.unwrap_err();
    assert!(e.contains("can't start driving"), "{e}");
    let e = lap.ask_only(l2).await.unwrap_err();
    assert!(e.contains("can't start driving"), "{e}");
    lap.types(l1, "on-its-way-out\r").await;
    lap.round_trip().await;
    assert_eq!(lap.driver_now(l1).await, Some(kai.id));
    assert!(lap.askers(l2).is_empty());
    drop(hold);
    while !alice.answers.contains_key(&asked) {
        alice.read().await;
    }
    assert!(!matches!(alice.answers[&asked], ServerMsg::Error { .. }), "{:?}", alice.answers[&asked]);
    kai.types(k1, "kai-after\r").await;
    kai.until_seen(k1, "kai-after").await;
    assert!(!kai.seen(k1).contains("on-its-way-out"), "{:?}", kai.seen(k1));
    assert!(kai.drives(k1) && kai.channels[&k2].asked_by.is_empty());
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn an_editor_whose_grant_lowers_it_never_takes_nor_asks_before_its_role_follows() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let (one, two) = two_terminals(&mut alice).await;
    let a2 = alice.attach(&two).await;
    alice.until_drives(a2, true).await;
    let (k1, k2) = (kai.attach(&one).await, kai.attach(&two).await);
    kai.until_drives(k1, true).await;
    kai.control(k1, |id| ClientMsg::ReleaseControl { id }).await.unwrap();
    kai.until_driver(k1, None).await;

    // His grant makes him a viewer; he hasn't joined again, so the role
    // the session gave him still says editor: the grant decides.
    let session = d.session_id("session").unwrap();
    kai.grants.as_ref().unwrap().give(session, Role::Viewer);
    let e = kai.take(k1).await.unwrap_err();
    assert!(e.contains("kai may no longer drive"), "{e}");
    let e = kai.ask_only(k2).await.unwrap_err();
    assert!(e.contains("kai may no longer drive"), "{e}");
    let e = kai.take(k2).await.unwrap_err();
    assert!(e.contains("kai may no longer drive"), "{e}");
    assert_eq!(kai.driver_now(k1).await, None);
    alice.round_trip().await;
    assert!(alice.channels[&a2].asked_by.is_empty());
    // Nor is he handed it.
    let e = alice.give(a2, kai.id).await.unwrap_err();
    assert!(e.contains("kai may no longer drive"), "{e}");
    end(&mut alice, "session").await;
}

// The daemon tells (D27): who moved control and how, to
// every watcher; handing back, decided by the daemon, which keeps who
// drove before; one notice per streak of keys that go nowhere; who is
// "you"; the order of asks; the role each session gives a subscriber, kept
// current; and, to owners, that who has access changed. A client of 19 is
// told in words, and sent nothing it can't read.

/// How control moved on `channel`, as `c` was told: from whom, to whom (by
/// name) and how (its kind).
fn moves(c: &Client, channel: u16) -> Vec<(Option<String>, Option<String>, String)> {
    let name = |p: &Option<proto::Person>| p.as_ref().map(|p| p.name.clone());
    let kind = |h: &proto::ControlHow| format!("{h:?}").split([' ', '{']).next().unwrap().to_string();
    c.channels[&channel].moved.iter().map(|m| (name(&m.from), name(&m.to), kind(&m.how))).collect()
}

fn told(from: Option<&str>, to: Option<&str>, how: &str) -> (Option<String>, Option<String>, String) {
    (from.map(str::to_string), to.map(str::to_string), how.to_string())
}

impl Client {
    /// Read until the last move of control on `channel` is `want` (it
    /// follows the presence that shows it).
    async fn until_moved(&mut self, channel: u16, want: &(Option<String>, Option<String>, String)) {
        while moves(self, channel).last() != Some(want) {
            self.read().await;
        }
    }
}

#[tokio::test]
async fn every_watcher_is_told_who_moved_control_and_how() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let mut vera = Client::connect(&d, "vera", Role::Viewer).await;
    let (one, _) = two_terminals(&mut alice).await;
    let v1 = vera.attach(&one).await; // a viewer: nobody drives it yet
    let a1 = alice.attach(&one).await; // she may drive: attached, she drives
    let k1 = kai.attach(&one).await;
    alice.until_drives(a1, true).await;
    alice.give(a1, kai.id).await.unwrap();
    kai.until_drives(k1, true).await;
    alice.take(a1).await.unwrap();
    alice.until_drives(a1, true).await;
    alice.control(a1, |id| ClientMsg::ReleaseControl { id }).await.unwrap();
    kai.until_driver(k1, None).await;
    kai.types(k1, "kais-first-key\r").await;
    kai.until_drives(k1, true).await;
    kai.close(k1).await;
    alice.until_driver(a1, None).await;
    alice.types(a1, "alices-first-key\r").await;
    alice.until_drives(a1, true).await;
    end(&mut alice, "session").await;
    let want = [
        told(None, Some("alice"), "Attached"),
        told(Some("alice"), Some("kai"), "Handed"),
        told(Some("kai"), Some("alice"), "Took"),
        told(Some("alice"), None, "Released"),
        told(None, Some("kai"), "FirstKey"),
        told(Some("kai"), None, "DriverLeft"),
        told(None, Some("alice"), "FirstKey"),
        told(Some("alice"), None, "Ended"),
    ];
    vera.until(v1, |s| s.moved.len() == want.len()).await;
    assert_eq!(moves(&vera, v1), want);
    // Handed by whom: the driver.
    let handed = &vera.channels[&v1].moved[1].how;
    assert!(matches!(handed, proto::ControlHow::Handed { by } if by.name == "alice" && !by.you), "{handed:?}");
    // "You", as the daemon decides it: nobody to the viewer, herself to alice.
    let anyone_you = |m: &proto::ControlMove| [&m.from, &m.to].iter().any(|p| p.as_ref().is_some_and(|p| p.you));
    assert!(!vera.channels[&v1].moved.iter().any(anyone_you));
    alice.until(a1, |s| s.moved.len() == want.len()).await;
    let hers = &alice.channels[&a1].moved;
    assert!(hers[0].to.as_ref().is_some_and(|p| p.you) && hers[1].from.as_ref().is_some_and(|p| p.you));
    assert!(hers[1].to.as_ref().is_some_and(|p| !p.you), "kai is someone else to her");
}

#[tokio::test]
async fn handing_back_gives_control_to_who_drove_before_as_the_daemon_kept_it() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let (one, _) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let k1 = kai.attach(&one).await;
    alice.until_drives(a1, true).await;
    // Handed over, then handed back: to her, told as such.
    alice.give(a1, kai.id).await.unwrap();
    kai.until_drives(k1, true).await;
    kai.control(k1, |id| ClientMsg::HandBack { id }).await.unwrap();
    alice.until_drives(a1, true).await;
    let back = told(Some("kai"), Some("alice"), "HandedBack");
    kai.until_moved(k1, &back).await;
    assert_eq!(moves(&kai, k1), [told(Some("alice"), Some("kai"), "Handed"), back]);

    // Who drove before is the daemon's, by person (D26): her window that
    // drove goes, another of hers watches, and handing back finds her.
    alice.give(a1, kai.id).await.unwrap();
    kai.until_drives(k1, true).await;
    let mut again = Client::connect(&d, "alice", Role::Owner).await;
    let g1 = again.attach(&one).await;
    alice.close(a1).await;
    kai.control(k1, |id| ClientMsg::HandBack { id }).await.unwrap();
    again.until_drives(g1, true).await;
    kai.until_driver(k1, Some(again.id)).await;

    // Nobody who drove before watches: nobody drives, and every ask ends.
    again.give(g1, kai.id).await.unwrap();
    kai.until_drives(k1, true).await;
    let mut mia = Client::connect(&d, "mia", Role::Editor).await;
    let m1 = mia.attach(&one).await;
    mia.take(m1).await.unwrap();
    kai.until(k1, |s| s.asked_by.contains(&mia.id)).await;
    again.close(g1).await;
    kai.control(k1, |id| ClientMsg::HandBack { id }).await.unwrap();
    kai.until_driver(k1, None).await;
    mia.until_ended(m1, AskOutcome::Ended).await;
    kai.until_moved(k1, &told(Some("kai"), None, "HandedBack")).await;
    // Handing back while not driving changes nothing.
    mia.control(m1, |id| ClientMsg::HandBack { id }).await.unwrap();
    assert_eq!(mia.driver_now(m1).await, None);
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn a_driver_lowered_is_told_who_lowered_them_and_handing_back_never_goes_to_a_viewer() {
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let (one, _) = two_terminals(&mut alice).await;
    let session = one.split('/').next().unwrap().to_string();
    let key = new_key();
    trust(&d, &key, "kai", &one, Role::Editor).await;
    let mut kai = Client::keyed(&d, "kai", &key, Role::Editor).await;
    let listed = kai.subscribe().await;
    assert_eq!(listed.iter().find(|s| s.name == session).and_then(|s| s.role), Some(Role::Editor));
    let k1 = kai.attach(&one).await;
    kai.until_drives(k1, true).await;
    let a1 = alice.attach(&one).await;
    let role = |role| {
        let session = session.clone();
        move |id| ClientMsg::MemberRole { id, who: "kai".into(), session, role }
    };
    assert!(matches!(alice.request(role(Role::Viewer)).await, ServerMsg::Done { .. }));
    alice.until(a1, |s| !s.moved.is_empty()).await;
    let lowered = &alice.channels[&a1].moved[0];
    assert_eq!(lowered.from.as_ref().map(|p| (p.name.as_str(), p.you)), Some(("kai", false)));
    assert_eq!(lowered.to, None);
    assert!(
        matches!(&lowered.how, proto::ControlHow::Lowered { by: Some(by), owner: true } if by.name == "alice" && by.you),
        "{lowered:?}"
    );
    kai.until(k1, |s| s.moved.len() == 2).await;
    assert_eq!(moves(&kai, k1), [told(None, Some("kai"), "Attached"), told(Some("kai"), None, "Lowered")]);
    assert!(kai.channels[&k1].moved[1].from.as_ref().is_some_and(|p| p.you), "lowered: himself");
    // His listing's role follows, as an event to him alone.
    kai.until_listed(|l| l.iter().any(|s| s.name == session && s.role == Some(Role::Viewer))).await;
    assert!(kai.changes.iter().any(|c| matches!(c, Change::Role { role: Role::Viewer, .. })));
    assert!(!alice.changes.iter().any(|c| matches!(c, Change::Role { .. })), "never another's");

    // An editor again, he drives; alice takes; lowered while she drives,
    // he is no one to hand back to: nobody drives.
    assert!(matches!(alice.request(role(Role::Editor)).await, ServerMsg::Done { .. }));
    kai.until_listed(|l| l.iter().any(|s| s.name == session && s.role == Some(Role::Editor))).await;
    kai.types(k1, "kai-again\r").await;
    kai.until_drives(k1, true).await;
    alice.take(a1).await.unwrap();
    alice.until_drives(a1, true).await;
    assert!(matches!(alice.request(role(Role::Viewer)).await, ServerMsg::Done { .. }));
    alice.control(a1, |id| ClientMsg::HandBack { id }).await.unwrap();
    alice.until_driver(a1, None).await;
    alice.until_moved(a1, &told(Some("alice"), None, "HandedBack")).await;
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn keys_that_go_nowhere_are_told_once_a_streak() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect(&d, "kai", Role::Editor).await;
    let (one, _) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let k1 = kai.attach(&one).await;
    alice.until_drives(a1, true).await;
    for _ in 0..3 {
        kai.types(k1, "x").await;
    }
    kai.round_trip().await;
    kai.until(k1, |s| !s.notices.is_empty()).await;
    let mark = alice.marks(a1).await;
    kai.until_seen(k1, &mark).await;
    let nowhere = |c: &Client| c.channels[&k1].notices.clone();
    let once = vec![proto::Notice::KeysGoNowhere {
        driver: Some(proto::Person { name: "alice".into(), fingerprint: None, you: false }),
    }];
    assert_eq!(nowhere(&kai), once, "one notice for three keys");
    // Control moves (and back): a new streak, told again.
    alice.give(a1, kai.id).await.unwrap();
    kai.until_drives(k1, true).await;
    kai.types(k1, "kai-drives\r").await;
    alice.take(a1).await.unwrap();
    kai.until_drives(k1, false).await;
    kai.types(k1, "y").await;
    kai.types(k1, "z").await;
    kai.until(k1, |s| s.notices.len() == 2).await;
    kai.round_trip().await;
    let mark = alice.marks(a1).await;
    kai.until_seen(k1, &mark).await;
    assert_eq!(nowhere(&kai).len(), 2);
    assert!(alice.channels[&a1].notices.is_empty(), "only the one whose keys went nowhere");
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn you_and_the_order_of_asks_are_the_daemons_word() {
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut bob = Client::connect(&d, "bob", Role::Owner).await;
    let (one, _) = two_terminals(&mut alice).await;
    let key = new_key();
    trust(&d, &key, "kai", &one, Role::Editor).await;
    let mut app = Client::keyed(&d, "kai", &key, Role::Editor).await;
    let mut window = Client::keyed(&d, "kai", &key, Role::Editor).await;
    let mut mia = Client::connect(&d, "mia", Role::Editor).await;
    let a1 = alice.attach(&one).await;
    alice.until_drives(a1, true).await;
    let b1 = bob.attach(&one).await;
    let k1 = app.attach(&one).await;
    let w1 = window.attach(&one).await;
    let m1 = mia.attach(&one).await;
    // Mia asks first, then kai's other window: the order is the daemon's.
    mia.take(m1).await.unwrap();
    alice.until(a1, |s| s.asked_by.len() == 1).await;
    window.take(w1).await.unwrap();
    let (mia_id, window_id, app_id) = (mia.id, window.id, app.id);
    alice.until(a1, |s| s.askers.last().is_some_and(|a| a.len() == 3)).await;
    let order = |c: &Client, ch: u16| -> Vec<(u64, Option<u32>)> {
        let p = c.channels[&ch].presence.as_ref().unwrap();
        let mut o: Vec<_> = p.members.iter().filter(|m| m.asking).map(|m| (m.id, m.ask_order)).collect();
        o.sort();
        o
    };
    let mut want = vec![(mia_id, Some(0)), (window_id, Some(1)), (app_id, None)];
    want.sort();
    assert_eq!(order(&alice, a1), want, "both of kai's windows ask; only the one that asked has a place");
    // "You": alice's and bob's windows are one person (the machine's
    // owners); kai's two windows are one person; mia is herself.
    let you = |c: &Client, ch: u16| -> Vec<u64> {
        let p = c.channels[&ch].presence.as_ref().unwrap();
        let mut y: Vec<u64> = p.members.iter().filter(|m| m.you).map(|m| m.id).collect();
        y.sort();
        y
    };
    let sorted = |mut v: Vec<u64>| {
        v.sort();
        v
    };
    alice.until(a1, |s| s.presence.as_ref().is_some_and(|p| p.member(window_id).is_some())).await;
    assert_eq!(you(&alice, a1), sorted(vec![alice.id, bob.id]));
    bob.until(b1, |s| s.presence.as_ref().is_some_and(|p| p.member(mia_id).is_some())).await;
    assert_eq!(you(&bob, b1), sorted(vec![alice.id, bob.id]));
    app.until(k1, |s| s.presence.as_ref().is_some_and(|p| p.member(mia_id).is_some())).await;
    assert_eq!(you(&app, k1), sorted(vec![app_id, window_id]));
    mia.until(m1, |s| s.presence.is_some()).await;
    assert_eq!(you(&mia, m1), vec![mia_id]);
    // And in the listing: to an owner, every owner is you.
    let listed = alice.session("session").await;
    let yours: Vec<u64> = sorted(listed.members.iter().filter(|m| m.you).map(|m| m.id).collect());
    assert_eq!(yours, sorted(vec![alice.id, bob.id]));
    assert_eq!(listed.role, Some(Role::Owner));
    end(&mut alice, "session").await;
}

#[tokio::test]
async fn who_has_access_changing_is_told_to_owners_of_20_and_no_one_else() {
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut bob = Client::connect_speaking(&d, "bob", Role::Owner, None, 19).await;
    let (one, _) = two_terminals(&mut alice).await;
    let session = one.split('/').next().unwrap().to_string();
    let accesses = |c: &Client| c.accesses;
    let key = new_key();
    trust(&d, &key, "kai", &one, Role::Editor).await;
    while accesses(&alice) == 0 {
        alice.read().await;
    }
    let mut kai = Client::keyed(&d, "kai", &key, Role::Editor).await;
    kai.subscribe().await;
    let before = accesses(&alice);
    let renamed = alice.request(|id| ClientMsg::TrustName { id, who: "kai".into(), name: "kai-moreno".into() }).await;
    assert!(matches!(renamed, ServerMsg::Done { .. }), "{renamed:?}");
    while accesses(&alice) == before {
        alice.read().await;
    }
    let role = alice
        .request(|id| ClientMsg::MemberRole {
            id,
            who: "kai-moreno".into(),
            session: session.clone(),
            role: Role::Viewer,
        })
        .await;
    assert!(matches!(role, ServerMsg::Done { .. }), "{role:?}");
    while accesses(&alice) < before + 2 {
        alice.read().await;
    }
    // Neither a member nor a client of 19 is sent it.
    kai.round_trip().await;
    bob.round_trip().await;
    bob.read_for(Duration::from_millis(200)).await;
    assert_eq!(accesses(&kai), 0);
    assert_eq!(accesses(&bob), 0);
    assert_eq!(bob.unreadable, 0, "nothing a client of 19 can't read");
    // It took no seq: the next event reaches the owner of 19 (and alice)
    // with none missing (each client checks every event is the next).
    end(&mut alice, "session").await;
    let exited = |l: &[SessionInfo]| {
        l.iter()
            .filter(|s| s.name == session)
            .all(|s| s.terminals.iter().all(|t| matches!(t.state, yori_proto::TerminalState::Exited { .. })))
    };
    bob.until_listed(exited).await;
    alice.until_listed(exited).await;
}

#[tokio::test]
async fn a_client_of_19_is_told_in_words_and_sent_nothing_it_cant_read() {
    let d = Daemon::new();
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let mut kai = Client::connect_speaking(&d, "kai", Role::Editor, None, 19).await;
    let mut bob = Client::connect_speaking(&d, "bob", Role::Owner, None, 19).await;
    let (one, _) = two_terminals(&mut alice).await;
    let a1 = alice.attach(&one).await;
    let k1 = kai.attach(&one).await;
    let b1 = bob.attach(&one).await;
    alice.until_drives(a1, true).await;
    kai.types(k1, "nowhere").await;
    kai.take(k1).await.unwrap();
    alice.until(a1, |s| s.asked_by.contains(&kai.id)).await;
    alice.not_now(a1, kai.id).await.unwrap();
    // 19's shape: who said it isn't sent.
    kai.until_ended(k1, AskOutcome::TurnedDown { by: None }).await;
    let e = kai.take(k1).await.unwrap_err();
    assert!(e.starts_with("alice said not now: ask again in "), "in the daemon's words: {e}");
    alice.give(a1, kai.id).await.unwrap();
    kai.until_drives(k1, true).await;
    alice.take(a1).await.unwrap();
    kai.until_drives(k1, false).await;
    bob.until_driver(b1, Some(alice.id)).await;
    let mark = alice.marks(a1).await;
    kai.until_seen(k1, &mark).await;
    bob.until_seen(b1, &mark).await;
    for (c, ch) in [(&kai, k1), (&bob, b1)] {
        assert_eq!(c.unreadable, 0, "nothing a client of 19 can't read");
        assert!(c.channels[&ch].moved.is_empty() && c.channels[&ch].notices.is_empty());
        let p = c.channels[&ch].presence.as_ref().unwrap();
        assert!(p.members.iter().all(|m| !m.you && m.ask_order.is_none()), "19's shape: no you, no order");
    }
    end(&mut alice, "session").await;
}

/// "Not now", said by `name` (`you`: the receiver's own person), as a
/// client of this version is told it.
fn turned_down_by(name: &str, you: bool) -> AskOutcome {
    AskOutcome::TurnedDown { by: Some(proto::Person { name: name.into(), fingerprint: None, you }) }
}

#[tokio::test]
async fn an_owner_device_outside_the_session_that_lowers_a_member_is_only_an_owner_to_its_watchers() {
    // A member never learns the name or
    // fingerprint of an Owner device they weren't shown in the session.
    let (_home, d) = homed().await;
    let mut alice = Client::connect(&d, "alice", Role::Owner).await;
    let (one, _) = two_terminals(&mut alice).await;
    let session = one.split('/').next().unwrap().to_string();
    let laptop = new_key();
    let add = |id| ClientMsg::TrustAdd { id, key: *laptop.as_bytes(), name: "laptop".into() };
    assert!(matches!(alice.request(add).await, ServerMsg::Trusted { .. }));
    let key = new_key();
    trust(&d, &key, "kai", &one, Role::Editor).await;
    let mut kai = Client::keyed(&d, "kai", &key, Role::Editor).await;
    let mut vera = Client::connect(&d, "vera", Role::Viewer).await;
    let k1 = kai.attach(&one).await;
    kai.until_drives(k1, true).await;
    let a1 = alice.attach(&one).await;
    let v1 = vera.attach(&one).await;
    // The laptop, an Owner device in no session of this machine, lowers him.
    let mut far = Client::keyed(&d, "laptop", &laptop, Role::Owner).await;
    let role = |role| {
        let session = session.clone();
        move |id| ClientMsg::MemberRole { id, who: "kai".into(), session, role }
    };
    assert!(matches!(far.request(role(Role::Viewer)).await, ServerMsg::Done { .. }));
    let an_owner = |m: &proto::ControlMove| matches!(&m.how, proto::ControlHow::Lowered { by: None, owner: true });
    for (c, ch) in [(&mut kai, k1), (&mut vera, v1), (&mut alice, a1)] {
        c.until(ch, |s| s.moved.iter().any(an_owner)).await;
        let m = c.channels[&ch].moved.iter().find(|m| an_owner(m)).unwrap().clone();
        assert!(format!("{m:?}").find("laptop").is_none(), "no device's name: {m:?}");
        assert!(m.from.as_ref().is_some_and(|p| p.name == "kai"), "{m:?}");
    }
    // Back to an editor; then alice, in the session, lowers him: named, as
    // her presence names her to every watcher.
    assert!(matches!(far.request(role(Role::Editor)).await, ServerMsg::Done { .. }));
    kai.types(k1, "kai-again\r").await;
    kai.until_drives(k1, true).await;
    assert!(matches!(alice.request(role(Role::Viewer)).await, ServerMsg::Done { .. }));
    let by_alice = |m: &proto::ControlMove| matches!(&m.how, proto::ControlHow::Lowered { by: Some(by), owner: true } if by.name == "alice");
    for (c, ch) in [(&mut kai, k1), (&mut vera, v1)] {
        c.until(ch, |s| s.moved.iter().any(by_alice)).await;
        let m = c.channels[&ch].moved.iter().find(|m| by_alice(m)).unwrap();
        let proto::ControlHow::Lowered { by: Some(by), .. } = &m.how else { unreachable!() };
        assert!(!by.you && by.fingerprint.is_none(), "alice, on this machine's own socket: {by:?}");
    }
    end(&mut alice, "session").await;
}
