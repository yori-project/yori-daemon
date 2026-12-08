//! Each session's history, through the
//! protocol: what the daemon records of who came and went, who drove what,
//! roles, invites and terminals, in the order it decided them; told as it
//! happens (`HistoryAdded`, no event) to an Owner of the machine's subscription
//! only; read with `SessionHistory` by an Owner only, a member refused as
//! for a session they may not see; kept after the session ends
//! (`SessionsEnded`) and across a planned restart; a reconnect recorded as
//! neither a leave nor a join. The store's own bounds, its 30 days on a
//! test clock, a torn or corrupt file, and what a crash leaves are the
//! store's unit tests (`crates/daemon/src/history.rs`) and the CLI's
//! (`crates/yori/tests/restart.rs`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Admission, Config, Daemon, Grant, Launch, version};
use yori_net::{DeviceKey, PublicKey};
use yori_proto::{
    self as proto, ClientMsg, ControlHow, Greeting, Happened, Hello, HistoryEntry, PROTOCOL_VERSION, Role, ServerMsg,
};

use crate::support;
use support::{eventually, holds};

const WAIT: Duration = Duration::from_secs(30);

/// A private scratch home that lets invites be made, removed on drop.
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

/// One connection, reading what it is sent in its version's shape.
struct Client {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    version: u32,
    next_id: u64,
    /// Every history entry its subscription was told, in order, with its
    /// session.
    told: Vec<(u64, HistoryEntry)>,
    /// The channel of each terminal attached, by address.
    channels: Vec<(String, u16)>,
    /// What `Attached` named each terminal's id as, by address.
    attached_ids: Vec<(String, Option<u64>)>,
    /// The seq of every event and snapshot it was sent, in order.
    seqs: Vec<u64>,
}

impl Client {
    /// The machine's owner on its own socket, subscribed.
    async fn owner(d: &Arc<Daemon>, name: &str) -> Client {
        Client::speaking(d, name, None, PROTOCOL_VERSION).await
    }

    /// A key the trust store lets in: a member of its sessions.
    async fn keyed(d: &Arc<Daemon>, name: &str, key: &PublicKey) -> Client {
        Client::speaking(d, name, Some(d.admit(key).unwrap()), PROTOCOL_VERSION).await
    }

