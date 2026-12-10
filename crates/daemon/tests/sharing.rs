//! Several people in one session: who sees what, and whose keys count;
//! and the channels and credit of protocol version 4.

use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Daemon, Grant, SessionGrants};
use yori_proto::{
    self as proto, CHANNEL_CREDIT, ClientMsg, Greeting, Hello, MAX_CHANNELS, PROTOCOL_VERSION, Presence, Role,
    ServerMsg, SessionInfo,
};

/// What a daemon of this build says it can do, in the order it says it.
#[rustfmt::skip]
const BUILT: [&str; 37] = [
    "sessions", "events", "keep", "exec", "files", "put", "trust", "machines", "pairing", "invites", "in-place",
    "structure", "program", "leave-for-good", "history", "update", "asks", "roles", "control-news", "access-news",
    "agent-status", "session-history", "agent-list", "seen", "orchestrate", "shared", "private-move",
    "machine-seen", "reach-kind", "nearby-pushed", "restarting", "release", "worktrees", "worktree-sizes",
    "conversation", "relay", "chat",
];

/// How long anything a test waits for may take: its terminals run real
/// programs, which a loaded machine can be slow to start.
use crate::support;
use support::{eventually, holds};

const WAIT: Duration = Duration::from_secs(30);

fn subscribe(id: u64) -> ClientMsg {
    ClientMsg::Subscribe { id, session: None, after: None }
}

/// One connection. Attaches one terminal at a time (attaching another
/// closes the channel of the last), as `yori attach` does, except where a
/// test opens several channels itself.
struct Client {
    id: u64,
    daemon: Arc<Daemon>,
    role: Role,
    /// For a viewer or an editor: the sessions their transport granted
    /// them a role in, which [`Client::attach`] adds to, as an invite
    /// accepted for that session would. An owner owns the machine.
    grants: Option<SessionGrants>,
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    /// The channel of the terminal attached last, while it is open.
    channel: Option<u16>,
    /// Credit is granted back for each redraw and output as it is read, as
    /// a client that keeps up does. A stalled client doesn't.
    granting: bool,
    /// Everything the session showed this client so far.
    seen: String,
    /// The screen the daemon drew when this client attached.
    attached_screen: Bytes,
    presence: Option<Presence>,
    presences: usize,
    /// Every redraw sent after falling behind (`Screen`).
    redraws: Vec<Bytes>,
    /// The screen as this client has been drawn it, as a terminal would show it.
    view: Option<yori_vt::Screen>,
    /// The sessions as its last snapshot and the events since say.
    listing: Vec<SessionInfo>,
    /// The version it said hello in, whose shape it reads.
    version: u32,
}

impl Client {
    async fn connect(daemon: &std::sync::Arc<Daemon>, name: &str, role: Role) -> Client {
        Client::connect_buffered(daemon, name, role, 1 << 20).await
    }

    /// As [`Client::connect`], with at most `buffer` bytes in flight from
    /// the daemon while this client isn't reading.
    async fn connect_buffered(daemon: &std::sync::Arc<Daemon>, name: &str, role: Role, buffer: usize) -> Client {
        Client::connect_as(daemon, name, role, buffer, PROTOCOL_VERSION).await
    }

