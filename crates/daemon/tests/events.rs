//! Events and snapshots: what a subscriber is told,
//! per grant; an event for each kind of change, each with the next seq;
//! resuming after a seq; `Missed` when the events are gone or a subscriber
//! falls behind; titles and folders coalesced. Planned restarts and crashes
//! are in restart.rs.

use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Daemon, Grant, SessionGrants};
use yori_proto::{
    self as proto, Change, ClientMsg, Greeting, Hello, KEPT_EVENTS, PROTOCOL_VERSION, Resume, Role, ServerMsg,
    SessionInfo, TITLE_EVERY, TerminalInfo, TerminalState,
};

const WAIT: Duration = Duration::from_secs(30);

struct Client {
    id: u64,
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    /// The channel of the terminal attached last.
    channel: Option<u16>,
    /// The listing as its last snapshot and the events since say, and the
    /// seq of the last one.
    listing: Vec<SessionInfo>,
    seq: u64,
    /// Every event applied, in order.
    changes: Vec<Change>,
    /// It subscribed to one session as an Owner of the machine: its seqs
    /// (the daemon's) have gaps. A connection granted some sessions has a
    /// numbering of its own, with none.
    gaps: bool,
}

impl Client {
    async fn connect(daemon: &Arc<Daemon>, grant: Grant, buffer: usize) -> Client {
        let (ours, theirs) = tokio::io::duplex(buffer);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        let (r, w) = tokio::io::split(ours);
        let mut c = Client {
            id: 0,
            rd: proto::reader(r),
            wr: proto::writer(w),
            channel: None,
            listing: Vec::new(),
            seq: 0,
            changes: Vec::new(),
            gaps: false,
        };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: "test".into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(w)) => {
                assert!(w.capabilities.iter().any(|c| c == "events"), "{:?}", w.capabilities);
                c.id = w.client_id;
            }
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    async fn owner(daemon: &Arc<Daemon>) -> Client {
        Client::connect(daemon, Grant::Machine, 1 << 20).await
    }