    async fn speaking(d: &Arc<Daemon>, name: &str, admission: Option<Admission>, version: u32) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        match admission {
            Some(a) => drop(tokio::spawn(d.clone().serve_admitted(r, w, a))),
            None => drop(tokio::spawn(d.clone().serve(r, w, Grant::Machine))),
        }
        let (r, w) = tokio::io::split(ours);
        let mut c = Client {
            rd: proto::reader(r),
            wr: proto::writer(w),
            version,
            next_id: 1,
            told: Vec::new(),
            channels: Vec::new(),
            attached_ids: Vec::new(),
            seqs: Vec::new(),
        };
        proto::send_hello(&mut c.wr, &Hello { version, name: name.into() }).await.unwrap();
        assert!(matches!(proto::recv_greeting(&mut c.rd).await.unwrap(), Some(Greeting::Welcome(_))));
        let ServerMsg::Snapshot { .. } = c.request(|id| ClientMsg::Subscribe { id, session: None, after: None }).await
        else {
            panic!("no snapshot")
        };
        c
    }

    async fn send(&mut self, channel: u16, msg: &ClientMsg) {
        proto::send_on(&mut self.wr, channel, msg).await.unwrap();
    }

    /// The next message, read in its version's shape, granting back its
    /// credit and keeping every history entry told.
    async fn next(&mut self) -> (u16, ServerMsg) {
        let frame = timeout(WAIT, proto::recv_frame(&mut self.rd)).await.expect("the daemon is quiet").unwrap();
        let (channel, msg) = proto::decode_server_on(&frame.expect("the daemon hung up"), self.version).unwrap();
        if msg.credited() > 0 {
            let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
            self.send(channel, &credit).await;
        }
        match &msg {
            ServerMsg::Event { seq, .. } | ServerMsg::Snapshot { seq, id: None, .. } => self.seqs.push(*seq),
            ServerMsg::Snapshot { seq, .. } => self.seqs = vec![*seq],
            _ => {}
        }
        if let ServerMsg::HistoryAdded { session, entry } = &msg {
            self.told.push((*session, entry.clone()));
        }
        (channel, msg)
    }

    /// Send `ask` with a fresh id on `channel`: its answer.
    async fn ask_on(&mut self, channel: u16, ask: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        let id = self.next_id;
        self.next_id += 1;
        self.send(channel, &ask(id)).await;
        loop {
            let (_, msg) = self.next().await;
            if msg.id() == Some(id) && !matches!(msg, ServerMsg::Snapshot { id: None, .. }) {
                if let ServerMsg::Attached { terminal, terminal_id, .. } = &msg {
                    self.attached_ids.push((terminal.clone(), *terminal_id));
                }
                return msg;
            }
        }
    }

    async fn request(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        self.ask_on(0, ask).await
    }

    async fn done(&mut self, ask: impl FnOnce(u64) -> ClientMsg) {
        let answer = self.request(ask).await;
        assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    }

    /// Attach `address`; its channel.
    async fn attach(&mut self, address: &str) -> u16 {
        let id = self.next_id;
        self.next_id += 1;
        let terminal = address.to_string();
        self.send(0, &ClientMsg::Attach { id, terminal, cols: 80, rows: 24 }).await;
        loop {
            let (channel, msg) = self.next().await;
            match msg {
                ServerMsg::Attached { id: answered, terminal, terminal_id, .. } if answered == id => {
                    self.channels.push((address.to_string(), channel));
                    self.attached_ids.push((terminal, terminal_id));
                    return channel;
                }
                ServerMsg::Error { id: Some(answered), message } if answered == id => panic!("{message}"),
                _ => {}
            }
        }
    }

    fn channel(&self, address: &str) -> u16 {
        self.channels.iter().rev().find(|(a, _)| a == address).map(|(_, c)| *c).expect("attached")
    }

    /// A control request on `address`'s channel, answered `Done`.
    async fn control(&mut self, address: &str, ask: impl FnOnce(u64) -> ClientMsg) {
        let channel = self.channel(address);
        let answer = self.ask_on(channel, ask).await;
        assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    }

    /// The whole of `session`'s history, or the daemon's refusal.
    async fn history(&mut self, session: &str) -> Result<Vec<HistoryEntry>, String> {
        let session = session.to_string();
        match self.request(|id| ClientMsg::SessionHistory { id, session, before: None, limit: 500 }).await {
            ServerMsg::SessionHistory { entries, more: false, .. } => Ok(entries),
            ServerMsg::Error { message, .. } => Err(message),
            other => panic!("{other:?}"),
        }
    }

    /// Wait until `session`'s history has an entry that `pick` likes.
    async fn until_recorded(&mut self, session: &str, pick: impl Fn(&Happened) -> bool) -> Vec<HistoryEntry> {
        eventually(WAIT, async || {
            let all = self.history(session).await.unwrap();
            if all.iter().any(|e| pick(&e.what)) { Ok(all) } else { Err(all) }
        })
        .await
        .unwrap_or_else(|all| panic!("never recorded: {all:#?}"))
    }
}

/// What an entry is, in a word, with who did it to whom: what the tests
/// compare.
fn said(e: &HistoryEntry) -> String {
    let who = |p: &proto::Person| p.name.clone();
    match &e.what {
        Happened::Joined { who: w, role, .. } => format!("joined {} {role:?}", who(w)),
        Happened::Left { who: w } => format!("left {}", who(w)),
        Happened::Role { who: w, was, now, by } => {
            format!("role {} {was:?}->{now:?} by {}", who(w), by.as_ref().map_or("-".into(), who))
        }
        Happened::InviteMade { by, role, .. } => format!("invite made by {} {role:?}", who(by)),
        Happened::InviteUsed { by, .. } => format!("invite used by {}", who(by)),
        Happened::InviteEnded { how, by, .. } => {
            format!("invite ended {how:?} by {}", by.as_ref().map_or("-".into(), who))
        }
        Happened::Control { address, moved, .. } => {
            let how = match &moved.how {
                ControlHow::Handed { by } => format!("Handed by {}", who(by)),
                other => format!("{other:?}"),
            };
            let (from, to) = (moved.from.as_ref().map_or("-".into(), who), moved.to.as_ref().map_or("-".into(), who));
            format!("{address} {how} {from}->{to}")
        }
        Happened::TerminalStarted { address, by, .. } => {
            format!("started {address} by {}", by.as_ref().map_or("-".into(), who))
        }
        Happened::TerminalEnded { address, .. } => format!("ended {address}"),
        Happened::TerminalLost { address, .. } => format!("lost {address}"),
        Happened::TerminalRemoved { address, by, .. } => {
            format!("removed {address} by {}", by.as_ref().map_or("-".into(), who))
        }
        Happened::TerminalKept { address, keep, by, .. } => format!("kept {address} {keep} by {}", who(by)),
        Happened::Dropped { entries } => format!("dropped {entries}"),
        Happened::SessionEnded => "session ended".into(),
        Happened::TakenPrivate { address, to, by, .. } => format!("taken private {address} to {to} by {}", who(by)),
        Happened::HelperStarted { address, parent_address, by, .. } => {
            format!("helper {address} of {parent_address} by {}", who(by))
        }
        Happened::TypedInto { address, by, from_address, times, .. } => {
            format!("typed into {address} by {} from {} {times}x", who(by), from_address.as_deref().unwrap_or("-"))
        }
        Happened::TypingDropped { entries } => format!("typing dropped {entries}"),
    }
}