    async fn connect_as(
        daemon: &std::sync::Arc<Daemon>,
        name: &str,
        role: Role,
        buffer: usize,
        version: u32,
    ) -> Client {
        let (ours, theirs) = tokio::io::duplex(buffer);
        let (r, w) = tokio::io::split(theirs);
        let grants = (role != Role::Owner).then(SessionGrants::default);
        let grant = grants.clone().map_or(Grant::Machine, Grant::Sessions);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        let (r, w) = tokio::io::split(ours);
        let mut c = Client {
            id: 0,
            daemon: daemon.clone(),
            role,
            grants,
            rd: proto::reader(r),
            wr: proto::writer(w),
            channel: None,
            granting: true,
            seen: String::new(),
            attached_screen: Bytes::new(),
            presence: None,
            presences: 0,
            redraws: Vec::new(),
            view: None,
            listing: Vec::new(),
            version,
        };
        proto::send_hello(&mut c.wr, &Hello { version, name: name.into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(w)) => {
                // A grant of no sessions yet says Viewer.
                assert_eq!(w.role, if role == Role::Owner { Role::Owner } else { Role::Viewer });
                assert_eq!(w.capabilities, BUILT, "only what is built is advertised");
                c.id = w.client_id;
            }
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    /// Send `msg`: a request on channel 0, anything else on the channel
    /// of the terminal attached last.
    async fn send(&mut self, msg: ClientMsg) {
        let channel = if msg.is_request() { 0 } else { self.channel.expect("attach a terminal first") };
        self.send_on(channel, msg).await;
    }

    async fn send_on(&mut self, channel: u16, msg: ClientMsg) {
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    async fn next(&mut self) -> ServerMsg {
        self.next_on().await.1
    }

    /// The next message and the channel it came on, passing over events
    /// (applied to its listing) and the session history's news (an owner's
    /// subscription is told each entry as it is kept, which may come before
    /// the answer to the request that made it): these tests are about
    /// terminals.
    async fn next_on(&mut self) -> (u16, ServerMsg) {
        loop {
            match self.recv_any().await {
                (_, ServerMsg::Event { .. } | ServerMsg::HistoryAdded { .. }) => {}
                (_, news) if news.is_owners_news() => {}
                other => return other,
            }
        }
    }

    /// Subscribe, and read until its listing (the snapshot, then each
    /// event applied to it) satisfies `cond`.
    async fn until_listed(&mut self, cond: impl Fn(&[SessionInfo]) -> bool) -> Vec<SessionInfo> {
        self.send_on(0, subscribe(0)).await;
        let mut subscribed = false;
        loop {
            if let (_, ServerMsg::Snapshot { .. }) = self.recv_any().await {
                subscribed = true;
            }
            if subscribed && cond(&self.listing) {
                return self.listing.clone();
            }
        }
    }

    /// The next message, whatever it is, and the channel it came on.
    async fn recv_any(&mut self) -> (u16, ServerMsg) {
        let frame = timeout(WAIT, proto::recv_frame(&mut self.rd))
            .await
            .expect("timed out waiting for the daemon")
            .unwrap()
            .expect("the daemon hung up");
        let (channel, msg) = proto::decode_server_on(&frame, self.version).unwrap();
        match &msg {
            ServerMsg::Output(b) => {
                self.seen.push_str(&String::from_utf8_lossy(b));
                if let Some(view) = &mut self.view {
                    view.feed(b);
                }
            }
            ServerMsg::Screen(b) => {
                self.seen.push_str(&String::from_utf8_lossy(b));
                self.redraws.push(b.clone());
                let (cols, rows) = self.view.as_ref().map_or((80, 24), |v| v.size());
                self.view = yori_vt::Screen::new(cols, rows).ok();
                if let Some(view) = &mut self.view {
                    view.feed(b);
                }
            }
            ServerMsg::Attached { screen, cols, rows, .. } => {
                self.channel = Some(channel);
                self.seen.push_str(&String::from_utf8_lossy(screen));
                self.attached_screen = screen.clone();
                self.view = yori_vt::Screen::new(*cols, *rows).ok();
                if let Some(view) = &mut self.view {
                    view.feed(screen);
                }
            }
            ServerMsg::Presence(p) => {
                self.presence = Some(p.clone());
                self.presences += 1;
                if let Some(view) = &mut self.view {
                    let _ = view.resize(p.cols, p.rows);
                }
            }
            ServerMsg::Closed if self.channel == Some(channel) => self.channel = None,
            ServerMsg::Snapshot { sessions, .. } => self.listing.clone_from(sessions),
            ServerMsg::Event { change, .. } => change.apply(&mut self.listing),
            _ => {}
        }
        let credited = msg.credited();
        if self.granting && credited > 0 {
            self.send_on(channel, ClientMsg::Credit { bytes: u32::try_from(credited).unwrap() }).await;
        }
        (channel, msg)
    }

    /// Read until the screen this client was drawn shows `text`.
    async fn until_shows(&mut self, text: &str) {
        while !self.view.as_ref().is_some_and(|v| v.text().contains(text)) {
            self.next().await;
        }
    }

    /// A viewer or editor is granted their role in `session` (as an invite
    /// would), from now on.
    fn invited_to(&self, session: &str) {
        if let Some(grants) = &self.grants {
            let id = self.daemon.session_id(session).expect("no such session to be granted");
            grants.give(id, self.role);
        }
    }

    /// Close the channel of the terminal attached last, if one is open.
    async fn detach(&mut self) {
        if let Some(channel) = self.channel {
            self.send_on(channel, ClientMsg::Close).await;
            while self.next_on().await != (channel, ServerMsg::Closed) {}
        }
    }

    async fn attach(&mut self, session: &str) {
        self.detach().await;
        self.invited_to(session.split('/').next().unwrap());
        self.send(ClientMsg::Attach { id: 0, terminal: session.into(), cols: 80, rows: 24 }).await;
        loop {
            match self.next().await {
                ServerMsg::Attached { .. } => return,
                ServerMsg::Error { message: e, .. } => panic!("attach failed: {e}"),
                _ => {}
            }
        }
    }

    /// Read until the session has shown `text`.
    async fn until_seen(&mut self, text: &str) {
        while !self.seen.contains(text) {
            self.next().await;
        }
    }

    async fn until_driver(&mut self, driver: Option<u64>) {
        while self.presence.as_ref().map(|p| p.driver) != Some(driver) {
            self.next().await;
        }
    }

    async fn until_error(&mut self) -> String {
        loop {
            if let ServerMsg::Error { message: e, .. } = self.next().await {
                return e;
            }
        }
    }

    /// The next notice told as a value (version 20 on).
    async fn until_notice(&mut self) -> yori_proto::Notice {
        loop {
            if let ServerMsg::Notice(n) = self.next().await {
                return n;
            }
        }
    }
}

#[tokio::test]
async fn one_driver_many_watchers() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    owner
        .send(ClientMsg::Create {
            id: 0,
            name: Some("pair".into()),
            command: Some(vec!["cat".into()]),
            cwd: Some("/".into()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/pair".into() });
    owner.attach("session").await;
    owner.until_driver(Some(owner.id)).await;

    let mut editor = Client::connect(&daemon, "editor", Role::Editor).await;
    editor.attach("session").await;
    let mut viewer = Client::connect(&daemon, "viewer", Role::Viewer).await;
    viewer.attach("session").await;

    // The driver's keys reach the program, and everyone sees the result.
    owner.send(ClientMsg::Input(b"from-owner\r".to_vec().into())).await;
    editor.until_seen("from-owner").await;
    viewer.until_seen("from-owner").await;

    // A viewer can't type or ask for control, and isn't allowed to start sessions.
    viewer.send(ClientMsg::Input(b"from-viewer\r".to_vec().into())).await;
    viewer.send(ClientMsg::TakeControl { id: 0 }).await;
    assert!(viewer.until_error().await.contains("viewers can't drive"));
    viewer
        .send(ClientMsg::Create {
            id: 0,
            name: None,
            command: None,
            cwd: Some("/".into()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    assert!(viewer.until_error().await.contains("only an owner"));

    // An editor asks; the driver is asked and hands over.
    editor.send(ClientMsg::TakeControl { id: 0 }).await;
    loop {
        if owner.next().await == (ServerMsg::ControlRequested { by: editor.id }) {
            break;
        }
    }
    owner.send(ClientMsg::GiveControl { id: 0, to: editor.id }).await;
    viewer.until_driver(Some(editor.id)).await;

    // Now the editor's keys count and the owner's don't.
    owner.send(ClientMsg::Input(b"stale-owner\r".to_vec().into())).await;
    editor.send(ClientMsg::Input(b"from-editor\r".to_vec().into())).await;
    viewer.until_seen("from-editor").await;
    assert!(!viewer.seen.contains("from-viewer"));
    assert!(!viewer.seen.contains("stale-owner"));

    // Someone joining late gets the current screen straight away.
    let mut late = Client::connect(&daemon, "late", Role::Viewer).await;
    late.attach("session").await;
    assert!(late.seen.contains("from-owner") && late.seen.contains("from-editor"), "{:?}", late.seen);

    // When the driver leaves, nobody drives until someone takes control.
    drop(editor);
    viewer.until_driver(None).await;
    owner.send(ClientMsg::TakeControl { id: 0 }).await;
    viewer.until_driver(Some(owner.id)).await;

    // An owner can end the terminal; everyone is told.
    owner.send(ClientMsg::Kill { id: 0, terminal: "session".into() }).await;
    loop {
        if let ServerMsg::Exited { .. } = viewer.next().await {
            break;
        }
    }
    // It stays listed, exited, until removed.
    let exited = |l: &[SessionInfo]| {
        l.iter().flat_map(|s| &s.terminals).any(|t| matches!(t.state, yori_proto::TerminalState::Exited { .. }))
    };
    owner.until_listed(exited).await;
    owner.send(ClientMsg::Remove { id: 0, terminal: "session".into() }).await;
    owner.until_listed(<[SessionInfo]>::is_empty).await;
}

#[tokio::test]
async fn an_owner_takes_control_without_asking() {
    let daemon = Daemon::new();
    let mut a = Client::connect(&daemon, "a", Role::Owner).await;
    a.send(ClientMsg::Create {
        id: 0,
        name: None,
        command: Some(vec!["cat".into()]),
        cwd: Some("/".into()),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    })
    .await;
    let ServerMsg::Created { id: 0, terminal: session } = a.next().await else { panic!() };
    // An editor drives it (she attached it first); the owner takes it
    // from her, another person (D26), without asking.
    let mut e = Client::connect(&daemon, "e", Role::Editor).await;
    e.attach(&session).await;
    e.until_driver(Some(e.id)).await;
    a.attach(&session).await;
    a.until_driver(Some(e.id)).await;
    a.send(ClientMsg::TakeControl { id: 0 }).await;
    e.until_driver(Some(a.id)).await;
}

#[tokio::test]
async fn a_legacy_client_of_any_version_but_0_1_1s_is_refused_saying_to_update_the_other_side() {
    for version in [1, PROTOCOL_VERSION - 1, PROTOCOL_VERSION + 1] {
        let daemon = Daemon::new();
        let release = yori_version::Version::parse(&daemon.build().version).release.to_string();
        let (mut rd, mut wr) = legacy_connection(&daemon);
        proto::send_hello(&mut wr, &Hello { version, name: "other".into() }).await.unwrap();
        let greeting = proto::recv_greeting(&mut rd).await.unwrap().unwrap();
        let why = format!("this machine runs Yori {release}, which speaks to 0.1.1 and later: update the other side");
        assert_eq!(greeting, Greeting::Refused(why), "version {version}");
    }
}

#[tokio::test]
async fn a_message_a_legacy_client_sends_that_the_daemon_cant_read_fails_alone() {
    // Answered with an error on its channel, the connection kept.
    let daemon = Daemon::new();
    let (mut rd, mut wr) = legacy_connection(&daemon);
    proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "other".into() }).await.unwrap();
    let greeting = proto::recv_greeting(&mut rd).await.unwrap().unwrap();
    assert!(matches!(greeting, Greeting::Welcome(_)), "{greeting:?}");
    // An owner is told the latest release first.
    let told: (u16, ServerMsg) = proto::recv_on(&mut rd).await.unwrap().unwrap();
    assert_eq!(told, (0, ServerMsg::Release { latest: None }));
    // Channel 0, then a variant no build has: its refusal comes after
    // the rest of what an owner is told by itself.
    proto::send_frame(&mut wr, bytes::Bytes::from_static(&[0, 0xff, 0x7f])).await.unwrap();
    let (channel, msg) = loop {
        let (channel, msg): (u16, ServerMsg) = proto::recv_on(&mut rd).await.unwrap().unwrap();
        if !msg.is_owners_news() {
            break (channel, msg);
        }
    };
    assert_eq!(channel, 0);
    let ServerMsg::Error { id: None, message } = msg else { panic!("{msg:?}") };
    assert!(message.contains("couldn't read that message"), "{message}");
    // And the connection goes on.
    proto::send_on(&mut wr, 0, &ClientMsg::Status { id: 7 }).await.unwrap();
    loop {
        let (_, msg): (u16, ServerMsg) = proto::recv_on(&mut rd).await.unwrap().unwrap();
        if let ServerMsg::Status { id, .. } = msg {
            assert_eq!(id, 7);
            break;
        }
    }
}

/// A connection to `daemon` as Owner of the machine, before its hello.
fn legacy_connection(
    daemon: &Arc<Daemon>,
) -> (proto::Reader<ReadHalf<DuplexStream>>, proto::Writer<WriteHalf<DuplexStream>>) {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (r, w) = tokio::io::split(theirs);
    tokio::spawn(daemon.clone().serve(r, w, Grant::Machine));
    let (r, w) = tokio::io::split(ours);
    (proto::reader(r), proto::writer(w))
}

#[tokio::test]
async fn a_late_joiner_is_drawn_the_programs_screen() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    let script = r"printf '\033]2;build log\007\033[1;31mred\033[0m plain\n\033[?25l'; exec cat";
    let command = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
    owner
        .send(ClientMsg::Create {
            id: 0,
            name: Some("log".into()),
            command,
            cwd: Some("/".into()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/log".into() });
    owner.attach("session").await;
    owner.until_seen("plain").await;

    let mut late = Client::connect(&daemon, "late", Role::Viewer).await;
    late.attach("session").await;
    // The screen the daemon sent recreates the program's screen on a fresh
    // terminal of the session's size: text, colour, title and the hidden cursor.
    let mut screen = yori_vt::Screen::new(80, 24).unwrap();
    screen.feed(&late.attached_screen);
    assert_eq!(screen.rows()[0], "red plain", "{:?}", String::from_utf8_lossy(&late.attached_screen));
    assert_eq!(screen.title().as_deref(), Some("build log"));
    assert!(!screen.cursor_visible());
    assert!(String::from_utf8_lossy(&screen.styled()).contains("\x1b[1m\x1b[38;5;1mred"), "{:?}", screen.styled());
}

impl Client {
    /// The one session's one terminal: its size, and how many watch it, from a snapshot.
    async fn only_session(&mut self) -> ((u16, u16), usize) {
        self.send(subscribe(0)).await;
        loop {
            if let ServerMsg::Snapshot { sessions: list, .. } = self.next().await {
                assert_eq!(list.len(), 1, "{list:?}");
                let [t] = list[0].terminals.as_slice() else { panic!("{list:?}") };
                return ((t.cols, t.rows), list[0].watching(t.id).count());
            }
        }
    }
}

impl Client {
    /// Attach with a window of `cols` × `rows`; returns the size `Attached` says.
    async fn attach_at(&mut self, session: &str, cols: u16, rows: u16) -> (u16, u16) {
        self.invited_to(session.split('/').next().unwrap());
        self.send(ClientMsg::Attach { id: 0, terminal: session.into(), cols, rows }).await;
        self.attach_at_reply().await
    }

    /// The size `Attached` says, for an `Attach` already sent.
    async fn attach_at_reply(&mut self) -> (u16, u16) {
        loop {
            match self.next().await {
                ServerMsg::Attached { cols, rows, .. } => return (cols, rows),
                ServerMsg::Error { message: e, .. } => panic!("attach failed: {e}"),
                _ => {}
            }
        }
    }

    /// Read until `Presence` says the terminal is `cols` × `rows`.
    async fn until_size(&mut self, cols: u16, rows: u16) {
        while self.presence.as_ref().map(|p| (p.cols, p.rows)) != Some((cols, rows)) {
            self.next().await;
        }
    }
}

fn create(name: &str, command: &[&str], cols: u16, rows: u16) -> ClientMsg {
    let command = Some(command.iter().map(|s| s.to_string()).collect());
    ClientMsg::Create {
        id: 0,
        name: Some(name.into()),
        command,
        cwd: Some("/".into()),
        cols,
        rows,
        keep: None,
        conversation: None,
    }
}

#[tokio::test]
async fn a_size_above_the_ceiling_is_held_at_it_and_presence_says_so() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    // The program says its PTY's size ("rows cols") for each line typed.
    let says_its_size = ["/bin/sh", "-c", "while read line; do stty size; done"];
    owner.send(create("s", &says_its_size, 2000, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/s".into() });
    assert_eq!(owner.only_session().await, ((1000, 24), 0));

    // The driver's oversized window: the terminal (its PTY too) is held at
    // the ceiling, and Presence says the size it really is.
    assert_eq!(owner.attach_at("session", 80, 24).await, (80, 24));
    owner.send(ClientMsg::Resize { id: 0, cols: 1001, rows: u16::MAX }).await;
    owner.until_size(1000, 500).await;
    owner.send(ClientMsg::Input(b"one\r".to_vec().into())).await;
    owner.until_seen("500 1000").await;
    assert_eq!(owner.only_session().await, ((1000, 500), 1));

    // Someone who attaches with one and starts driving is held there too.
    owner.send(ClientMsg::ReleaseControl { id: 0 }).await;
    owner.until_driver(None).await;
    let mut other = Client::connect(&daemon, "other", Role::Owner).await;
    assert_eq!(other.attach_at("session", u16::MAX, 30).await, (1000, 30));
    other.until_driver(Some(other.id)).await;
    assert_eq!(other.presence.as_ref().map(|p| (p.cols, p.rows)), Some((1000, 30)));
    other.send(ClientMsg::Input(b"two\r".to_vec().into())).await;
    other.until_seen("30 1000").await;
}

#[tokio::test]
async fn a_zero_size_is_refused_and_changes_nothing() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    owner.send(create("none", &["cat"], 0, 24)).await;
    assert!(owner.until_error().await.contains("at least one column and one row"));
    owner.send(subscribe(0)).await;
    let listed = owner.next_reply().await;
    assert!(matches!(&listed, ServerMsg::Snapshot { id: Some(0), sessions, .. } if sessions.is_empty()), "{listed:?}");

    owner.send(create("s", &["cat"], 80, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/s".into() });
    owner.attach("session").await;
    owner.send(ClientMsg::Resize { id: 0, cols: 80, rows: 0 }).await;
    assert!(owner.until_error().await.contains("at least one column and one row"));
    assert_eq!(owner.only_session().await, ((80, 24), 1));

    // Someone attaching with one stays out.
    let mut other = Client::connect(&daemon, "other", Role::Owner).await;
    other.send(ClientMsg::Attach { id: 0, terminal: "session".into(), cols: 0, rows: 0 }).await;
    assert!(other.until_error().await.contains("at least one column and one row"));
    assert_eq!(other.only_session().await, ((80, 24), 1));

    // Both connections still work.
    owner.send(ClientMsg::Input(b"still-typing\r".to_vec().into())).await;
    owner.until_seen("still-typing").await;
}

#[tokio::test]
async fn the_terminal_keeps_its_drivers_size_whoever_watches() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    owner.send(create("s", &["cat"], 120, 40)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/s".into() });
    assert_eq!(owner.attach_at("session", 120, 40).await, (120, 40));
    owner.until_driver(Some(owner.id)).await;

    // Smaller windows join and resize: the terminal stays the driver's size
    // (each asks for the list on its own connection, so after its resize).
    let mut viewer = Client::connect(&daemon, "viewer", Role::Viewer).await;
    assert_eq!(viewer.attach_at("session", 40, 10).await, (120, 40));
    viewer.send(ClientMsg::Resize { id: 0, cols: 30, rows: 5 }).await;
    assert_eq!(viewer.only_session().await, ((120, 40), 2));
    let mut editor = Client::connect(&daemon, "editor", Role::Editor).await;
    assert_eq!(editor.attach_at("session", 50, 12).await, (120, 40));
    editor.send(ClientMsg::Resize { id: 0, cols: 20, rows: 4 }).await;
    assert_eq!(editor.only_session().await, ((120, 40), 3));

    // Nobody drives: it keeps the size it had.
    drop(owner);
    viewer.until_driver(None).await;
    assert_eq!(viewer.only_session().await, ((120, 40), 2));

    // It takes a window's size only when that member drives.
    editor.send(ClientMsg::TakeControl { id: 0 }).await;
    viewer.until_driver(Some(editor.id)).await;
    viewer.until_size(20, 4).await;
}

#[tokio::test]
async fn joiners_at_the_same_screen_state_share_one_redraw() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    owner.send(create("s", &["cat"], 80, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/s".into() });
    owner.attach("session").await;
    assert_eq!(daemon.redraws_built("session"), Some(1));

    // `cat` writes nothing until it's typed to: every joiner is at the same
    // state, and gets the redraw already built for it.
    let mut viewers = Vec::new();
    for n in 0..8 {
        let mut viewer = Client::connect(&daemon, &format!("viewer {n}"), Role::Viewer).await;
        viewer.attach("session").await;
        assert_eq!(viewer.attached_screen, owner.attached_screen);
        viewers.push(viewer);
    }
    assert_eq!(daemon.redraws_built("session"), Some(1));

    // Output is a new state: one more redraw, however many join at it.
    owner.send(ClientMsg::Input(b"ab\r".to_vec().into())).await;
    owner.until_seen("ab\r\nab\r\n").await;
    for viewer in &mut viewers {
        viewer.until_seen("ab\r\nab\r\n").await;
    }
    let mut late = Vec::new();
    for n in 0..8 {
        let mut viewer = Client::connect(&daemon, &format!("late {n}"), Role::Viewer).await;
        viewer.attach("session").await;
        late.push(viewer);
    }
    assert_eq!(daemon.redraws_built("session"), Some(2));
    assert!(late.iter().all(|v| v.attached_screen == late[0].attached_screen));
    assert_ne!(late[0].attached_screen, owner.attached_screen);
    let mut screen = yori_vt::Screen::new(80, 24).unwrap();
    screen.feed(&late[0].attached_screen);
    assert_eq!(screen.rows()[..2], ["ab", "ab"], "{:?}", screen.rows());

    // A watcher's resize changes nothing; the driver's is a new state.
    viewers[0].send(ClientMsg::Resize { id: 0, cols: 40, rows: 10 }).await;
    viewers[0].attach("session").await;
    assert_eq!(daemon.redraws_built("session"), Some(2));
    owner.send(ClientMsg::Resize { id: 0, cols: 100, rows: 30 }).await;
    owner.until_size(100, 30).await;
    for n in 0..4 {
        let mut viewer = Client::connect(&daemon, &format!("resized {n}"), Role::Viewer).await;
        assert_eq!(viewer.attach_at("session", 80, 24).await, (100, 30));
    }
    assert_eq!(daemon.redraws_built("session"), Some(3));
}

/// The redraw of a program on the alternate screen over a full scrollback
/// (of full-width lines) is the dearest one: it copies the whole terminal,
/// under the session lock. Measure what joiners pay for it now that it is
/// built once per screen state.
/// `cargo test --release -p yori-daemon --test integration -- --ignored --nocapture sharing::time_joiners`
#[tokio::test]
#[ignore = "a timing: run it on its own, with --ignored --nocapture"]
async fn time_joiners_on_the_alternate_screen() {
    const JOINERS: u32 = 20;
    const LINES: u32 = 20_000;
    let alternate = "\x1b[?1049h\x1b[Hon the alternate screen";

    // What each joiner used to pay: building the redraw itself.
    let mut screen = yori_vt::Screen::new(80, 24).unwrap();
    for n in 1..=LINES {
        screen.feed(format!("{n:078}\r\n").as_bytes());
    }
    screen.feed(alternate.as_bytes());
    let budget = yori_proto::MAX_FRAME - 64 * 1024;
    let started = std::time::Instant::now();
    for _ in 0..JOINERS {
        screen.redraw_within(budget).unwrap();
    }
    let build = started.elapsed() / JOINERS;

    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    let script = format!("seq -f %078.0f 1 {LINES}; printf '\\033[?1049h\\033[Hon the alternate screen'; exec cat");
    owner.send(create("s", &["/bin/sh", "-c", &script], 80, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/s".into() });
    owner.attach("session").await;
    owner.until_shows("on the alternate screen").await;
    let built = daemon.redraws_built("session").unwrap();

    let mut joins = Vec::new();
    let mut viewers = Vec::new();
    for n in 0..=JOINERS {
        let mut viewer = Client::connect(&daemon, &format!("viewer {n}"), Role::Viewer).await;
        let started = std::time::Instant::now();
        viewer.attach("session").await;
        joins.push(started.elapsed());
        viewers.push(viewer);
    }
    assert_eq!(daemon.redraws_built("session"), Some(built + 1));
    let (first, rest) = (joins[0], joins[1..].iter().sum::<std::time::Duration>() / JOINERS);
    println!("building one alternate-screen redraw over {LINES} lines: {build:?}");
    println!("first joiner (builds it): {first:?}; each of the next {JOINERS} (share it): {rest:?}");
    println!(
        "{JOINERS} more joiners now cost {:?} in all, where building for each would take {:?}",
        rest * JOINERS,
        build * JOINERS
    );
    assert!(rest * 4 < build, "a joiner sharing the redraw took {rest:?}; building one takes {build:?}");
}

#[tokio::test]
async fn a_member_who_falls_behind_gets_the_latest_redraw_not_what_they_missed() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    owner.send(create("s", &["cat"], 80, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/s".into() });
    owner.attach("session").await;
    owner.until_driver(Some(owner.id)).await;

    // A viewer with little room in its connection, which stops reading.
    let mut slow = Client::connect_buffered(&daemon, "slow", Role::Viewer, 4096).await;
    slow.attach("session").await;
    assert_eq!(daemon.redraws_built("session"), Some(1));

    // Far more events than the daemon keeps for a member (each hand back
    // and take is a Presence), then output.
    const CHANGES: usize = 4000;
    for _ in 0..CHANGES / 2 {
        owner.send(ClientMsg::ReleaseControl { id: 0 }).await;
        owner.send(ClientMsg::TakeControl { id: 0 }).await;
    }
    owner.send(ClientMsg::Input(b"the-end\r".to_vec().into())).await;
    owner.until_shows("the-end\nthe-end").await;
    let built = daemon.redraws_built("session").unwrap();

    // The slow viewer reads again: after what its connection already held,
    // it is redrawn with the screen as it is now, and the rest is dropped.
    slow.until_shows("the-end\nthe-end").await;
    let redraw = slow.redraws.last().cloned().expect("the slow viewer was never redrawn");
    let mut screen = yori_vt::Screen::new(80, 24).unwrap();
    screen.feed(&redraw);
    assert_eq!(screen.rows()[..2], ["the-end", "the-end"], "{:?}", screen.rows());
    let presences = slow.presences;
    assert!(presences < CHANGES / 2, "the slow viewer was sent {presences} of {CHANGES} presences");
    assert_eq!(slow.redraws.len(), 1, "redrawn more than once");

    // It was the redraw of the latest state, which a joiner now shares.
    assert!(daemon.redraws_built("session").unwrap() <= built + 1);
    let built = daemon.redraws_built("session").unwrap();
    let mut late = Client::connect(&daemon, "late", Role::Viewer).await;
    late.attach("session").await;
    assert_eq!(late.attached_screen, redraw);
    assert_eq!(daemon.redraws_built("session"), Some(built));
}

#[tokio::test]
async fn a_member_who_falls_behind_across_a_resize_is_told_the_size_and_who_drives() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    owner.send(create("s", &["cat"], 80, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/s".into() });
    owner.attach("session").await;
    owner.until_driver(Some(owner.id)).await;
    let mut slow = Client::connect_buffered(&daemon, "slow", Role::Viewer, 4096).await;
    slow.attach("session").await;

    // It stops reading; the presences it misses include the resize.
    for _ in 0..2000 {
        owner.send(ClientMsg::ReleaseControl { id: 0 }).await;
        owner.send(ClientMsg::TakeControl { id: 0 }).await;
    }
    owner.send(ClientMsg::Resize { id: 0, cols: 100, rows: 30 }).await;
    owner.send(ClientMsg::Input(b"resized\r".to_vec().into())).await;
    owner.until_shows("resized\nresized").await;

    // Right after its redraw, a presence says the size and who drives now.
    while slow.redraws.is_empty() {
        slow.next().await;
    }
    match slow.next().await {
        ServerMsg::Presence(p) => {
            assert_eq!((p.cols, p.rows, p.driver), (100, 30, Some(owner.id)), "{p:?}");
            assert_eq!(p.members.len(), 2, "{p:?}");
        }
        other => panic!("expected a Presence after the redraw, got {other:?}"),
    }
    let mut screen = yori_vt::Screen::new(100, 30).unwrap();
    screen.feed(slow.redraws.last().unwrap());
    assert_eq!(screen.rows()[..2], ["resized", "resized"], "{:?}", screen.rows());
}

#[tokio::test]
async fn watchers_learn_a_new_drivers_size_before_its_output_at_that_size() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    // Says its PTY's size whenever that changes.
    let says_its_size = ["/bin/sh", "-c", "trap 'stty size' WINCH; echo ready; while :; do read line; done"];
    owner.send(create("s", &says_its_size, 80, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/s".into() });
    // A watcher is there first; nobody drives yet.
    let mut viewer = Client::connect(&daemon, "viewer", Role::Viewer).await;
    viewer.attach("session").await;
    viewer.until_seen("ready").await;

    // The owner joins with another size and starts driving, but its
    // `Attached` is held back: the resized program answers meanwhile.
    let pause = daemon.pause_after_join();
    owner.send(ClientMsg::Attach { id: 0, terminal: "session".into(), cols: 100, rows: 30 }).await;
    loop {
        if let ServerMsg::Output(bytes) = viewer.next().await
            && String::from_utf8_lossy(&bytes).contains("30 100")
        {
            break;
        }
    }
    // By then the watcher had been told the size and who drives.
    let p = viewer.presence.clone().expect("no presence");
    assert_eq!((p.cols, p.rows), (100, 30), "output at the new size came before the presence: {p:?}");
    assert_eq!(p.driver, Some(owner.id), "{p:?}");
    assert_eq!(p.members.len(), 2, "{p:?}");
    pause.notify_one();
    assert_eq!(owner.attach_at_reply().await, (100, 30));
}

#[tokio::test]
async fn a_screen_too_big_to_send_is_refused_with_an_error_and_the_connection_kept() {
    // Every cell of the largest screen styled differently: well over a
    // frame's 16 MiB as a redraw.
    let mut dense = String::from("\x1b[H");
    for y in 0..yori_vt::MAX_ROWS {
        for x in 0..yori_vt::MAX_COLS {
            let (r, g, b) = (x % 256, y % 256, (x + y) % 256);
            dense.push_str(&format!("\x1b[38;2;{r};{g};{b};48;2;{b};{r};{g}m{}", (b'a' + (x % 26) as u8) as char));
        }
    }
    let scratch = ScratchDir::new("yori-dense");
    let file = scratch.0.join("screen.txt");
    std::fs::write(&file, dense).unwrap();

    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    let script = format!("cat '{}'; exec cat", file.display());
    let command = Some(vec!["/bin/sh".into(), "-c".into(), script]);
    let (cols, rows) = (yori_vt::MAX_COLS, yori_vt::MAX_ROWS);
    owner
        .send(ClientMsg::Create {
            id: 0,
            name: Some("big".into()),
            command,
            cwd: Some("/".into()),
            cols,
            rows,
            keep: None,
            conversation: None,
        })
        .await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/big".into() });

    // Attach until the screen has filled up enough to be too big.
    let mut viewer = Client::connect(&daemon, "viewer", Role::Viewer).await;
    viewer.invited_to("session");
    let err = loop {
        viewer.send(ClientMsg::Attach { id: 0, terminal: "session".into(), cols, rows }).await;
        match viewer.next_reply().await {
            ServerMsg::Error { message: e, .. } => break e,
            ServerMsg::Attached { .. } => {
                viewer.send(ClientMsg::Close).await;
                while viewer.next().await != ServerMsg::Closed {}
            }
            other => panic!("expected Attached or Error, got {other:?}"),
        }
    };
    drop(scratch);
    assert!(!file.exists());
    assert!(err.contains("too big to send"), "{err}");

    // The viewer isn't a member, and its connection still answers.
    assert_eq!(viewer.only_session().await, ((cols, rows), 0));
}

impl Client {
    /// The next reply to a request: skips live output and presence.
    async fn next_reply(&mut self) -> ServerMsg {
        loop {
            match self.next().await {
                ServerMsg::Output(_)
                | ServerMsg::Presence(_)
                | ServerMsg::ControlMoved(_)
                | ServerMsg::AccessChanged
                | ServerMsg::HistoryAdded { .. }
                | ServerMsg::Notice(_) => {}
                other => return other,
            }
        }
    }
}

/// A directory of its own under the system temp dir, removed with
/// everything in it when dropped, a failing test included.
struct ScratchDir(std::path::PathBuf);

impl ScratchDir {
    fn new(prefix: &str) -> Self {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        ScratchDir(dir)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Would `seen` make a terminal ask for the clipboard? Fed to a
/// libghostty-vt terminal that counts the reads asked of it, as it is,
/// ended by BEL and ended by ST (one that could still be ended counts).
fn has_clipboard_query(seen: &str) -> bool {
    [b"".as_slice(), b"\x07", b"\x1b\\"].iter().any(|end| {
        let mut screen = yori_vt::Screen::counting_clipboard_reads(80, 24).unwrap();
        screen.feed(seen.as_bytes());
        screen.feed(end);
        screen.clipboard_reads() > 0
    })
}

#[tokio::test]
async fn clipboard_queries_never_reach_a_member_or_a_joiner_and_writes_do() {
    // The program writes a query in pieces, each its own
    // read: Bob joins while its start is held back, so his redraw would
    // carry it if the daemon let it.
    let scratch = ScratchDir::new("yori-clip");
    let asked = scratch.0.join("asked");
    let daemon = Daemon::new();
    let mut alice = Client::connect(&daemon, "alice", Role::Owner).await;
    let script = format!(
        "stty -echo; printf 'start-%s\\033]52;c' 1; read a; printf ';?'; : > {}; read b; \
         printf '\\007after-%s\\033]52;c;aGk=\\007 then \\033]52;p;?\\033\\\\' 1; echo the-end; exec cat",
        asked.display()
    );
    let command = Some(vec!["/bin/sh".into(), "-c".into(), script]);
    alice
        .send(ClientMsg::Create {
            id: 0,
            name: Some("clip".into()),
            command,
            cwd: Some("/".into()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    assert_eq!(alice.next().await, ServerMsg::Created { id: 0, terminal: "session/clip".into() });
    alice.attach("session/clip").await;
    alice.until_driver(Some(alice.id)).await;
    alice.until_shows("start-1").await;
    alice.send(ClientMsg::Input(b"x\r".to_vec().into())).await;
    // `;?` is written: Bob joins while (nearly always) it is held back.
    eventually(WAIT, async || holds(asked.exists())).await.expect("the program never asked");
    let mut bob = Client::connect(&daemon, "bob", Role::Viewer).await;
    bob.attach("session/clip").await;
    alice.send(ClientMsg::Input(b"y\r".to_vec().into())).await;
    alice.until_shows("the-end").await;
    bob.until_shows("the-end").await;
    for (who, c) in [("alice", &alice), ("bob", &bob)] {
        assert!(!has_clipboard_query(&c.seen), "{who} was sent a clipboard read: {:?}", c.seen);
        assert!(c.seen.contains("\x1b]52;c;aGk=\x07"), "{who} wasn't sent the clipboard write: {:?}", c.seen);
    }
    assert!(!has_clipboard_query(&String::from_utf8_lossy(&bob.attached_screen)));
    let text = |c: &Client| c.view.as_ref().unwrap().text();
    assert_eq!(text(&bob), text(&alice));
    assert!(text(&bob).contains("start-1after-1 then the-end"), "{}", text(&bob));
}

// Channels and credit (protocol version 4).

impl Client {
    /// Read until a message on `channel` matches `pick`; returns what it
    /// picked. Messages on other channels are read (and granted) as usual.
    async fn until_on<T>(&mut self, channel: u16, mut pick: impl FnMut(&ServerMsg) -> Option<T>) -> T {
        loop {
            let (on, msg) = self.next_on().await;
            if on == channel
                && let Some(found) = pick(&msg)
            {
                return found;
            }
        }
    }

    /// The error answering request `id` on `channel`.
    async fn refusal(&mut self, channel: u16, id: Option<u64>) -> String {
        self.until_on(channel, |m| match m {
            ServerMsg::Error { id: answered, message } if *answered == id => Some(message.clone()),
            _ => None,
        })
        .await
    }

    /// Attach `address` on a channel of its own, keeping the others open:
    /// the channel, and the screen it was attached with.
    async fn open(&mut self, address: &str, id: u64) -> (u16, Bytes) {
        self.send_on(0, ClientMsg::Attach { id, terminal: address.into(), cols: 80, rows: 24 }).await;
        loop {
            match self.next_on().await {
                (channel, ServerMsg::Attached { id: answered, screen, .. }) if answered == id => {
                    return (channel, screen);
                }
                (0, ServerMsg::Error { id: Some(answered), message }) if answered == id => panic!("{message}"),
                _ => {}
            }
        }
    }

    /// The `Created` answer to the request just sent: the new terminal's address.
    async fn created(&mut self) -> String {
        loop {
            match self.next_on().await {
                (0, ServerMsg::Created { terminal, .. }) => return terminal,
                (0, ServerMsg::Error { message, .. }) => panic!("{message}"),
                _ => {}
            }
        }
    }

    /// Send request `msg` (with id `id`) on `channel` and wait for its `Done`.
    async fn done(&mut self, channel: u16, msg: ClientMsg, id: u64) {
        self.send_on(channel, msg).await;
        self.until_on(channel, |m| match m {
            ServerMsg::Done { id: answered } if *answered == id => Some(()),
            ServerMsg::Error { id: Some(answered), message } if *answered == id => panic!("{message}"),
            _ => None,
        })
        .await
    }
}

/// A shell that waits for a line, prints `lines` numbered lines (about 6
/// bytes each), then runs `end` (`echo flood-$((6*7))` prints `flood-42`).
fn flood(lines: u32, end: &str) -> Option<Vec<String>> {
    Some(vec!["/bin/sh".into(), "-c".into(), format!("read x; seq 1 {lines}; {end}")])
}

fn start_in(session: &str, name: &str, command: Vec<String>) -> ClientMsg {
    let (session, name) = (session.into(), Some(name.into()));
    ClientMsg::Start {
        id: 0,
        session,
        name,
        command: Some(command),
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    }
}

/// Output on `channel` that has `text` in it.
fn output_with(channel: u16, text: &str) -> impl FnMut(&ServerMsg) -> Option<u16> + '_ {
    move |m| matches!(m, ServerMsg::Output(o) if String::from_utf8_lossy(o).contains(text)).then_some(channel)
}

#[tokio::test]
async fn each_attached_terminal_has_a_channel_that_closing_detaches() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    owner.send(create("a", &["cat"], 80, 24)).await;
    assert_eq!(owner.created().await, "session/a");
    owner.send(start_in("session", "b", vec!["cat".into()])).await;
    assert_eq!(owner.created().await, "session/b");

    // Each attach opens the lowest free channel, answering with its id there.
    let (a, _) = owner.open("session/a", 41).await;
    let (b, _) = owner.open("session/b", 42).await;
    assert_eq!((a, b), (1, 2));
    // Input goes to the terminal of the channel it is sent on, and its
    // output comes back on that channel.
    owner.send_on(b, ClientMsg::Input(Bytes::from_static(b"to-b\r"))).await;
    owner.until_on(b, output_with(b, "to-b")).await;
    owner.send_on(a, ClientMsg::Input(Bytes::from_static(b"to-a\r"))).await;
    owner.until_on(a, output_with(a, "to-a")).await;

    // The same terminal twice on one connection is refused, on channel 0.
    owner.send_on(0, ClientMsg::Attach { id: 43, terminal: "session/a".into(), cols: 80, rows: 24 }).await;
    assert_eq!(owner.refusal(0, Some(43)).await, "session/a is already attached on this connection, on channel 1");

    // Closing a channel detaches: `Closed` is its last message, and the
    // terminal no longer lists this connection as watching it.
    owner.send_on(a, ClientMsg::Close).await;
    owner.until_on(a, |m| (*m == ServerMsg::Closed).then_some(())).await;
    owner.send_on(0, subscribe(44)).await;
    let list = owner
        .until_on(0, |m| match m {
            ServerMsg::Snapshot { id: Some(44), sessions, .. } => Some(sessions.clone()),
            _ => None,
        })
        .await;
    let watching: Vec<usize> = list[0].terminals.iter().map(|t| list[0].watching(t.id).count()).collect();
    assert_eq!(watching, [0, 1], "{list:?}");
    // Input to a channel that is closed is dropped, as a watcher's is.
    owner.send_on(a, ClientMsg::Input(Bytes::from_static(b"lost\r"))).await;
    // Its number is the next attach's.
    let (again, screen) = owner.open("session/a", 45).await;
    assert_eq!(again, a);
    assert!(!String::from_utf8_lossy(&screen).contains("lost"), "{screen:?}");
    owner.done(0, ClientMsg::KillAll { id: 46, session: "session".into() }, 46).await;
}

#[tokio::test]
async fn every_request_is_answered_once_with_its_own_id_on_the_channel_it_came_on() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    owner.send(create("a", &["cat"], 80, 24)).await;
    owner.created().await;
    let (a, _) = owner.open("session/a", 1).await;
    let mut viewer = Client::connect(&daemon, "viewer", Role::Viewer).await;
    viewer.invited_to("session");
    let (v, _) = viewer.open("session/a", 1).await;

    owner.send_on(0, subscribe(7)).await;
    owner.until_on(0, |m| matches!(m, ServerMsg::Snapshot { id: Some(7), .. }).then_some(())).await;
    owner.send_on(0, ClientMsg::Status { id: 8 }).await;
    owner.until_on(0, |m| matches!(m, ServerMsg::Status { id: 8, .. }).then_some(())).await;
    owner.send_on(0, ClientMsg::Kill { id: 9, terminal: "nowhere".into() }).await;
    assert_eq!(owner.refusal(0, Some(9)).await, "no session called \"nowhere\"");
    // A terminal's own requests are answered on its channel.
    owner.done(a, ClientMsg::Resize { id: 10, cols: 100, rows: 30 }, 10).await;
    owner.done(a, ClientMsg::ReleaseControl { id: 11 }, 11).await;
    // A refusal says why, with the id, and changes nothing.
    viewer.send_on(v, ClientMsg::TakeControl { id: 12 }).await;
    assert_eq!(viewer.refusal(v, Some(12)).await, "viewers can't drive");

    // Each message on its own kind of channel.
    owner.send_on(a, subscribe(13)).await;
    assert_eq!(owner.refusal(a, Some(13)).await, "Subscribe goes on channel 0, not a terminal's channel");
    owner.send_on(0, ClientMsg::TakeControl { id: 14 }).await;
    assert_eq!(owner.refusal(0, Some(14)).await, "TakeControl goes on a terminal's channel, not channel 0");
    owner.send_on(0, ClientMsg::Input(Bytes::from_static(b"x"))).await;
    assert_eq!(owner.refusal(0, None).await, "Input goes on a terminal's channel, not channel 0");
    owner.send_on(9, ClientMsg::TakeControl { id: 15 }).await;
    assert_eq!(owner.refusal(9, Some(15)).await, "channel 9 isn't open: attach a terminal first");
    owner.done(0, ClientMsg::KillAll { id: 16, session: "session".into() }, 16).await;
}

#[tokio::test]
async fn at_most_256_terminals_are_attached_on_one_connection() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    owner.send(create("t0", &["cat"], 80, 24)).await;
    owner.created().await;
    let count = u64::from(MAX_CHANNELS);
    for n in 1..=count {
        owner.send(start_in("session", &format!("t{n}"), vec!["cat".into()])).await;
        owner.created().await;
    }
    for n in 0..count {
        let (channel, _) = owner.open(&format!("session/t{n}"), n + 1).await;
        assert_eq!(u64::from(channel), n + 1);
    }
    let last = format!("session/t{count}");
    owner.send_on(0, ClientMsg::Attach { id: 999, terminal: last.clone(), cols: 80, rows: 24 }).await;
    assert_eq!(
        owner.refusal(0, Some(999)).await,
        "at most 256 channels can be open on one connection: close one first"
    );
    // Closing one makes room.
    owner.send_on(7, ClientMsg::Close).await;
    owner.until_on(7, |m| (*m == ServerMsg::Closed).then_some(())).await;
    assert_eq!(owner.open(&last, 1000).await.0, 7);
    owner.done(0, ClientMsg::KillAll { id: 1001, session: "session".into() }, 1001).await;
}

#[tokio::test]
async fn a_stalled_channel_holds_up_no_other_and_is_redrawn_when_it_catches_up() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    // About 2.6 MB of output, more than twice a channel's credit.
    let command = flood(400_000, "echo flood-$((6*7)); exec cat");
    owner
        .send(ClientMsg::Create {
            id: 0,
            name: Some("flood".into()),
            command,
            cwd: Some("/".into()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    owner.created().await;
    owner.send(start_in("session", "quiet", vec!["cat".into()])).await;
    owner.created().await;
    // Someone who keeps up watches the flood too.
    let mut fast = Client::connect(&daemon, "fast", Role::Owner).await;
    fast.attach("session/flood").await;

    // One connection, both terminals; it stops granting the flood's credit.
    let mut slow = Client::connect(&daemon, "slow", Role::Owner).await;
    slow.granting = false;
    let (flood, screen) = slow.open("session/flood", 1).await;
    let (quiet, quiet_screen) = slow.open("session/quiet", 2).await;
    slow.send_on(quiet, ClientMsg::Credit { bytes: cost(quiet_screen.len()) }).await;
    let mut sent = proto::credit_for(screen.len());
    fast.send(ClientMsg::Input(Bytes::from_static(b"go\r"))).await;

    // The program runs to its end whatever the slow channel does.
    fast.until_shows("flood-42").await;
    // The other channel carries on.
    slow.send_on(quiet, ClientMsg::Input(Bytes::from_static(b"still-here\r"))).await;
    loop {
        match slow.next_on().await {
            (c, ServerMsg::Output(o)) if c == flood => sent += proto::credit_for(o.len()),
            (c, ServerMsg::Screen(_)) if c == flood => panic!("redrawn before catching up"),
            (c, ServerMsg::Output(o)) if c == quiet => {
                slow.send_on(quiet, ClientMsg::Credit { bytes: cost(o.len()) }).await;
                if String::from_utf8_lossy(&o).contains("still-here") {
                    break;
                }
            }
            _ => {}
        }
    }
    // It was sent its credit's worth of the flood, no more.
    let credit = CHANNEL_CREDIT as usize;
    assert!(sent <= credit, "sent {sent} bytes on a 1 MiB credit");
    assert!(sent > credit / 2, "only {sent} bytes before it stalled");

    // It catches up: all it was sent is granted back. Then the latest
    // redraw, who is here, and live output; never what it missed.
    slow.send_on(flood, ClientMsg::Credit { bytes: u32::try_from(sent).unwrap() }).await;
    let redraw = slow
        .until_on(flood, |m| match m {
            ServerMsg::Screen(s) => Some(s.clone()),
            ServerMsg::Output(_) => panic!("output before the redraw"),
            _ => None,
        })
        .await;
    let mut screen = yori_vt::Screen::new(80, 24).unwrap();
    screen.feed(&redraw);
    assert!(screen.text().contains("399999\n400000\nflood-42"), "{}", screen.text());
    assert!(matches!(slow.next_on().await, (c, ServerMsg::Presence(_)) if c == flood));
    slow.send_on(flood, ClientMsg::Credit { bytes: cost(redraw.len()) }).await;
    // From here on, only live output: the echo of what is typed now, and
    // nothing of what it missed.
    fast.send(ClientMsg::Input(Bytes::from_static(b"live-again\r"))).await;
    let echo = "live-again\r\nlive-again\r\n";
    let mut live = String::new();
    while live.len() < echo.len() {
        match slow.next_on().await {
            (c, ServerMsg::Output(o)) if c == flood => {
                live.push_str(&String::from_utf8_lossy(&o));
                slow.send_on(flood, ClientMsg::Credit { bytes: cost(o.len()) }).await;
            }
            (c, other) if c == flood => panic!("after the redraw and its presence, {other:?} before the live echo"),
            _ => {}
        }
    }
    assert_eq!(live, echo, "only the live echo follows the catch-up");
}

/// What a redraw or output of `bytes` takes of a channel's credit.
fn cost(bytes: usize) -> u32 {
    u32::try_from(proto::credit_for(bytes)).unwrap()
}

#[tokio::test]
async fn a_client_that_stops_reading_never_holds_up_the_program() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    let command = flood(400_000, "echo done-$((2+2)); exec cat");
    owner
        .send(ClientMsg::Create {
            id: 0,
            name: Some("flood".into()),
            command,
            cwd: Some("/".into()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    owner.created().await;
    owner.attach("session").await;
    owner.until_driver(Some(owner.id)).await;
    // Room for 4 KiB in flight, and it reads nothing at all.
    let mut stuck = Client::connect_buffered(&daemon, "stuck", Role::Owner, 4096).await;
    stuck.attach("session").await;
    owner.send(ClientMsg::Input(Bytes::from_static(b"go\r"))).await;
    // The program writes it all, and the daemon keeps up with it.
    timeout(Duration::from_secs(30), owner.until_shows("done-4")).await.expect("the program was held up");
    // When it reads again, it is redrawn with the screen as it is now.
    stuck.until_shows("done-4").await;
    assert!(!stuck.redraws.is_empty(), "never redrawn");
}

#[tokio::test]
async fn a_program_that_ends_while_its_channel_is_behind_is_drawn_as_it_ended_first() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    let command = flood(400_000, "echo bye-$((1+1)); exit 3");
    owner
        .send(ClientMsg::Create {
            id: 0,
            name: Some("flood".into()),
            command,
            cwd: Some("/".into()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    owner.created().await;
    let mut fast = Client::connect(&daemon, "fast", Role::Owner).await;
    fast.attach("session").await;
    // The slow channel grants nothing back until it is behind: the first
    // channel to find its credit short stops there, so the test knows.
    let pause = daemon.pause_when_behind();
    let mut slow = Client::connect(&daemon, "slow", Role::Owner).await;
    slow.granting = false;
    let (flood, screen) = slow.open("session", 1).await;
    let mut sent = proto::credit_for(screen.len());
    fast.send(ClientMsg::Input(Bytes::from_static(b"go\r"))).await;
    let channel = fast.channel.unwrap();
    fast.until_on(channel, |m| matches!(m, ServerMsg::Exited { code: Some(3) }).then_some(())).await;
    assert!(fast.seen.contains("bye-2"));

    // The program has ended; the slow channel, out of credit, is behind.
    let reached = pause.reached.notified();
    tokio::pin!(reached);
    loop {
        tokio::select! {
            _ = &mut reached => break,
            msg = slow.next_on() => match msg {
                (c, ServerMsg::Output(o)) if c == flood => sent += proto::credit_for(o.len()),
                (_, ServerMsg::Exited { .. }) => panic!("told it ended while it was behind"),
                _ => {}
            },
        }
    }
    pause.go.notify_one();
    // Everything it was sent (what was on its way comes before the answer
    // to this), all of it granted back: its credit is whole.
    slow.send_on(flood, ClientMsg::Resize { id: 7, cols: 80, rows: 24 }).await;
    loop {
        match slow.next_on().await {
            (c, ServerMsg::Output(o)) if c == flood => sent += proto::credit_for(o.len()),
            (c, ServerMsg::Done { id: 7 }) if c == flood => break,
            (_, ServerMsg::Exited { .. }) => panic!("told it ended while it was behind"),
            _ => {}
        }
    }
    slow.send_on(flood, ClientMsg::Credit { bytes: u32::try_from(sent).unwrap() }).await;

    // The slow channel is told it ended only once it has caught up, after
    // the screen as the program left it.
    let redraw = loop {
        match slow.next_on().await {
            (_, ServerMsg::Exited { .. }) => panic!("told it ended before it was redrawn"),
            (_, ServerMsg::Screen(s)) => break s,
            _ => {}
        }
    };
    let mut ended = yori_vt::Screen::new(80, 24).unwrap();
    ended.feed(&redraw);
    assert!(ended.text().contains("400000\nbye-2"), "{}", ended.text());
    assert!(matches!(slow.next_on().await, (_, ServerMsg::Presence(_))));
    assert_eq!(slow.next_on().await, (flood, ServerMsg::Exited { code: Some(3) }));
    // The channel stays open until the client lets go of it.
    slow.send_on(flood, ClientMsg::Close).await;
    assert_eq!(slow.next_on().await, (flood, ServerMsg::Closed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_that_lands_as_a_channel_falls_behind_still_catches_it_up() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    let command = flood(400_000, "echo end-$((1+1)); exec cat");
    owner
        .send(ClientMsg::Create {
            id: 0,
            name: Some("flood".into()),
            command,
            cwd: Some("/".into()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    owner.created().await;
    let mut fast = Client::connect(&daemon, "fast", Role::Owner).await;
    fast.attach("session").await;

    // The slow channel, the first to find its credit short, stops right
    // there: the window in which a grant can land is held open.
    let pause = daemon.pause_when_behind();
    let mut slow = Client::connect(&daemon, "slow", Role::Owner).await;
    slow.granting = false;
    let (flood, screen) = slow.open("session", 1).await;
    let mut sent = proto::credit_for(screen.len());
    fast.send(ClientMsg::Input(Bytes::from_static(b"go\r"))).await;
    let reached = pause.reached.notified();
    tokio::pin!(reached);
    loop {
        tokio::select! {
            _ = &mut reached => break,
            msg = slow.next_on() => if let (c, ServerMsg::Output(o)) = msg && c == flood {
                sent += proto::credit_for(o.len());
            },
        }
    }
    // Everything it was sent: what was on its way comes before the answer to this.
    slow.send_on(flood, ClientMsg::Resize { id: 7, cols: 80, rows: 24 }).await;
    loop {
        match slow.next_on().await {
            (c, ServerMsg::Output(o)) if c == flood => sent += proto::credit_for(o.len()),
            (c, ServerMsg::Done { id: 7 }) if c == flood => break,
            _ => {}
        }
    }
    // All of it granted back, and the grant taken in (it is answered in
    // order), while the channel is still deciding that it is behind.
    slow.send_on(flood, ClientMsg::Credit { bytes: u32::try_from(sent).unwrap() }).await;
    slow.done(flood, ClientMsg::Resize { id: 8, cols: 80, rows: 24 }, 8).await;
    pause.go.notify_one();

    // Its credit is whole and nothing more will be granted: it must catch
    // up now, with the latest redraw, or never.
    let caught_up = timeout(WAIT, slow.until_on(flood, |m| matches!(m, ServerMsg::Screen(_)).then_some(())));
    assert!(caught_up.await.is_ok(), "a channel with its credit whole was left behind");
    assert!(matches!(slow.next_on().await, (c, ServerMsg::Presence(_)) if c == flood));
    owner.done(0, ClientMsg::KillAll { id: 9, session: "session".into() }, 9).await;
}

#[tokio::test]
async fn a_slow_request_holds_up_no_channel_and_requests_are_answered_in_order() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    owner.send(create("a", &["cat"], 80, 24)).await;
    owner.created().await;
    owner.send(start_in("session", "b", vec!["cat".into()])).await;
    owner.created().await;
    let (a, _) = owner.open("session/a", 1).await;

    // An attach that takes its time, then a request behind it.
    let pause = daemon.pause_after_join();
    owner.send_on(0, ClientMsg::Attach { id: 2, terminal: "session/b".into(), cols: 80, rows: 24 }).await;
    owner.send_on(0, subscribe(3)).await;
    // Meanwhile the other terminal's input and output go on.
    owner.send_on(a, ClientMsg::Input(Bytes::from_static(b"while-attaching\r"))).await;
    loop {
        match owner.next_on().await {
            (_, ServerMsg::Attached { id: 2, .. } | ServerMsg::Snapshot { id: Some(3), .. }) => {
                panic!("answered before the held attach was let go")
            }
            (c, ServerMsg::Output(o)) if c == a && String::from_utf8_lossy(&o).contains("while-attaching") => break,
            _ => {}
        }
    }
    // Let go, the attach is answered, then the request after it.
    pause.notify_one();
    let mut answered = Vec::new();
    while answered.len() < 2 {
        if let (_, ServerMsg::Attached { id, .. } | ServerMsg::Snapshot { id: Some(id), .. }) = owner.next_on().await {
            answered.push(id);
        }
    }
    assert_eq!(answered, [2, 3]);
    owner.done(0, ClientMsg::KillAll { id: 4, session: "session".into() }, 4).await;
}

#[tokio::test]
async fn an_input_bigger_than_a_holder_frame_reaches_the_program_whole_and_the_holder_stays() {
    // A paste of 1.2 MB in one `Input`, more than the holder protocol's
    // 1 MiB frame: the daemon splits it, so the link to the holder stays up
    // and every byte reaches the program, in order.
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    let dir = ScratchDir::new("yori-big-input");
    let stored = dir.0.join("pasted");
    let size = 1_200_000;
    // Raw, so the line discipline passes every byte (no line limit, no echo).
    let script = format!("stty raw -echo; echo ready; head -c {size} > \"$1\"; stty sane; echo stored; exec cat");
    let stored_at = stored.display().to_string();
    owner.send(create("paste", &["/bin/sh", "-c", &script, "sh", &stored_at], 80, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/paste".into() });
    owner.attach("session").await;
    owner.until_driver(Some(owner.id)).await;
    owner.until_seen("ready").await;

    let pattern = b"abcdefghijklmnopqrstuvwxyz0123456789\n";
    let paste: Vec<u8> = (0..size).map(|i| pattern[i % pattern.len()]).collect();
    assert!(paste.len() > yori_proto::holder::MAX_FRAME, "the test must cross a holder frame");
    owner.send(ClientMsg::Input(paste.clone().into())).await;
    owner.until_seen("stored").await;
    let got = std::fs::read(&stored).unwrap();
    assert_eq!(got.len(), paste.len(), "every byte reached the program");
    assert!(got == paste, "the bytes reached the program in order, unchanged");

    // The holder is still there: the same terminal still takes keys.
    owner.send(ClientMsg::Input(b"still-here\r".to_vec().into())).await;
    owner.until_seen("still-here").await;
    owner.done(0, ClientMsg::KillAll { id: 7, session: "session".into() }, 7).await;
}

/// A bounded flood at a program that reads nothing, inside a bracketed
/// paste: at most `MAX_WAITING_INPUT` (16 MiB) of input waits for it, in the
/// daemon and its holder together. 16 pieces of 1 MiB fit (the first
/// starting the paste); the 17th (1 MiB of `y`) is refused whole, the driver
/// told once, and the daemon ends the paste itself (`ESC [201~`, 6 bytes
/// past the bound), so the program never waits in paste mode; what comes
/// while it refuses (the client's own end of the paste too) is refused,
/// without telling again. Someone else taking over is told once too. Once
/// the program has read what waited (exactly what was sent up to the
/// refusal, in order, and the end), both are told input is taken again, and
/// it is.
#[tokio::test]
async fn input_a_program_doesnt_read_is_bounded_refused_past_the_bound_and_taken_again_once_read() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    let dir = ScratchDir::new("yori-waiting-input");
    let go = dir.0.join("go");
    let c = std::ffi::CString::new(go.to_str().unwrap()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let bound = yori_daemon::MAX_WAITING_INPUT;
    let end = b"\x1b[201~";
    // Raw, so every byte passes and none is echoed. It reads nothing until
    // told, then exactly the bound and the paste's end, says which of those
    // weren't `x` (`od -c`: ESC as 033), and echoes whatever comes after.
    let script = format!(
        "stty raw -echo; echo ready; read _ < \"$1\"; \
         printf 'drained %s\\n' \"$(head -c {} | tr -d x | od -An -c | tr -d ' \\n')\"; exec cat",
        bound + end.len() as u64
    );
    owner.send(create("flood", &["/bin/sh", "-c", &script, "sh", go.to_str().unwrap()], 80, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/flood".into() });
    owner.attach("session/flood").await;
    owner.until_driver(Some(owner.id)).await;
    owner.until_seen("ready").await;

    let mib = 1 << 20;
    let mut first = b"\x1b[200~".to_vec();
    first.resize(mib as usize, b'x');
    owner.send(ClientMsg::Input(first.into())).await;
    for _ in 1..bound / mib {
        owner.send(ClientMsg::Input(vec![b'x'; mib as usize].into())).await;
    }
    owner.send(ClientMsg::Input(vec![b'y'; mib as usize].into())).await;
    // What the app sends when a piece of its paste is refused: refused too.
    owner.send(ClientMsg::Input(end.to_vec().into())).await;
    for _ in 0..3 {
        owner.send(ClientMsg::Input(b"refused".to_vec().into())).await;
    }
    // Told as a value.
    assert_eq!(owner.until_notice().await, yori_proto::Notice::InputStopped);
    let waiting = daemon.input_waiting("session/flood").unwrap();
    assert!(waiting <= bound + end.len() as u64, "{waiting} bytes wait, more than the bound and the paste's end");

    // Another window of this machine's owner types (it drives with the
    // first: one person, D26, and leads once it types): told once, while
    // the latch holds, that input stopped.
    let mut other = Client::connect(&daemon, "other", Role::Owner).await;
    other.attach("session/flood").await;
    for _ in 0..2 {
        other.send(ClientMsg::Input(b"refused".to_vec().into())).await;
    }
    assert_eq!(other.until_notice().await, yori_proto::Notice::InputStopped);
    other.until_driver(Some(other.id)).await;

    // The program reads what waited; each of them is told input is taken
    // again, and nothing else.
    tokio::task::spawn_blocking(move || std::fs::write(go, b"go\n")).await.unwrap().unwrap();
    assert_eq!(owner.until_notice().await, yori_proto::Notice::InputTakenAgain);
    assert_eq!(other.until_notice().await, yori_proto::Notice::InputTakenAgain);
    assert_eq!(daemon.input_waiting("session/flood"), Some(0));
    other.send(ClientMsg::Input(b"taken-again".to_vec().into())).await;
    other.until_seen("taken-again").await;
    owner.until_seen("taken-again").await;
    for c in [&owner, &other] {
        assert!(
            c.seen.contains("drained 033[200~033[201~"),
            "the program read only x, inside a paste the daemon ended: {:?}",
            c.seen
        );
        assert!(
            !c.seen.contains("yyyy") && !c.seen.contains("refused") && c.seen.matches("[201~").count() == 1,
            "refused input reached it: {:?}",
            c.seen
        );
    }
    other.done(0, ClientMsg::KillAll { id: 7, session: "session".into() }, 7).await;
}

/// One holder serves every session's terminals, so its bound of 64 MiB
/// waiting is the whole machine's: a member who floods four terminals of
/// their own session to it (a bounded flood, 16 MiB each) stops nobody
/// typing into a terminal of another session, since the holder's bound
/// counts only past the first 64 KiB a terminal has waiting.
#[tokio::test]
async fn a_member_flooding_their_own_terminals_never_stops_typing_in_another_session() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    let reads_nothing: Vec<String> =
        ["/bin/sh", "-c", "stty raw -echo; echo ready; exec sleep 600"].map(String::from).into();
    owner.send(create("f1", &["/bin/sh", "-c", &reads_nothing[2]], 80, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/f1".into() });
    let mut floods = Vec::new();
    for n in 1..=4 {
        let mut kai = Client::connect(&daemon, "kai", Role::Editor).await;
        let name = format!("f{n}");
        if n > 1 {
            kai.invited_to("session");
            kai.send(start_in("session", &name, reads_nothing.clone())).await;
            assert_eq!(kai.next().await, ServerMsg::Created { id: 0, terminal: format!("session/{name}") });
        }
        kai.attach(&format!("session/{name}")).await;
        kai.until_driver(Some(kai.id)).await;
        kai.until_seen("ready").await;
        floods.push(kai);
    }
    let (bound, mib) = (yori_daemon::MAX_WAITING_INPUT, 1 << 20);
    for kai in &mut floods {
        for _ in 0..bound / mib {
            kai.send(ClientMsg::Input(vec![b'x'; mib as usize].into())).await;
        }
    }
    // What each PTY took isn't waiting: top each one up to exactly its
    // bound, so the holder is exactly at its own and anything more for any
    // terminal counts past it. Each top-up is answered (a `Resize` after
    // it) before what waits is looked at again.
    let waiting = |n: usize| daemon.input_waiting(&format!("session/f{}", n + 1)).unwrap();
    // Topped up each look until every flood's input waits to its bound.
    eventually(Duration::from_secs(30), async || {
        let short: Vec<u64> = (0..4).map(|n| bound - waiting(n)).collect();
        if short.iter().all(|&s| s == 0) {
            return Ok(());
        }
        for (kai, &s) in floods.iter_mut().zip(&short) {
            if s > 0 {
                kai.send(ClientMsg::Input(vec![b'x'; s as usize].into())).await;
            }
            let channel = kai.channel.unwrap();
            kai.done(channel, ClientMsg::Resize { id: 3, cols: 80, rows: 24 }, 3).await;
        }
        Err(short)
    })
    .await
    .unwrap_or_else(|short| panic!("the floods never filled the holder: {short:?} short"));
    assert_eq!((0..4).map(waiting).sum::<u64>(), yori_daemon::MAX_HOLDER_INPUT);

    // Another session: typing (and a small paste, a piece's worth) gets through.
    owner.send(create("typed", &["/bin/sh", "-c", "stty raw -echo; echo ready; exec cat"], 80, 24)).await;
    let ServerMsg::Created { terminal, .. } = owner.next().await else { panic!("not created") };
    assert!(!terminal.starts_with("session/"), "another session: {terminal}");
    owner.attach(&terminal).await;
    owner.until_driver(Some(owner.id)).await;
    owner.until_seen("ready").await;
    owner.send(ClientMsg::Input(b"typed-through ".to_vec().into())).await;
    let mut piece = vec![b'z'; 60 << 10];
    piece.extend_from_slice(b" pasted-through");
    owner.send(ClientMsg::Input(piece.into())).await;
    owner.until_seen("pasted-through").await;
    assert!(owner.seen.contains("typed-through"), "{:?}", owner.seen);
    // More than a piece at once does count toward the holder's bound: refused,
    // told only about this terminal, nothing of the flooded session's.
    owner.send(ClientMsg::Input(vec![b'z'; (64 << 10) + 1].into())).await;
    assert_eq!(owner.until_notice().await, yori_proto::Notice::InputRefusedOnce, "that input alone, told as a value");
    // That input alone: nothing of this terminal's own waited, so nothing
    // the flooded session does keeps it refusing, and typing gets through.
    owner.send(ClientMsg::Input(b"typed-after".to_vec().into())).await;
    owner.until_seen("typed-after").await;
    let zs = owner.seen.bytes().filter(|&b| b == b'z').count();
    assert!(zs < 100 << 10, "the refused input reached it: {zs} z");
    owner.done(0, ClientMsg::KillAll { id: 8, session: "session".into() }, 8).await;
    let session = terminal.split('/').next().unwrap().to_string();
    owner.done(0, ClientMsg::KillAll { id: 9, session }, 9).await;
}

/// The daemon never answers a program's queries: its
/// screens are made with answers off, so only a client's own terminal (or
/// the app's pane, while it drives) does. The program asks for the cursor's
/// place, the background colour, the device attributes, the colour scheme,
/// the terminal's version, the cell size and a mode, then reads for a
/// second: nothing comes. Then the driver's own keys do, so the reading works.
#[tokio::test]
async fn the_daemon_never_answers_a_programs_queries() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Role::Owner).await;
    let script = concat!(
        "stty raw -echo; ",
        r"printf '\033[6n\033]11;?\033\\\033[c\033[>c\033[?996n\033[>q\033[16t\033[?2004$p'; ",
        "got=$(timeout --foreground 1 dd bs=1 count=64 2>/dev/null | od -An -tx1 | tr -d ' \\n'); ",
        "printf 'GOT1[%s]\\r\\n' \"$got\"; ",
        "got=$(dd bs=1 count=2 2>/dev/null | od -An -tx1 | tr -d ' \\n'); ",
        "stty sane; printf 'GOT2[%s]\\n' \"$got\"; exec cat",
    );
    owner.send(create("asks", &["/bin/sh", "-c", script], 80, 24)).await;
    assert_eq!(owner.next().await, ServerMsg::Created { id: 0, terminal: "session/asks".into() });
    owner.attach("session/asks").await;
    owner.until_driver(Some(owner.id)).await;
    owner.until_seen("GOT1[").await;
    while !owner.seen[owner.seen.find("GOT1[").unwrap()..].contains(']') {
        owner.next().await;
    }
    assert!(owner.seen.contains("GOT1[]"), "the daemon answered: {:?}", owner.seen);
    owner.send(ClientMsg::Input(b"ok".to_vec().into())).await;
    owner.until_seen("GOT2[6f6b]").await;
}