    async fn send(&mut self, msg: ClientMsg) {
        let channel = if msg.is_request() { 0 } else { self.channel.expect("attach a terminal first") };
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    /// The next message, granting back the credit of what it shows, and
    /// applying an event (checked to come with the next seq; with gaps,
    /// only a later one) or a snapshot to its listing.
    async fn next(&mut self) -> ServerMsg {
        let (channel, msg) = timeout(WAIT / 2, proto::recv_on(&mut self.rd))
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for the daemon; the listing is {:#?}", self.listing))
            .unwrap()
            .expect("the daemon hung up");
        match &msg {
            ServerMsg::Attached { .. } => self.channel = Some(channel),
            ServerMsg::Snapshot { seq, sessions, .. } => (self.listing, self.seq) = (sessions.clone(), *seq),
            ServerMsg::Event { seq, change } => {
                match self.gaps {
                    false => assert_eq!(*seq, self.seq + 1, "events come in order, none missing: {change:?}"),
                    true => assert!(*seq > self.seq, "seq only grows: {seq} after {}", self.seq),
                }
                self.seq = *seq;
                change.apply(&mut self.listing);
                self.changes.push(change.clone());
            }
            _ => {}
        }
        if msg.credited() > 0 {
            let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
            proto::send_on(&mut self.wr, channel, &credit).await.unwrap();
        }
        msg
    }

    /// The next message that isn't a terminal's traffic or an event.
    async fn reply(&mut self) -> ServerMsg {
        loop {
            match self.next().await {
                news if news.is_owners_news() => {}
                ServerMsg::Output(_)
                | ServerMsg::Screen(_)
                | ServerMsg::Presence(_)
                | ServerMsg::ControlMoved(_)
                | ServerMsg::AccessChanged
                | ServerMsg::HistoryAdded { .. }
                | ServerMsg::Notice(_)
                | ServerMsg::Done { .. }
                | ServerMsg::Event { .. } => {}
                other => return other,
            }
        }
    }

    /// A new session (named after a folder that needn't exist) running `argv`.
    async fn create(&mut self, folder: &str, argv: &[&str]) -> String {
        let command = Some(argv.iter().map(|s| s.to_string()).collect());
        self.send(ClientMsg::Create {
            id: 0,
            name: None,
            command,
            cwd: Some(folder.into()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
        match self.reply().await {
            ServerMsg::Created { terminal, .. } => terminal,
            other => panic!("expected Created, got {other:?}"),
        }
    }

    async fn attach(&mut self, address: &str) {
        self.send(ClientMsg::Attach { id: 0, terminal: address.into(), cols: 80, rows: 24 }).await;
        loop {
            match self.next().await {
                ServerMsg::Attached { .. } => return,
                ServerMsg::Error { message, .. } => panic!("couldn't attach {address}: {message}"),
                _ => {}
            }
        }
    }

    /// As the driver, resize the attached terminal and wait until it has.
    async fn resized(&mut self, cols: u16) {
        self.send(ClientMsg::Resize { id: 0, cols, rows: 24 }).await;
        loop {
            if let ServerMsg::Presence(p) = self.next().await
                && p.cols == cols
            {
                return;
            }
        }
    }

    /// Subscribe: the snapshot's epoch, seq and sessions, which its
    /// listing starts from.
    async fn subscribe(&mut self, session: Option<&str>) -> (u64, u64, Vec<SessionInfo>) {
        self.send(ClientMsg::Subscribe { id: 7, session: session.map(str::to_string), after: None }).await;
        match self.reply().await {
            ServerMsg::Snapshot { id: Some(7), epoch, seq, sessions, .. } => (epoch, seq, sessions),
            other => panic!("expected a Snapshot, got {other:?}"),
        }
    }

    /// Read until its listing satisfies `cond`: the events since this
    /// was called (and since the last call, read meanwhile).
    async fn until(&mut self, cond: impl Fn(&[SessionInfo]) -> bool) -> Vec<Change> {
        let deadline = Instant::now() + WAIT;
        while !cond(&self.listing) {
            assert!(Instant::now() < deadline, "still not so; the listing is {:#?}", self.listing);
            self.next().await;
        }
        std::mem::take(&mut self.changes)
    }

    /// Read until it has applied the event `seq`.
    async fn up_to(&mut self, seq: u64) {
        while self.seq < seq {
            self.next().await;
        }
    }
}

/// The terminal numbered `n` in session `name`.
fn terminal<'a>(list: &'a [SessionInfo], name: &str, n: u32) -> Option<&'a TerminalInfo> {
    list.iter().find(|s| s.name == name)?.terminals.iter().find(|t| t.number == n)
}

#[tokio::test]
async fn a_snapshot_and_its_events_hold_only_what_the_grant_lets_the_connection_see() {
    let d = Daemon::new();
    let mut owner = Client::owner(&d).await;
    let pair = owner.create("/work/pair", &["cat"]).await;
    let secret = owner.create("/work/secret", &["cat"]).await;
    let (pair_id, secret_id) = (d.session_id("pair").unwrap(), d.session_id("secret").unwrap());
    let mut kai = Client::connect(&d, Grant::sessions([(pair_id, Role::Viewer)]), 1 << 20).await;
    let (_, from, sessions) = kai.subscribe(None).await;
    assert_eq!(sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["pair"]);
    // Named, a session it may not see is refused as one that doesn't exist.
    for name in ["secret".to_string(), yori_proto::id_address(secret_id)] {
        kai.send(ClientMsg::Subscribe { id: 1, session: Some(name.clone()), after: None }).await;
        assert_eq!(kai.reply().await, ServerMsg::Error { id: Some(1), message: format!("no session called {name:?}") });
    }
    // An owner may ask for one session.
    let mut only = Client::owner(&d).await;
    only.gaps = true;
    let (_, _, one) = only.subscribe(Some("pair")).await;
    assert_eq!(one.iter().map(|s| s.id).collect::<Vec<_>>(), [pair_id]);

    // Changes in the session it may not see, then one in its own: only that
    // one reaches it (and the owner who asked for pair alone), and nothing
    // about the other.
    owner.attach(&secret).await;
    owner.resized(100).await;
    let mut eve = Client::owner(&d).await;
    eve.attach(&pair).await;
    let eve_watches = |l: &[SessionInfo]| l[0].member(eve.id).is_some_and(|m| !m.watching.is_empty());
    for c in [&mut kai, &mut only] {
        let changes = c.until(eve_watches).await;
        for change in &changes {
            assert_eq!(change.session(), Some(pair_id), "{change:?}");
            let text = format!("{change:?}");
            assert!(!text.contains("secret") && !text.contains(&secret_id.to_string()), "{text}");
        }
    }
    // Its own numbering: every event it was told came with the next seq
    // (checked as each came), none skipped for what it may not see.
    assert!(kai.seq > from, "it was told something");
}

#[tokio::test]
async fn every_change_is_one_event_with_the_next_seq_and_the_events_rebuild_the_listing() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d).await;
    let (_, _, sessions) = alice.subscribe(None).await;
    assert!(sessions.is_empty());
    let mut changes = Vec::new();
    let me = alice.id;
    alice.changes.clear();

    // A session starts: added whole, with its terminal; she is its member;
    // its title and folder come from what the program printed.
    let script = "printf '\\033]2;first\\007\\033]7;file://host/srv/api\\007'; exec cat";
    let first = alice.create("/work/api", &["/bin/sh", "-c", script]).await;
    changes.extend(
        alice
            .until(|l| {
                l.len() == 1
                    && l[0].member(me).is_some()
                    && terminal(l, "api", 1)
                        .is_some_and(|t| t.title.as_deref() == Some("first") && t.folder.as_deref() == Some("/srv/api"))
            })
            .await,
    );
    let Change::SessionAdded(added) = &changes[0] else { panic!("{changes:?}") };
    assert_eq!((added.name.as_str(), added.terminals.len()), ("api", 1));
    let t = &added.terminals[0];
    assert!(t.command.starts_with("/bin/sh -c") && t.state == TerminalState::Running && !t.approximate, "{t:?}");
    let session = added.id;

    // Another terminal, started in a folder of its own; attaching it, she
    // watches and drives it; resizing it, its size.
    let start = ClientMsg::Start {
        id: 0,
        session: "api".into(),
        name: Some("tests".into()),
        command: Some(vec!["cat".into()]),
        cwd: Some("/work/api/tests".into()),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    alice.send(start).await;
    changes.extend(alice.until(|l| terminal(l, "api", 2).is_some()).await);
    let tests = terminal(&alice.listing, "api", 2).unwrap().clone();
    assert_eq!(tests.folder.as_deref(), Some("/work/api/tests"), "until the program says, where it started");
    alice.attach("api/tests").await;
    changes.extend(alice.until(|l| l[0].member(me).is_some_and(|m| m.driving == [tests.id])).await);
    assert_eq!(alice.listing[0].member(alice.id).unwrap().watching, [tests.id]);
    alice.resized(120).await;
    changes.extend(alice.until(|l| terminal(l, "api", 2).is_some_and(|t| t.cols == 120)).await);

    // Someone else joins, then hangs up.
    let mut bob = Client::owner(&d).await;
    bob.send(ClientMsg::Join { id: 0, session: "api".into() }).await;
    let ServerMsg::Joined { session: joined, .. } = bob.reply().await else { panic!("not joined") };
    assert!(joined.member(bob.id).is_some(), "Joined shows the session with them in it");
    changes.extend(alice.until(|l| l[0].member(bob.id).is_some()).await);
    let bob_id = bob.id;
    drop(bob);
    changes.extend(alice.until(|l| l[0].member(bob_id).is_none()).await);

    // A program ends: its state says so, and it stays listed
    // until it is removed.
    alice.send(ClientMsg::Kill { id: 0, terminal: first.clone() }).await;
    let exited_now =
        |l: &[SessionInfo]| terminal(l, "api", 1).is_some_and(|t| matches!(t.state, TerminalState::Exited { .. }));
    let mut ended = alice.until(exited_now).await;
    alice.send(ClientMsg::Remove { id: 0, terminal: first.clone() }).await;
    ended.extend(alice.until(|l| terminal(l, "api", 1).is_none()).await);
    let exited = ended.iter().position(
        |c| matches!(c, Change::Terminal { terminal, .. } if matches!(terminal.state, TerminalState::Exited { .. })),
    );
    let removed = ended.iter().position(|c| matches!(c, Change::TerminalRemoved { .. }));
    assert!(exited.is_some() && exited < removed, "{ended:?}");
    changes.extend(ended);

    // Every kind of change was told, and they rebuilt exactly what a fresh
    // snapshot says.
    let kinds = |f: fn(&Change) -> bool| changes.iter().any(f);
    assert!(kinds(|c| matches!(c, Change::SessionAdded(_))));
    assert!(kinds(|c| matches!(c, Change::Terminal { .. })));
    assert!(kinds(|c| matches!(c, Change::Member { .. })));
    assert!(kinds(|c| matches!(c, Change::MemberLeft { .. })));
    assert!(kinds(|c| matches!(c, Change::TerminalRemoved { .. })));
    let (_, now, fresh) = Client::owner(&d).await.subscribe(None).await;
    assert_eq!(now, alice.seq, "nothing else happened");
    assert_eq!(alice.listing, fresh);

    // The last terminal ends and is removed: the session goes.
    alice.send(ClientMsg::Kill { id: 0, terminal: "api/tests".into() }).await;
    alice.until(|l| terminal(l, "api", 2).is_some_and(|t| matches!(t.state, TerminalState::Exited { .. }))).await;
    alice.send(ClientMsg::Remove { id: 0, terminal: "api/tests".into() }).await;
    // Its removal empties the listing; the session's own comes next.
    let mut gone = alice.until(<[SessionInfo]>::is_empty).await;
    assert!(matches!(gone.last(), Some(Change::TerminalRemoved { .. })), "{gone:?}");
    alice.up_to(alice.seq + 1).await;
    gone.append(&mut alice.changes);
    assert_eq!(gone.last(), Some(&Change::SessionRemoved { session }));
}

#[tokio::test]
async fn a_reconnect_resumes_after_its_seq_while_the_events_are_kept_and_is_told_it_missed_them_once_they_are_not() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d).await;
    let t = alice.create("/work/api", &["cat"]).await;
    let (epoch, from, before) = alice.subscribe(None).await;
    drop(alice);