fn start(session: &str, argv: &[&str]) -> impl FnOnce(u64) -> ClientMsg {
    let (session, command) = (session.to_string(), Some(argv.iter().map(|a| a.to_string()).collect()));
    move |id| ClientMsg::Start {
        id,
        session,
        name: None,
        command,
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    }
}

/// The session `api` (its folder in the daemon's home), its one terminal
/// running `cat`, made by `alice`.
async fn api(home: &Scratch, alice: &mut Client) {
    let folder = home.0.join("api");
    std::fs::create_dir_all(&folder).unwrap();
    let cwd = Some(folder.display().to_string());
    let command = Some(vec!["cat".to_string()]);
    let created = alice
        .request(move |id| ClientMsg::Create {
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
    assert!(matches!(&created, ServerMsg::Created { terminal, .. } if terminal == "api/1"), "{created:?}");
}

/// Until terminal `address` of the sessions `c` sees has ended: looked for
/// in a fresh snapshot, so its subscription is replaced, and what it hadn't
/// been sent of the history goes with it (a client reads it again on the
/// snapshot).
async fn until_ended(c: &mut Client, address: &str) {
    let number: u32 = address.split('/').nth(1).unwrap().parse().unwrap();
    eventually(WAIT, async || {
        let ServerMsg::Snapshot { sessions, .. } =
            c.request(|id| ClientMsg::Subscribe { id, session: None, after: None }).await
        else {
            panic!()
        };
        holds(
            sessions
                .iter()
                .flat_map(|s| &s.terminals)
                .filter(|t| t.number == number)
                .all(|t| matches!(t.state, proto::TerminalState::Exited { .. } | proto::TerminalState::Lost)),
        )
    })
    .await
    .unwrap_or_else(|()| panic!("{address} didn't end"));
}

#[tokio::test(flavor = "multi_thread")]
async fn each_change_is_recorded_as_the_daemon_decided_it_told_to_owners_and_read_by_owners_only() {
    let home = Scratch::new();
    let d = daemon(&home, "history").await;
    let mut alice = Client::owner(&d, "alice").await;
    api(&home, &mut alice).await;
    let session = d.session_id("api").unwrap();
    let kai_key = DeviceKey::generate().unwrap().public();
    d.trust_member(&kai_key, "kai", session, Role::Editor).await.unwrap();
    let mut kai = Client::keyed(&d, "kai", &kai_key).await;

    // Kai drives (he attached it while nobody drove); Alice takes, hands
    // over, and is handed back to.
    kai.attach("api/1").await;
    alice.attach("api/1").await;
    alice.control("api/1", |id| ClientMsg::TakeControl { id }).await;
    // What Alice's one subscription is told is checked below, so it is never
    // replaced before then: a `Subscribe` would take with it what it hadn't
    // yet been sent of the history (its client reads it again on the
    // snapshot). Kai's snapshots are looked at instead.
    let kai_id = {
        let ServerMsg::Snapshot { sessions, .. } =
            kai.request(|id| ClientMsg::Subscribe { id, session: None, after: None }).await
        else {
            panic!()
        };
        sessions[0].members.iter().find(|m| m.name == "kai").unwrap().id
    };
    alice.control("api/1", |id| ClientMsg::GiveControl { id, to: kai_id }).await;
    kai.control("api/1", |id| ClientMsg::HandBack { id }).await;
    // A role changed; an invite made and taken away.
    alice.done(|id| ClientMsg::MemberRole { id, who: "kai".into(), session: "api".into(), role: Role::Viewer }).await;
    let ServerMsg::Inviting { invite, .. } =
        alice.request(|id| ClientMsg::Invite { id, session: "api".into(), role: Role::Editor, expires: 600 }).await
    else {
        panic!("no invite")
    };
    alice.done(|id| ClientMsg::InviteRemove { id, invite: invite.id }).await;
    // A terminal started, kept and no longer, ended and removed.
    assert!(matches!(alice.request(start("api", &["cat"])).await, ServerMsg::Created { .. }));
    alice.done(|id| ClientMsg::Keep { id, terminal: "api/2".into(), keep: true }).await;
    alice.done(|id| ClientMsg::Keep { id, terminal: "api/2".into(), keep: false }).await;
    alice.done(|id| ClientMsg::Kill { id, terminal: "api/2".into() }).await;
    until_ended(&mut kai, "api/2").await;
    alice.done(|id| ClientMsg::Remove { id, terminal: "api/2".into() }).await;

    let all = alice.until_recorded("api", |w| matches!(w, Happened::TerminalRemoved { .. })).await;
    let words: Vec<String> = all.iter().map(said).collect();
    assert_eq!(
        words,
        [
            // Started before anything of it can end, then she joins.
            "started api/1 by alice",
            "joined alice Owner",
            // His attach decided he drives, then his joining the session.
            "api/1 Attached -->kai",
            "joined kai Editor",
            "api/1 Took kai->alice",
            "api/1 Handed by alice alice->kai",
            "api/1 HandedBack kai->alice",
            "role kai Some(Editor)->Some(Viewer) by alice",
            "invite made by alice Editor",
            "invite ended Revoked by alice",
            "started api/2 by alice",
            "kept api/2 true by alice",
            "kept api/2 false by alice",
            "ended api/2",
            "removed api/2 by alice",
        ],
        "{all:#?}"
    );
    let numbers: Vec<u64> = all.iter().map(|e| e.number).collect();
    assert_eq!(numbers, (1..=all.len() as u64).collect::<Vec<_>>(), "numbered in order, from 1");
    assert!(all.windows(2).all(|w| w[0].at <= w[1].at), "timed in order by the machine's clock");
    // Kai is named by his fingerprint, Alice (this machine's socket) by none
    // and as an owner: whoever reads it is one.
    let joined: Vec<&proto::Person> = all
        .iter()
        .filter_map(|e| match &e.what {
            Happened::Joined { who, .. } => Some(who),
            _ => None,
        })
        .collect();
    assert!(joined[0].fingerprint.is_none() && joined[0].you);
    assert_eq!(joined[1].fingerprint, Some(kai_key.fingerprint()));
    assert!(!joined[1].you);
    // Nothing of content: no title, folder, input or output in any entry.
    let bytes = format!("{all:?}");
    assert!(!bytes.contains(&home.0.display().to_string()), "no folder recorded: {bytes}");

    // Told as it happened, in that order, to her subscription: each entry
    // is recorded, so it is on its way.
    let deadline = tokio::time::Instant::now() + WAIT;
    while alice.told.len() < all.len() {
        if tokio::time::timeout_at(deadline, alice.next()).await.is_err() {
            let told: Vec<String> = alice.told.iter().map(|(_, e)| said(e)).collect();
            let missing: Vec<&String> = words.iter().filter(|w| !told.contains(w)).collect();
            panic!("told {} of {}: never {missing:?}", alice.told.len(), all.len());
        }
    }
    let told: Vec<HistoryEntry> = alice.told.iter().map(|(_, e)| e.clone()).collect();
    assert_eq!(told, all);
    assert!(alice.told.iter().all(|(s, _)| *s == session), "each of api's");

    // A member: refused as for a session they may not see, and never told.
    let refused = kai.history("api").await.unwrap_err();
    assert_eq!(refused, "no session called \"api\"");
    let ended = kai.request(|id| ClientMsg::SessionsEnded { id }).await;
    assert!(matches!(ended, ServerMsg::Error { .. }), "{ended:?}");
    // Everything he was sent has come (a request answered after it).
    kai.request(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(kai.told.is_empty(), "a member's subscription is never told: {:?}", kai.told);

    // From 22, `Attached` named each terminal's id.
    let ServerMsg::Snapshot { sessions, .. } =
        alice.request(|id| ClientMsg::Subscribe { id, session: None, after: None }).await
    else {
        panic!()
    };
    let api1 = sessions[0].terminals.iter().find(|t| t.number == 1).unwrap().id;
    assert_eq!(kai.attached_ids, [("api/1".to_string(), Some(api1))]);
}

/// A client of 21 is told no history and no terminal id: what it can't
/// read is kept from it (protocol.md, Rules for changing the protocol).
#[tokio::test(flavor = "multi_thread")]
async fn a_client_of_21_is_told_nothing_of_the_history_and_attached_in_its_shape() {
    let home = Scratch::new();
    let d = daemon(&home, "history").await;
    let mut old = Client::speaking(&d, "alice", None, 21).await;
    let mut alice = Client::owner(&d, "alice").await;
    api(&home, &mut alice).await;
    old.attach("api/1").await;
    alice.until_recorded("api", |w| matches!(w, Happened::Joined { .. })).await;
    // What it was sent since its snapshot: every seq, none missing (an
    // entry takes none, so an owner of 21 sees no gap).
    alice.done(|id| ClientMsg::Keep { id, terminal: "api/1".into(), keep: true }).await;
    let deadline = tokio::time::Instant::now() + WAIT;
    while old.seqs.len() < 2 || alice.history("api").await.unwrap().len() < 4 {
        assert!(tokio::time::Instant::now() < deadline, "{:?}", old.seqs);
        let _ = timeout(Duration::from_millis(50), old.next()).await;
    }
    while timeout(Duration::from_millis(200), old.next()).await.is_ok() {}
    assert!(old.seqs.windows(2).all(|w| w[1] == w[0] + 1), "a gap: {:?}", old.seqs);
    assert!(old.told.is_empty(), "{:?}", old.told);
    assert_eq!(old.attached_ids, [("api/1".to_string(), None)]);
    assert!(!alice.told.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_within_a_minute_records_neither_a_leave_nor_a_join_nor_driving_that_stopped() {
    let home = Scratch::new();
    let d = daemon(&home, "history").await;
    let mut alice = Client::owner(&d, "alice").await;
    api(&home, &mut alice).await;
    let session = d.session_id("api").unwrap();
    let kai_key = DeviceKey::generate().unwrap().public();
    d.trust_member(&kai_key, "kai", session, Role::Editor).await.unwrap();
    let mut kai = Client::keyed(&d, "kai", &kai_key).await;
    kai.attach("api/1").await;
    let before = alice.until_recorded("api", |w| matches!(w, Happened::Joined { who, .. } if who.name == "kai")).await;
    // His connection drops while he drives, and he is back at once.
    drop(kai);
    let mut kai = Client::keyed(&d, "kai", &kai_key).await;
    kai.attach("api/1").await;
    // Something after, so his coming back has surely been dealt with.
    alice.done(|id| ClientMsg::Keep { id, terminal: "api/1".into(), keep: true }).await;
    let after = alice.until_recorded("api", |w| matches!(w, Happened::TerminalKept { .. })).await;
    assert_eq!(after.len(), before.len() + 1, "only the keep: {:#?}", &after[before.len()..]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_history_is_kept_across_a_planned_restart_and_after_its_session_ends() {
    let home = Scratch::new();
    let old = daemon(&home, "aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old, "alice").await;
    api(&home, &mut alice).await;
    alice.attach("api/1").await;
    let before = alice.until_recorded("api", |w| matches!(w, Happened::Control { .. })).await;
    let successor = version::info("bbbbbbbbbbbb");
    let handed = alice.request(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    drop(alice);

    // The next daemon has it whole; Alice back within a minute (her app
    // reconnecting) records neither her leave nor her join, nor her driving
    // again.
    let new = daemon(&home, "bbbbbbbbbbbb").await;
    let mut alice = Client::owner(&new, "alice").await;
    assert_eq!(alice.history("api").await.unwrap(), before);
    let id = new.session_id("api").unwrap();
    alice.attach("api/1").await;
    alice.done(|id| ClientMsg::Kill { id, terminal: "api/1".into() }).await;
    until_ended(&mut alice, "api/1").await;
    alice.done(|id| ClientMsg::Remove { id, terminal: "api/1".into() }).await;

    // Removed, it is kept: listed as ended, read by its id, never its name.
    let all = alice.until_recorded(&proto::id_address(id), |w| *w == Happened::SessionEnded).await;
    let words: Vec<String> = all[before.len()..].iter().map(said).collect();
    assert_eq!(words, ["ended api/1", "api/1 Ended alice->-", "removed api/1 by alice", "left alice", "session ended"]);
    let ServerMsg::SessionsEnded { sessions, .. } = alice.request(|id| ClientMsg::SessionsEnded { id }).await else {
        panic!()
    };
    assert_eq!(sessions.len(), 1);
    assert_eq!((sessions[0].name.as_str(), sessions[0].entries), ("api", all.len() as u64));
    assert_eq!(alice.history("api").await.unwrap_err(), "no session called \"api\"");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_ends_at_once_is_recorded_started_before_ended() {
    let home = Scratch::new();
    let d = daemon(&home, "history").await;
    let mut alice = Client::owner(&d, "alice").await;
    api(&home, &mut alice).await;
    assert!(matches!(alice.request(start("api", &["true"])).await, ServerMsg::Created { .. }));
    let all = alice.until_recorded("api", |w| matches!(w, Happened::TerminalEnded { .. })).await;
    let words: Vec<String> = all.iter().map(said).collect();
    let started = words.iter().position(|w| w == "started api/2 by alice");
    let ended = words.iter().position(|w| w == "ended api/2");
    assert!(started.is_some() && started < ended, "{words:#?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_ends_during_a_handover_is_recorded_ended_by_the_next_daemon() {
    let home = Scratch::new();
    let fifo = home.0.join("later");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "{}", std::io::Error::last_os_error());
    let old = daemon(&home, "aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old, "alice").await;
    api(&home, &mut alice).await;
    let script = format!("read x < {}; exit 3", fifo.display());
    assert!(matches!(alice.request(start("api", &["/bin/sh", "-c", &script])).await, ServerMsg::Created { .. }));
    alice.until_recorded("api", |w| matches!(w, Happened::TerminalStarted { address, .. } if address == "api/2")).await;
    let successor = version::info("bbbbbbbbbbbb");
    let handed = alice.request(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    // It ends now, the old daemon having handed it over.
    tokio::task::spawn_blocking(move || std::fs::write(fifo, b"go\n")).await.unwrap().unwrap();
    drop(alice);
    let new = daemon(&home, "bbbbbbbbbbbb").await;
    let mut alice = Client::owner(&new, "alice").await;
    let all = alice
        .until_recorded(
            "api",
            |w| matches!(w, Happened::TerminalEnded { address, code: Some(3), .. } if address == "api/2"),
        )
        .await;
    let ended = all.iter().filter(|e| matches!(&e.what, Happened::TerminalEnded { address, .. } if address == "api/2"));
    assert_eq!(ended.count(), 1, "{all:#?}");
}

/// Issue #262: a terminal removed in the moment between its program's end
/// and its session having it as exited is recorded ended all the same,
/// before it is recorded removed.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_removed_just_as_it_exits_is_recorded_ended_then_removed() {
    let home = Scratch::new();
    let d = daemon(&home, "history").await;
    let mut alice = Client::owner(&d, "alice").await;
    api(&home, &mut alice).await;
    assert!(matches!(alice.request(start("api", &["cat"])).await, ServerMsg::Created { .. }));
    let held = LetGo(d.pause_before_removing_ended());
    alice.done(|id| ClientMsg::Kill { id, terminal: "api/2".into() }).await;
    held.0.reached.notified().await;
    alice.done(|id| ClientMsg::Remove { id, terminal: "api/2".into() }).await;
    drop(held);
    let all = alice.until_recorded("api", |w| matches!(w, Happened::TerminalEnded { .. })).await;
    let words: Vec<String> = all.iter().map(said).collect();
    let ended = words.iter().position(|w| w == "ended api/2");
    let removed = words.iter().position(|w| w == "removed api/2 by alice");
    assert!(ended.is_some() && ended < removed, "{words:#?}");
}

/// A test hook's hold, let go when dropped: a test that fails while one
/// holds still lets its daemon stop.
struct LetGo(Arc<yori_daemon::test_hooks::holds::HoldEnded>);

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.let_go();
    }
}