    // Changes while she is away.
    let mut bob = Client::owner(&d).await;
    bob.attach(&t).await;
    for cols in [90, 100, 110] {
        bob.resized(cols).await;
    }
    let (_, now, fresh) = Client::owner(&d).await.subscribe(None).await;
    assert!(now >= from + 4, "seq grew with every change: {from} to {now}");

    // She resumes after the seq she had: exactly the events since, in
    // order, which take what she had to what a fresh snapshot says.
    let mut again = Client::owner(&d).await;
    again.send(ClientMsg::Subscribe { id: 3, session: None, after: Some(Resume { epoch, seq: from }) }).await;
    assert_eq!(again.reply().await, ServerMsg::Resumed { id: 3, seq: now });
    (again.listing, again.seq) = (before, from);
    again.up_to(now).await;
    assert_eq!(again.changes.len() as u64, now - from, "each event it missed, once");
    assert_eq!(again.listing, fresh);
    // And live from there.
    bob.resized(91).await;
    again.until(|l| terminal(l, "api", 1).is_some_and(|t| t.cols == 91)).await;

    // From another epoch, or from a seq it never reached: missed, and a
    // fresh snapshot.
    let now = now + 1;
    for after in [Resume { epoch: epoch ^ 1, seq: from }, Resume { epoch, seq: now + 1 }] {
        again.send(ClientMsg::Subscribe { id: 4, session: None, after: Some(after) }).await;
        assert_eq!(again.reply().await, ServerMsg::Missed, "{after:?}");
        let snapshot = again.reply().await;
        assert!(
            matches!(snapshot, ServerMsg::Snapshot { id: Some(4), epoch: e, seq: s, .. } if e == epoch && s == now),
            "{snapshot:?}"
        );
    }

    // Once more than the daemon keeps have happened, what she had is gone.
    for n in 0..=KEPT_EVENTS {
        bob.send(ClientMsg::Resize { id: 0, cols: 50 + u16::try_from(n % 2).unwrap(), rows: 24 }).await;
    }
    bob.resized(70).await;
    let (_, later, _) = Client::owner(&d).await.subscribe(None).await;
    assert!(later > now + KEPT_EVENTS as u64, "{later}");
    let mut last = Client::owner(&d).await;
    last.send(ClientMsg::Subscribe { id: 5, session: None, after: Some(Resume { epoch, seq: now }) }).await;
    assert_eq!(last.reply().await, ServerMsg::Missed);
    assert!(matches!(last.reply().await, ServerMsg::Snapshot { id: Some(5), seq, .. } if seq == later));
    // The newest it keeps are still there to resume from.
    last.send(ClientMsg::Subscribe { id: 6, session: None, after: Some(Resume { epoch, seq: later - 10 }) }).await;
    assert_eq!(last.reply().await, ServerMsg::Resumed { id: 6, seq: later });
}

#[tokio::test]
async fn a_subscriber_that_stops_reading_is_sent_missed_and_a_fresh_snapshot_never_a_backlog() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d).await;
    let t = alice.create("/work/api", &["cat"]).await;
    alice.attach(&t).await;
    // A connection with little room in flight subscribes, then stops reading.
    let mut slow = Client::connect(&d, Grant::Machine, 4096).await;
    let (_, from, _) = slow.subscribe(None).await;
    // Many more changes than it may be owed, all done before it reads again.
    for n in 0..3 * KEPT_EVENTS {
        alice.send(ClientMsg::Resize { id: 0, cols: 60 + u16::try_from(n % 2).unwrap(), rows: 24 }).await;
    }
    alice.resized(70).await;
    let (_, now, fresh) = Client::owner(&d).await.subscribe(None).await;

    // It reads again: some events in order, then `Missed` and a fresh
    // snapshot, never all it missed.
    loop {
        match slow.next().await {
            ServerMsg::Event { .. } => {}
            ServerMsg::Missed => break,
            other => panic!("expected events then Missed, got {other:?}"),
        }
    }
    let sent = slow.seq - from;
    assert!(sent <= KEPT_EVENTS as u64 + 256, "it was sent a backlog of {sent} events");
    match slow.next().await {
        ServerMsg::Snapshot { id: None, seq, sessions, .. } => {
            assert_eq!((seq, sessions), (now, fresh), "the sessions as they are now");
        }
        other => panic!("expected a fresh snapshot, got {other:?}"),
    }
    // And live from there.
    slow.changes.clear();
    alice.resized(71).await;
    let next = slow.until(|l| terminal(l, "api", 1).is_some_and(|t| t.cols == 71)).await;
    // The resize, as one change; the folder its holder reads (at most once
    // a second, whenever it comes) may be told just before it.
    let resized = next.iter().filter(|c| matches!(c, Change::Terminal { terminal, .. } if terminal.cols == 71)).count();
    assert!(resized == 1 && next.iter().all(|c| matches!(c, Change::Terminal { .. })), "{next:?}");
}

#[tokio::test]
async fn titles_and_folders_are_told_at_most_once_per_terminal_per_100_ms_and_the_latest_is_told() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d).await;
    alice.subscribe(None).await;
    alice.changes.clear();
    // A program that sets its title and folder 300 times, as fast as it
    // can (a bounded loop), then its title once more.
    let script = "i=0; while [ $i -lt 300 ]; do printf '\\033]2;t%d\\007\\033]7;file://h/d%d\\007' $i $i; \
                  i=$((i+1)); done; printf '\\033]2;last\\007'; exec cat";
    let started = Instant::now();
    alice.create("/work/loop", &["/bin/sh", "-c", script]).await;
    let changes = alice.until(|l| terminal(l, "loop", 1).is_some_and(|t| t.title.as_deref() == Some("last"))).await;
    let took = started.elapsed();
    let titles: Vec<Option<String>> = changes
        .iter()
        .filter_map(|c| match c {
            Change::Terminal { terminal, .. } => Some(terminal.title.clone()),
            Change::SessionAdded(s) => Some(s.terminals[0].title.clone()),
            _ => None,
        })
        .collect();
    let told = titles.windows(2).filter(|w| w[0] != w[1]).count() + 1;
    let most = usize::try_from(took.as_millis() / TITLE_EVERY.as_millis()).unwrap() + 2;
    assert!(told <= most, "{told} titles told in {took:?}: {titles:?}");
    let shown = terminal(&alice.listing, "loop", 1).unwrap();
    assert_eq!(shown.folder.as_deref(), Some("/d299"), "the latest folder, with the latest title");
}

#[tokio::test]
async fn a_seq_from_a_subscription_of_one_session_resumes_only_that_on_another_connection() {
    let d = Daemon::new();
    let mut owner = Client::owner(&d).await;
    owner.create("/work/api", &["cat"]).await;
    owner.create("/work/web", &["cat"]).await;
    // On one connection she follows only `api`, then that connection goes.
    let mut first = Client::owner(&d).await;
    let (epoch, seq, sessions) = first.subscribe(Some("api")).await;
    assert_eq!(sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["api"]);
    drop(first);
    // On another, a resume of every session from that seq would skip `web`,
    // which she was never sent: missed, and a snapshot of both.
    let mut again = Client::owner(&d).await;
    again.send(ClientMsg::Subscribe { id: 2, session: None, after: Some(Resume { epoch, seq }) }).await;
    assert_eq!(again.reply().await, ServerMsg::Missed);
    let ServerMsg::Snapshot { id: Some(2), sessions, epoch: all, .. } = again.reply().await else {
        panic!("no snapshot")
    };
    assert_eq!(sessions.len(), 2);
    assert_ne!(all, epoch, "a subscription of one session is told an epoch of its own");
    // So would `web` alone; `api` alone resumes.
    again.send(ClientMsg::Subscribe { id: 3, session: Some("web".into()), after: Some(Resume { epoch, seq }) }).await;
    assert_eq!(again.reply().await, ServerMsg::Missed);
    assert!(matches!(again.reply().await, ServerMsg::Snapshot { id: Some(3), .. }));
    again.send(ClientMsg::Subscribe { id: 4, session: Some("api".into()), after: Some(Resume { epoch, seq }) }).await;
    assert!(matches!(again.reply().await, ServerMsg::Resumed { id: 4, .. }));
}

#[tokio::test]
async fn a_viewer_granted_another_session_while_away_has_it_after_resuming() {
    let d = Daemon::new();
    let mut owner = Client::owner(&d).await;
    owner.create("/work/pair", &["cat"]).await;
    let secret = owner.create("/work/secret", &["cat"]).await;
    let (pair_id, secret_id) = (d.session_id("pair").unwrap(), d.session_id("secret").unwrap());
    // Her transport grants her a viewer of pair; she subscribes, then goes.
    let grants = SessionGrants::default();
    grants.give(pair_id, Role::Viewer);
    let mut kai = Client::connect(&d, Grant::Sessions(grants.clone()), 1 << 20).await;
    let (epoch, seq, had) = kai.subscribe(None).await;
    assert_eq!(had.iter().map(|s| s.id).collect::<Vec<_>>(), [pair_id]);
    drop(kai);
    // Meanwhile she is granted secret too, and it changes.
    grants.give(secret_id, Role::Viewer);
    owner.attach(&secret).await;
    owner.resized(100).await;
    // She resumes from where she was: she ends up with secret, whole.
    let mut again = Client::connect(&d, Grant::Sessions(grants), 1 << 20).await;
    (again.listing, again.seq) = (had, seq);
    again.send(ClientMsg::Subscribe { id: 1, session: None, after: Some(Resume { epoch, seq }) }).await;
    again.until(|l| terminal(l, "secret", 1).is_some_and(|t| t.cols == 100)).await;
    assert_eq!(again.listing.iter().map(|s| s.id).collect::<Vec<_>>(), [pair_id, secret_id]);
}

#[tokio::test]
async fn a_subscriber_with_a_backlog_is_told_a_terminal_exited_before_its_channel_says_exited() {
    let d = Daemon::new();
    let mut owner = Client::owner(&d).await;
    let busy = owner.create("/work/busy", &["cat"]).await;
    let ends = owner.create("/work/ends", &["cat"]).await;
    owner.attach(&busy).await;
    // Ann watches the sessions and the terminal that will end, on a
    // connection with little room in flight; then she stops reading.
    let mut ann = Client::connect(&d, Grant::Machine, 4096).await;
    ann.subscribe(None).await;
    ann.attach(&ends).await;
    // A backlog of changes she hasn't read (fewer than overflow her queue).
    for n in 0..600 {
        owner.send(ClientMsg::Resize { id: 0, cols: 60 + u16::try_from(n % 2).unwrap(), rows: 24 }).await;
    }
    owner.resized(70).await;
    // The other terminal ends.
    let mut kim = Client::owner(&d).await;
    kim.attach(&ends).await;
    kim.send(ClientMsg::Kill { id: 0, terminal: ends.clone() }).await;
    while !matches!(kim.next().await, ServerMsg::Exited { .. }) {}
    // She reads again: by the time her channel says it exited, what she
    // was told of the sessions says so too.
    loop {
        if let ServerMsg::Exited { .. } = ann.next().await {
            let listed = terminal(&ann.listing, "ends", 1).map(|t| t.state.clone());
            assert!(
                matches!(listed, None | Some(TerminalState::Exited { .. })),
                "Exited came while her listing said {listed:?} (seq {})",
                ann.seq
            );
            break;
        }
    }
}

#[tokio::test]
async fn a_subscriber_that_resumes_on_its_connection_is_told_a_terminal_exited_before_its_channel_says_exited() {
    let d = Daemon::new();
    let mut owner = Client::owner(&d).await;
    let busy = owner.create("/work/busy", &["cat"]).await;
    let ends = owner.create("/work/ends", &["cat"]).await;
    owner.attach(&busy).await;
    // Ann subscribes on a connection with little room in flight, attaches
    // the terminal that will end, and stops reading.
    let mut ann = Client::connect(&d, Grant::Machine, 4096).await;
    let (epoch, from, had) = ann.subscribe(None).await;
    ann.attach(&ends).await;
    // Many batches of changes she hasn't read, then the terminal ends.
    for n in 0..600 {
        owner.send(ClientMsg::Resize { id: 0, cols: 60 + u16::try_from(n % 2).unwrap(), rows: 24 }).await;
    }
    owner.resized(70).await;
    let mut kim = Client::owner(&d).await;
    kim.attach(&ends).await;
    kim.send(ClientMsg::Kill { id: 0, terminal: ends.clone() }).await;
    while !matches!(kim.next().await, ServerMsg::Exited { .. }) {}
    // She subscribes again on the same connection, resuming after the seq
    // she had: everything since is queued again, the terminal's end among
    // the last of it.
    ann.send(ClientMsg::Subscribe { id: 9, session: None, after: Some(Resume { epoch, seq: from }) }).await;
    let mut resumed = false;
    loop {
        match ann.next().await {
            ServerMsg::Resumed { id: 9, .. } => {
                // What the old subscription had sent came before: from here
                // on, the events after `from`.
                (ann.listing, ann.seq, resumed) = (had.clone(), from, true);
            }
            ServerMsg::Exited { .. } => {
                assert!(resumed, "Exited came before the resume was answered");
                let listed = terminal(&ann.listing, "ends", 1).map(|t| t.state.clone());
                assert!(
                    matches!(listed, None | Some(TerminalState::Exited { .. })),
                    "Exited came while her listing said {listed:?} (seq {})",
                    ann.seq
                );
                break;
            }
            _ => {}
        }
    }
}

/// Keeping, removing and a full session letting go
/// of the first to exit are each told as events, and they add up to what
/// a fresh snapshot says.
#[tokio::test]
async fn keep_remove_and_the_exited_cap_are_events_that_add_up_to_a_fresh_snapshot() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d).await;
    let first = alice.create("/work/api", &["cat"]).await;
    alice.subscribe(None).await;
    alice.send(ClientMsg::Keep { id: 0, terminal: first.clone(), keep: true }).await;
    alice.until(|l| terminal(l, "api", 1).is_some_and(|t| t.keep)).await;
    // One more exited terminal than a session keeps: the first to exit goes.
    let last = yori_proto::MAX_EXITED as u32 + 2;
    for n in 2..=last {
        let start = ClientMsg::Start {
            id: 0,
            session: "api".into(),
            name: None,
            command: Some(vec!["cat".into()]),
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        };
        alice.send(start).await;
        alice.until(|l| terminal(l, "api", n).is_some()).await;
        alice.send(ClientMsg::Kill { id: 0, terminal: format!("api/{n}") }).await;
        alice.until(|l| terminal(l, "api", n).is_some_and(|t| matches!(t.state, TerminalState::Exited { .. }))).await;
    }
    alice.until(|l| terminal(l, "api", 2).is_none()).await;
    assert!(terminal(&alice.listing, "api", 3).is_some(), "only the first to exit went");
    alice.send(ClientMsg::Remove { id: 0, terminal: "api/3".into() }).await;
    alice.until(|l| terminal(l, "api", 3).is_none()).await;
    alice.send(ClientMsg::Keep { id: 0, terminal: first.clone(), keep: false }).await;
    alice.until(|l| terminal(l, "api", 1).is_some_and(|t| !t.keep)).await;
    let (_, now, fresh) = Client::owner(&d).await.subscribe(None).await;
    assert_eq!(now, alice.seq, "nothing else happened");
    assert_eq!(alice.listing, fresh);
    alice.send(ClientMsg::Kill { id: 0, terminal: first }).await;
    alice.until(|l| terminal(l, "api", 1).is_some_and(|t| matches!(t.state, TerminalState::Exited { .. }))).await;
}

/// The foreground program of terminal 1 of session `name`, by name.
fn program_of(list: &[SessionInfo], name: &str) -> Option<String> {
    terminal(list, name, 1)?.program.as_ref().map(|p| p.name.clone())
}

#[tokio::test]
async fn the_program_is_told_when_a_shell_starts_a_child_and_again_when_the_child_ends() {
    // What runs in a terminal's foreground, told as events
    // only when it changes.
    let d = Daemon::new();
    let mut alice = Client::owner(&d).await;
    alice.subscribe(None).await;
    let shell = alice.create("/work/prog", &["/bin/sh", "-i"]).await;
    alice.until(|l| program_of(l, "prog").as_deref() == Some("sh")).await;
    alice.attach(&shell).await;
    alice.send(ClientMsg::Input(b"sleep 30\r".to_vec().into())).await;
    alice.until(|l| program_of(l, "prog").as_deref() == Some("sleep")).await;
    let shown = terminal(&alice.listing, "prog", 1).unwrap().program.clone().unwrap();
    assert_eq!(shown.script, None, "sleep is no interpreter");
    // Ctrl-C ends it; the shell is in the foreground again.
    alice.send(ClientMsg::Input(b"\x03".to_vec().into())).await;
    let changes = alice.until(|l| program_of(l, "prog").as_deref() == Some("sh")).await;
    let told: Vec<Option<String>> = changes
        .iter()
        .filter_map(|c| match c {
            Change::Terminal { terminal, .. } => Some(terminal.program.as_ref().map(|p| p.name.clone())),
            _ => None,
        })
        .collect();
    assert!(told.contains(&Some("sh".into())), "{told:?}");
    // The snapshot and the events since add up to a fresh snapshot.
    let (_, now, fresh) = Client::owner(&d).await.subscribe(None).await;
    alice.up_to(now).await;
    assert_eq!(alice.listing, fresh);
    // Once the program ends, nothing runs in it.
    alice.send(ClientMsg::Kill { id: 0, terminal: shell }).await;
    alice.until(|l| terminal(l, "prog", 1).is_some_and(|t| matches!(t.state, TerminalState::Exited { .. }))).await;
    assert_eq!(terminal(&alice.listing, "prog", 1).unwrap().program, None);
}

#[tokio::test]
async fn a_terminal_whose_program_reports_no_folder_lists_where_its_foreground_process_is() {
    // A plain shell never reports its
    // folder (OSC 7). Its foreground process's folder is listed, and
    // follows a `cd`; a folder the program reports still wins.
    let dir = std::env::temp_dir().join(format!("yori-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["fold", "fold/lib", "fold/docs"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let dir = dir.canonicalize().unwrap();
    let (start, lib, docs) = (dir.join("fold"), dir.join("fold/lib"), dir.join("fold/docs"));
    let shown = |p: &std::path::Path| Some(p.display().to_string());
    let d = Daemon::new();
    let mut alice = Client::owner(&d).await;
    alice.subscribe(None).await;
    let shell = alice.create(&start.display().to_string(), &["/bin/sh", "-i"]).await;
    let folder = |l: &[SessionInfo]| terminal(l, "fold", 1).and_then(|t| t.folder.clone());
    alice.until(|l| program_of(l, "fold").as_deref() == Some("sh")).await;
    assert_eq!(folder(&alice.listing), shown(&start));
    alice.attach(&shell).await;
    alice.send(ClientMsg::Input(format!("cd '{}'\r", lib.display()).into_bytes().into())).await;
    alice.until(|l| folder(l) == shown(&lib)).await;
    // The program reports one: it wins over the one read, from then on.
    alice.send(ClientMsg::Input(b"printf '\\033]7;file://host/srv/reported\\007'\r".to_vec().into())).await;
    alice.until(|l| folder(l).as_deref() == Some("/srv/reported")).await;
    alice.send(ClientMsg::Input(format!("cd '{}' && sleep 30\r", docs.display()).into_bytes().into())).await;
    let mut changes = alice.until(|l| program_of(l, "fold").as_deref() == Some("sleep")).await;
    alice.send(ClientMsg::Input(b"\x03".to_vec().into())).await;
    // Told after sleep's folder (the holder says the folder after the
    // program it read with it), so that folder came and changed nothing.
    changes.extend(alice.until(|l| program_of(l, "fold").as_deref() == Some("sh")).await);
    assert_eq!(folder(&alice.listing).as_deref(), Some("/srv/reported"));
    let docs_shown = docs.display().to_string();
    assert!(!format!("{changes:?}").contains(&docs_shown), "{changes:?}");
    alice.send(ClientMsg::Kill { id: 0, terminal: shell }).await;
    alice.until(|l| terminal(l, "fold", 1).is_some_and(|t| matches!(t.state, TerminalState::Exited { .. }))).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_interpreters_script_is_told_by_its_file_name_and_never_its_arguments() {
    if std::process::Command::new("python3").arg("-c").arg("").status().is_err() {
        eprintln!("skipped: no python3 here");
        return;
    }
    // A scratch folder of this test's own, with a script that waits.
    let dir = std::env::temp_dir().join(format!("yori-prog-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let agent = dir.join("agent.py");
    std::fs::write(&agent, "import time\ntime.sleep(30)\n").unwrap();
    let d = Daemon::new();
    let mut alice = Client::owner(&d).await;
    alice.subscribe(None).await;
    alice.changes.clear();
    let shell = alice.create("/work/py", &["/bin/sh", "-i"]).await;
    alice.until(|l| program_of(l, "py").as_deref() == Some("sh")).await;
    alice.attach(&shell).await;
    let typed = format!("python3 {} --token hunter2-s3cret\r", agent.display());
    alice.send(ClientMsg::Input(typed.into_bytes().into())).await;
    let script = |l: &[SessionInfo]| terminal(l, "py", 1)?.program.clone()?.script;
    let mut changes = alice.until(|l| script(l).as_deref() == Some("agent.py")).await;
    let program = terminal(&alice.listing, "py", 1).unwrap().program.clone().unwrap();
    assert!(program.name.starts_with("python3"), "{program:?}");
    alice.send(ClientMsg::Input(b"\x03".to_vec().into())).await;
    changes.extend(alice.until(|l| program_of(l, "py").as_deref() == Some("sh")).await);
    // Code on the command line is no script.
    alice.send(ClientMsg::Input(b"python3 -c 'import time; time.sleep(30)' hunter2-s3cret\r".to_vec().into())).await;
    changes.extend(alice.until(|l| program_of(l, "py").is_some_and(|p| p.starts_with("python3"))).await);
    assert_eq!(script(&alice.listing), None);
    alice.send(ClientMsg::Input(b"\x03".to_vec().into())).await;
    changes.extend(alice.until(|l| program_of(l, "py").as_deref() == Some("sh")).await);
    // No argument ever reached a subscriber, nor the folder it ran from.
    let told = format!("{changes:?}");
    assert!(!told.contains("hunter2") && !told.contains(&*dir.to_string_lossy()), "{told}");
    let _ = std::fs::remove_dir_all(&dir);
}
