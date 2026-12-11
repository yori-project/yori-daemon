//! Sessions and what each grant lets a connection do in them (as the owner
//! changed them on 2026-11-04): names set once, ids, removal, and a refusal for
//! every permission. A refusal is an `Error` and changes nothing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Daemon, Grant};
use yori_proto::{
    self as proto, ClientMsg, Greeting, Hello, MAX_EXITED, PROTOCOL_VERSION, Role, ServerMsg, SessionInfo,
    TerminalState, id_address,
};

/// How long anything a test waits for may take: its terminals run real
/// programs, which a loaded machine can be slow to start.
use crate::support;
use support::{eventually, holds};

const WAIT: Duration = Duration::from_secs(30);

struct Client {
    id: u64,
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    /// The channel of the terminal attached last, while it is open.
    channel: Option<u16>,
}

impl Client {
    async fn connect(daemon: &Arc<Daemon>, name: &str, grant: Grant) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        let (r, w) = tokio::io::split(ours);
        let mut c = Client { id: 0, rd: proto::reader(r), wr: proto::writer(w), channel: None };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: name.into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(w)) => c.id = w.client_id,
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    /// The machine's owner (the local socket's grant).
    async fn owner(daemon: &Arc<Daemon>, name: &str) -> Client {
        Client::connect(daemon, name, Grant::Machine).await
    }

    /// `role` in the session called `session`, and nothing else.
    async fn member(daemon: &Arc<Daemon>, name: &str, session: &str, role: Role) -> Client {
        let id = daemon.session_id(session).expect("no such session");
        Client::connect(daemon, name, Grant::sessions([(id, role)])).await
    }

    /// Send `msg`: a request on channel 0, anything else on the channel of
    /// the terminal attached last.
    async fn send(&mut self, msg: ClientMsg) {
        let channel = if msg.is_request() { 0 } else { self.channel.expect("attach a terminal first") };
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    /// The next message, granting back the credit of what it shows (these
    /// tests always keep up).
    async fn next(&mut self) -> ServerMsg {
        let (channel, msg) = timeout(WAIT, proto::recv_on(&mut self.rd))
            .await
            .expect("timed out waiting for the daemon")
            .unwrap()
            .expect("the daemon hung up");
        match &msg {
            ServerMsg::Attached { .. } => self.channel = Some(channel),
            ServerMsg::Closed if self.channel == Some(channel) => self.channel = None,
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
                | ServerMsg::Done { .. }
                | ServerMsg::Event { .. }
                | ServerMsg::HistoryAdded { .. } => {}
                other => return other,
            }
        }
    }

    /// Attach `address` and close its channel again: the address the
    /// daemon attached it as.
    async fn attach_once(&mut self, address: &str) -> String {
        self.send(ClientMsg::Attach { id: 0, terminal: address.into(), cols: 80, rows: 24 }).await;
        let ServerMsg::Attached { terminal, .. } = self.reply().await else { panic!("{address} wasn't attached") };
        self.send(ClientMsg::Close).await;
        while self.reply().await != ServerMsg::Closed {}
        terminal
    }

    /// A new session started in `folder`, whose terminal (called `name`,
    /// or only numbered) runs `cat`: that terminal's address.
    async fn create(&mut self, folder: &Path, name: Option<&str>) -> String {
        let cwd = Some(folder.display().to_string());
        let command = Some(vec!["cat".to_string()]);
        self.send(ClientMsg::Create {
            id: 0,
            name: name.map(str::to_string),
            command,
            cwd,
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

    /// Another terminal running `cat` in `session`: its address, or why not.
    async fn start(&mut self, session: &str, name: Option<&str>) -> Result<String, String> {
        let command = Some(vec!["cat".to_string()]);
        let (session, name) = (session.to_string(), name.map(str::to_string));
        self.send(ClientMsg::Start {
            id: 0,
            session,
            name,
            command,
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
        match self.reply().await {
            ServerMsg::Created { terminal, .. } => Ok(terminal),
            ServerMsg::Error { message: e, .. } => Err(e),
            other => panic!("expected Created, got {other:?}"),
        }
    }

    /// The sessions it may see: a fresh snapshot.
    async fn list(&mut self) -> Vec<SessionInfo> {
        self.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
        loop {
            if let ServerMsg::Snapshot { sessions: list, .. } = self.reply().await {
                return list;
            }
        }
    }

    /// Send `msg` and expect it refused: the `Error` comes before the
    /// snapshot asked for after it (requests are answered in order), which
    /// is returned with it.
    async fn refused(&mut self, msg: ClientMsg) -> (String, Vec<SessionInfo>) {
        let what = format!("{msg:?}");
        self.send(msg).await;
        self.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
        let mut error = None;
        loop {
            match self.reply().await {
                ServerMsg::Error { message: e, .. } => error = Some(e),
                ServerMsg::Snapshot { sessions: list, .. } => {
                    return (error.unwrap_or_else(|| panic!("{what} wasn't refused")), list);
                }
                other => panic!("{what} was answered {other:?}"),
            }
        }
    }

    /// End `address`, wait until it is listed as exited, and remove it: it
    /// has left the list.
    async fn end(&mut self, address: &str) {
        self.send(ClientMsg::Kill { id: 0, terminal: address.into() }).await;
        loop {
            match self.next().await {
                ServerMsg::Done { .. } => break,
                ServerMsg::Error { message, .. } => panic!("{address} wasn't ended: {message}"),
                _ => {}
            }
        }
        self.gone(address).await;
        self.remove(address).await;
    }

    /// Send `msg` and wait for its `Done`.
    async fn done(&mut self, msg: ClientMsg) {
        let what = format!("{msg:?}");
        self.send(msg).await;
        loop {
            match self.next().await {
                ServerMsg::Done { .. } => return,
                ServerMsg::Error { message, .. } => panic!("{what} was refused: {message}"),
                _ => {}
            }
        }
    }

    /// Remove `address`, which has exited, and wait for it to leave the list.
    async fn remove(&mut self, address: &str) {
        if !listed(&self.list().await, address) {
            return;
        }
        self.send(ClientMsg::Remove { id: 0, terminal: address.into() }).await;
        loop {
            match self.next().await {
                ServerMsg::Done { .. } => break,
                ServerMsg::Error { message, .. } => panic!("{address} wasn't removed: {message}"),
                _ => {}
            }
        }
        assert!(!listed(&self.list().await, address), "{address} is still listed once removed");
    }

    /// Wait until `address`'s program has ended (it may take a moment): it
    /// is listed as exited, or no longer listed.
    async fn gone(&mut self, address: &str) {
        eventually(Duration::from_secs(10), async || holds(!running(&self.list().await, address)))
            .await
            .unwrap_or_else(|()| panic!("{address} is still running"));
    }
}

/// Every terminal listed, by number: `pair/1`.
fn addresses(list: &[SessionInfo]) -> Vec<String> {
    list.iter().flat_map(|s| s.terminals.iter().map(move |t| format!("{}/{}", s.name, t.number))).collect()
}

/// Something `address` names is listed: a terminal by number, name or id,
/// or a session.
fn listed(list: &[SessionInfo], address: &str) -> bool {
    list.iter().any(|s| {
        s.name == address
            || s.terminals.iter().any(|t| {
                format!("{}/{}", s.name, t.number) == address
                    || t.address(&s.name) == address
                    || id_address(t.id) == address
            })
    })
}

/// `address` is listed and its program hasn't ended.
fn running(list: &[SessionInfo], address: &str) -> bool {
    list.iter().any(|s| {
        s.terminals.iter().any(|t| {
            let named = format!("{}/{}", s.name, t.number) == address || t.address(&s.name) == address;
            named && !matches!(t.state, TerminalState::Exited { .. } | TerminalState::Lost)
        })
    })
}

/// How `address` is listed, if it is.
fn state_of(list: &[SessionInfo], address: &str) -> Option<(TerminalState, bool)> {
    list.iter().find_map(|s| {
        s.terminals.iter().find(|t| format!("{}/{}", s.name, t.number) == address).map(|t| (t.state.clone(), t.keep))
    })
}

fn kill(t: &str) -> ClientMsg {
    ClientMsg::Kill { id: 0, terminal: t.into() }
}

fn create(name: &str) -> ClientMsg {
    ClientMsg::Create {
        id: 0,
        name: Some(name.into()),
        command: Some(vec!["cat".into()]),
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    }
}

fn start(session: &str) -> ClientMsg {
    ClientMsg::Start {
        id: 0,
        session: session.into(),
        name: None,
        command: Some(vec!["cat".into()]),
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    }
}

/// A scratch folder, removed on drop: under the system's temp folder, the
/// one place sure not to be inside a repository (this one's, say).
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("yori-sessions-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    /// Its folder `name`, made: a session started there is called `name`.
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

#[tokio::test]
async fn a_session_is_named_after_its_folder_and_a_terminal_by_its_number_or_given_name() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("names");
    let src = folders.sub("api").join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir(folders.0.join("api").join(".git")).unwrap();

    // The repository's name, from anywhere in it; then made unique.
    assert_eq!(alice.create(&src, None).await, "api/1");
    assert_eq!(alice.create(&folders.0.join("api"), Some("tests")).await, "api-2/tests");
    // Outside a repository, the folder's own name.
    let own = format!("{}/1", folders.0.file_name().unwrap().display());
    assert_eq!(alice.create(&folders.0, None).await, own);
    // A terminal's name is checked when it is given.
    let (e, after) = alice
        .refused(ClientMsg::Create {
            id: 0,
            name: Some("7".into()),
            command: Some(vec!["cat".into()]),
            cwd: Some(folders.0.display().to_string()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    assert!(e.contains("can't be a number"), "{e}");
    assert_eq!(addresses(&after).len(), 3, "nothing started");
    for t in addresses(&alice.list().await) {
        alice.end(&t).await;
    }
}

#[tokio::test]
async fn terminals_are_addressed_by_name_number_or_id_and_a_session_alone_names_only_one() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("addresses");
    assert_eq!(alice.create(&folders.sub("pair"), None).await, "pair/1");
    assert_eq!(alice.start("pair", Some("tests")).await.unwrap(), "pair/tests");
    assert_eq!(alice.start("pair", None).await.unwrap(), "pair/3");
    let list = alice.list().await;
    let numbers: Vec<u32> = list[0].terminals.iter().map(|t| t.number).collect();
    assert_eq!(numbers, [1, 2, 3], "in start order");
    assert_eq!(list[0].terminals[1].name.as_deref(), Some("tests"));

    // Attaching by name, by number, by id; by the session alone only with one.
    for address in ["pair/tests", "pair/2", &id_address(list[0].terminals[1].id)] {
        assert_eq!(alice.attach_once(address).await, "pair/tests");
    }
    let by_session_id = format!("{}/3", id_address(list[0].id));
    assert_eq!(alice.attach_once(&by_session_id).await, "pair/3");
    let (e, _) = alice.refused(ClientMsg::Attach { id: 0, terminal: "pair".into(), cols: 80, rows: 24 }).await;
    assert_eq!(e, "session pair has 3 terminals, so say which one: pair/1, pair/tests, pair/3");
    let (e, _) = alice.refused(ClientMsg::Attach { id: 0, terminal: "pair/9".into(), cols: 80, rows: 24 }).await;
    assert!(e.starts_with("no terminal \"pair/9\""), "{e}");

    // Ending one of several needs its address; `KillAll` ends them all.
    let (e, after) = alice.refused(kill("pair")).await;
    assert!(e.contains("has 3 terminals"), "{e}");
    assert_eq!(addresses(&after).len(), 3, "nothing ended");
    // Names are unique in the session, and never numbers or ids.
    assert!(alice.start("pair", Some("tests")).await.unwrap_err().contains("already has a terminal"));
    assert!(alice.start("pair", Some("7")).await.unwrap_err().contains("can't be a number"));
    assert!(alice.start("pair", Some("#1")).await.unwrap_err().contains("reads as an id"));

    alice.send(ClientMsg::KillAll { id: 0, session: "pair".into() }).await;
    for t in ["pair/1", "pair/2", "pair/3"] {
        alice.gone(t).await;
    }
}

#[tokio::test]
async fn a_session_with_no_terminals_left_is_removed() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("removed");
    let pair = folders.sub("pair");
    alice.create(&pair, None).await;
    alice.start("pair", None).await.unwrap();
    alice.end("pair/1").await;
    let list = alice.list().await;
    assert_eq!(addresses(&list), ["pair/2"], "the session stays while it has a terminal");
    let id = list[0].id;
    alice.end("pair/2").await;
    assert!(alice.list().await.is_empty());
    assert_eq!(d.session_id("pair"), None, "gone, not only unlisted");
    // Its name is free again; the new one is another session.
    alice.create(&pair, None).await;
    assert_ne!(alice.list().await[0].id, id);
    alice.end("pair/1").await;
}

#[tokio::test]
async fn a_connection_granted_one_session_cant_see_or_join_another() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("grants");
    alice.create(&folders.sub("open"), None).await;
    alice.create(&folders.sub("secret"), None).await;
    let secret = alice.list().await.into_iter().find(|s| s.name == "secret").unwrap();
    let (secret_id, secret_terminal) = (id_address(secret.id), id_address(secret.terminals[0].id));
    for role in [Role::Viewer, Role::Editor, Role::Owner] {
        let mut kai = Client::member(&d, "kai", "open", role).await;
        let list = kai.list().await;
        assert_eq!(list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["open"], "{role:?}");
        // Everything about the other session is refused exactly as if it
        // didn't exist, by name or by id: nothing about it is sent.
        let missing = "no session called \"secret\"";
        for msg in [
            ClientMsg::Join { id: 0, session: "secret".into() },
            ClientMsg::Attach { id: 0, terminal: "secret".into(), cols: 80, rows: 24 },
            ClientMsg::Attach { id: 0, terminal: "secret/1".into(), cols: 80, rows: 24 },
            start("secret"),
            kill("secret/1"),
            ClientMsg::KillAll { id: 0, session: "secret".into() },
        ] {
            let (e, _) = kai.refused(msg).await;
            assert!(e.starts_with(missing), "{role:?}: {e}");
        }
        let unknown = |id: &str| format!("no terminal or session {:?}", id);
        for by_id in [&secret_id, &secret_terminal] {
            let (e, _) = kai.refused(ClientMsg::Attach { id: 0, terminal: by_id.clone(), cols: 80, rows: 24 }).await;
            assert_eq!(e, unknown(by_id), "{role:?}");
            let (e, _) = kai.refused(kill(by_id)).await;
            assert_eq!(e, unknown(by_id), "{role:?}");
        }
        let (e, _) = kai.refused(ClientMsg::Join { id: 0, session: secret_id.clone() }).await;
        assert_eq!(e, format!("no session called {secret_id:?}"));
        let (e, _) =
            kai.refused(ClientMsg::Attach { id: 0, terminal: "#0123456789abcdef".into(), cols: 80, rows: 24 }).await;
        assert_eq!(e, unknown("#0123456789abcdef"), "an id that is nobody's reads the same");
        // Nor the daemon's status, which lists every terminal.
        let (e, _) = kai.refused(ClientMsg::Status { id: 0 }).await;
        assert!(e.contains("only an owner of this machine"), "{e}");
        // Nor a new session, whatever its role in this one.
        let (e, _) = kai.refused(create("mine")).await;
        assert!(e.contains("only an owner can start new sessions"), "{e}");
    }
    let all = addresses(&alice.list().await);
    assert_eq!(all, ["open/1", "secret/1"], "nothing changed");
    // The transport may grant more while the connection is open.
    let id = d.session_id("open").unwrap();
    let grants = yori_daemon::SessionGrants::default();
    grants.give(id, Role::Viewer);
    let mut vera = Client::connect(&d, "vera", Grant::Sessions(grants.clone())).await;
    assert_eq!(vera.list().await.len(), 1);
    grants.give(d.session_id("secret").unwrap(), Role::Viewer);
    vera.send(ClientMsg::Join { id: 0, session: "secret".into() }).await;
    match vera.reply().await {
        ServerMsg::Joined { session: s, .. } => {
            assert_eq!(s.name, "secret");
            assert_eq!(s.member(vera.id).map(|m| m.role), Some(Role::Viewer), "a member with its grant's role");
        }
        other => panic!("{other:?}"),
    }
    for t in all {
        alice.end(&t).await;
    }
}

#[tokio::test]
async fn a_relative_folder_is_refused_never_taken_for_the_home_folder() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("relative");
    alice.create(&folders.sub("api"), None).await;
    for folder in ["api", "./api", "", "~/api"] {
        let in_folder = |msg| match msg {
            ClientMsg::Create { id, name, command, cols, rows, keep, .. } => {
                ClientMsg::Create { id, name, command, cwd: Some(folder.into()), cols, rows, keep, conversation: None }
            }
            ClientMsg::Start { id, session, name, command, cols, rows, keep, .. } => ClientMsg::Start {
                id,
                session,
                name,
                command,
                cwd: Some(folder.into()),
                cols,
                rows,
                keep,
                conversation: None,
            },
            other => other,
        };
        for msg in [create("rel"), start("api")] {
            let (e, after) = alice.refused(in_folder(msg)).await;
            assert_eq!(e, format!("the folder {folder:?} isn't a full path (one that starts with /)"));
            assert_eq!(addresses(&after), ["api/1"], "nothing started");
        }
    }
    alice.end("api/1").await;
}

#[tokio::test]
async fn a_viewer_can_neither_start_nor_end() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("viewer");
    alice.create(&folders.sub("pair"), None).await;
    let mut vera = Client::member(&d, "vera", "pair", Role::Viewer).await;
    // Once its program is known (read a moment after it starts), so the
    // listing changes only by what she does.
    let deadline = std::time::Instant::now() + WAIT;
    let before = loop {
        let list = alice.list().await;
        if list[0].terminals[0].program.is_some() {
            break list;
        }
        assert!(std::time::Instant::now() < deadline, "its program was never read: {list:?}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    let (e, _) = vera.refused(start("pair")).await;
    assert_eq!(e, "viewers can't start terminals");
    let (e, _) = vera.refused(kill("pair/1")).await;
    assert_eq!(e, "viewers can't end terminals");
    let (e, _) = vera.refused(ClientMsg::KillAll { id: 0, session: "pair".into() }).await;
    assert_eq!(e, "viewers can't end terminals");
    let (e, _) = vera.refused(create("mine")).await;
    assert!(e.contains("only an owner can start new sessions"), "{e}");
    // She may watch, but not drive.
    vera.send(ClientMsg::Attach { id: 0, terminal: "pair".into(), cols: 80, rows: 24 }).await;
    assert!(matches!(vera.reply().await, ServerMsg::Attached { .. }));
    let (e, _) = vera.refused(ClientMsg::TakeControl { id: 0 }).await;
    assert_eq!(e, "viewers can't drive");
    let mut after = alice.list().await;
    // Only who watches changed: she is a member now, watching pair/1.
    assert!(after[0].member(vera.id).is_some_and(|m| m.role == Role::Viewer));
    after[0].members.retain(|m| m.id != vera.id);
    assert_eq!(after, before, "nothing else changed");
    alice.end("pair/1").await;
}

#[tokio::test]
async fn an_editor_starts_terminals_and_ends_only_those_they_started() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("editor");
    alice.create(&folders.sub("pair"), None).await;
    let mut kai = Client::member(&d, "kai", "pair", Role::Editor).await;
    assert_eq!(kai.start("pair", Some("kais")).await.unwrap(), "pair/kais");
    // Starting one made him a member, with his grant's role.
    let list = alice.list().await;
    assert_eq!(list[0].member(kai.id).map(|m| m.role), Some(Role::Editor));

    // Alice's terminal isn't his to end, alone or with the rest.
    let (e, after) = kai.refused(kill("pair/1")).await;
    assert_eq!(e, "editors can end only the terminals they started, and pair/1 isn't one of them");
    assert_eq!(addresses(&after), ["pair/1", "pair/2"]);
    let (e, after) = kai.refused(ClientMsg::KillAll { id: 0, session: "pair".into() }).await;
    assert!(e.starts_with("editors can end only the terminals they started"), "{e}");
    assert_eq!(addresses(&after), ["pair/1", "pair/2"], "all or none: none");
    // Nor may he start a session of his own.
    let (e, _) = kai.refused(create("mine")).await;
    assert!(e.contains("only an owner can start new sessions"), "{e}");

    // His own he ends. Another connection is another member: what this
    // one started isn't that one's (until connections have identities, M4).
    let mut kai_again = Client::member(&d, "kai", "pair", Role::Editor).await;
    let (e, _) = kai_again.refused(kill("pair/kais")).await;
    assert!(e.starts_with("editors can end only"), "{e}");
    kai.end("pair/kais").await;
    // With Alice's gone too, the session's terminals are all his: all of them end.
    assert_eq!(kai.start("pair", None).await.unwrap(), "pair/3");
    alice.end("pair/1").await;
    kai.start("pair", None).await.unwrap();
    kai.send(ClientMsg::KillAll { id: 0, session: "pair".into() }).await;
    kai.gone("pair/3").await;
    kai.gone("pair/4").await;
    // Exited, they stay listed until he removes them.
    kai.remove("pair/3").await;
    kai.remove("pair/4").await;
    assert!(alice.list().await.is_empty());
}

#[tokio::test]
async fn an_owner_of_a_session_ends_anything_in_it_but_starts_no_session() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("owner");
    alice.create(&folders.sub("pair"), None).await;
    let mut kai = Client::member(&d, "kai", "pair", Role::Editor).await;
    kai.start("pair", Some("kais")).await.unwrap();
    let mut olga = Client::member(&d, "olga", "pair", Role::Owner).await;
    olga.end("pair/kais").await;
    let (e, _) = olga.refused(create("hers")).await;
    assert!(e.contains("only an owner can start new sessions"), "{e}");
    let (e, _) = olga.refused(ClientMsg::Status { id: 0 }).await;
    assert!(e.contains("only an owner of this machine"), "{e}");
    olga.end("pair/1").await;
    assert!(alice.list().await.is_empty());
}

#[tokio::test]
async fn the_environment_names_the_session_and_the_terminal() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("environment");
    let cwd = Some(folders.sub("pair").display().to_string());
    let script = "echo \"in=$YORI_SESSION/$YORI_TERMINAL\"; exec cat";
    let command = Some(vec!["/bin/sh".to_string(), "-c".into(), script.into()]);
    alice
        .send(ClientMsg::Create {
            id: 0,
            name: None,
            command: command.clone(),
            cwd,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    assert!(matches!(alice.reply().await, ServerMsg::Created { .. }));
    alice
        .send(ClientMsg::Start {
            id: 0,
            session: "pair".into(),
            name: Some("dev".into()),
            command,
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    assert!(matches!(alice.reply().await, ServerMsg::Created { .. }));
    for (t, want) in [("pair/1", "in=pair/1"), ("pair/dev", "in=pair/dev")] {
        alice.send(ClientMsg::Attach { id: 0, terminal: t.into(), cols: 80, rows: 24 }).await;
        let mut seen = String::new();
        while !seen.contains(want) {
            match alice.next().await {
                ServerMsg::Attached { screen, .. } | ServerMsg::Output(screen) => {
                    seen.push_str(&String::from_utf8_lossy(&screen))
                }
                _ => {}
            }
        }
    }
    alice.send(ClientMsg::Close).await;
    alice.send(ClientMsg::KillAll { id: 0, session: "pair".into() }).await;
    alice.gone("pair/1").await;
    alice.gone("pair/2").await;
}

/// An exited terminal stays listed, read-only, until
/// an Owner, or the Editor who started it, removes it.
#[tokio::test]
async fn an_exited_terminal_stays_listed_until_someone_who_may_removes_it() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("exited");
    alice.create(&folders.sub("pair"), None).await;
    let mut kai = Client::member(&d, "kai", "pair", Role::Editor).await;
    let mut vic = Client::member(&d, "vic", "pair", Role::Viewer).await;
    let kais = kai.start("pair", Some("kais")).await.unwrap();
    alice.send(kill("pair/1")).await;
    alice.gone("pair/1").await;
    assert!(
        matches!(state_of(&alice.list().await, "pair/1"), Some((TerminalState::Exited { .. }, false))),
        "listed as exited"
    );

    // Nobody may end it again, keep it, or drive it.
    let remove = |t: &str| ClientMsg::Remove { id: 0, terminal: t.into() };
    let (e, _) = alice.refused(kill("pair/1")).await;
    assert!(e.contains("has already ended"), "{e}");
    let (e, _) = alice.refused(ClientMsg::Keep { id: 0, terminal: "pair/1".into(), keep: true }).await;
    assert!(e.contains("has ended"), "{e}");
    alice.send(ClientMsg::Attach { id: 0, terminal: "pair/1".into(), cols: 80, rows: 24 }).await;
    assert!(matches!(alice.reply().await, ServerMsg::Attached { .. }));
    // Attaching it shows its last screen, then says it ended.
    assert!(matches!(alice.reply().await, ServerMsg::Exited { .. }));
    alice.send(ClientMsg::TakeControl { id: 0 }).await;
    let ServerMsg::Error { message: e, .. } = alice.reply().await else { panic!("taking control wasn't refused") };
    assert!(e.contains("has ended"), "{e}");
    let list = alice.list().await;
    assert!(list[0].driver_of(list[0].terminals[0].id).is_none(), "nobody drives an exited terminal");

    // A Viewer may not remove it, nor an Editor who didn't start it; a
    // running terminal isn't removed at all.
    let (e, list) = vic.refused(remove("pair/1")).await;
    assert!(e.contains("viewers can't remove"), "{e}");
    assert!(listed(&list, "pair/1"));
    let (e, _) = kai.refused(remove("pair/1")).await;
    assert!(e.contains("editors can remove only the terminals they started"), "{e}");
    let (e, _) = alice.refused(remove(&kais)).await;
    assert!(e.contains("is still running"), "{e}");
    // The Editor removes the one they started, once it has ended; an Owner any.
    kai.end(&kais).await;
    alice.remove("pair/1").await;
    assert!(alice.list().await.is_empty(), "the session went with its last terminal");
    assert_eq!(d.session_id("pair"), None);
}

/// A session keeps at most 32 exited terminals; when another
/// exits, the one that exited first leaves the list.
#[tokio::test]
async fn a_session_keeps_at_most_32_exited_terminals_the_first_to_exit_going_first() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("many");
    alice.create(&folders.sub("many"), None).await;
    // One more than are kept, plus one still running.
    for _ in 0..MAX_EXITED + 1 {
        alice.start("many", None).await.unwrap();
    }
    for n in 1..=MAX_EXITED + 1 {
        let t = format!("many/{n}");
        alice.send(kill(&t)).await;
        alice.gone(&t).await;
    }
    let list = alice.list().await;
    let exited: Vec<u32> = list[0]
        .terminals
        .iter()
        .filter(|t| matches!(t.state, TerminalState::Exited { .. }))
        .map(|t| t.number)
        .collect();
    assert_eq!(exited, (2..=MAX_EXITED as u32 + 1).collect::<Vec<_>>(), "the first to exit went");
    assert!(running(&list, &format!("many/{}", MAX_EXITED + 2)));
    alice.send(ClientMsg::KillAll { id: 0, session: "many".into() }).await;
    alice.gone(&format!("many/{}", MAX_EXITED + 2)).await;
}

/// A terminal is kept from the start (`keep` on `Create` or
/// `Start`) or marked later, by an Owner or the Editor who started it; the
/// listing says so.
#[tokio::test]
async fn a_terminal_is_kept_from_the_start_or_later_by_who_may() {
    let d = Daemon::new();
    let mut alice = Client::owner(&d, "alice").await;
    let folders = Folder::new("keep");
    let cwd = Some(folders.sub("pair").display().to_string());
    let command = Some(vec!["cat".to_string()]);
    alice
        .send(ClientMsg::Create {
            id: 0,
            name: None,
            command,
            cwd,
            cols: 80,
            rows: 24,
            keep: Some(true),
            conversation: None,
        })
        .await;
    assert!(matches!(alice.reply().await, ServerMsg::Created { .. }));
    assert_eq!(state_of(&alice.list().await, "pair/1"), Some((TerminalState::Running, true)));
    let mut kai = Client::member(&d, "kai", "pair", Role::Editor).await;
    let mut vic = Client::member(&d, "vic", "pair", Role::Viewer).await;
    let kais = kai.start("pair", None).await.unwrap();
    let keep = |t: &str, keep: bool| ClientMsg::Keep { id: 0, terminal: t.into(), keep };
    let (e, _) = vic.refused(keep("pair/1", false)).await;
    assert!(e.contains("viewers can't keep"), "{e}");
    let (e, list) = kai.refused(keep("pair/1", false)).await;
    assert!(e.contains("editors can keep only the terminals they started"), "{e}");
    assert_eq!(state_of(&list, "pair/1"), Some((TerminalState::Running, true)), "a refusal changes nothing");
    kai.done(keep(&kais, true)).await;
    alice.done(keep("pair/1", false)).await;
    let list = alice.list().await;
    assert_eq!(state_of(&list, "pair/1"), Some((TerminalState::Running, false)));
    assert_eq!(state_of(&list, &kais), Some((TerminalState::Running, true)));
    alice.send(ClientMsg::KillAll { id: 0, session: "pair".into() }).await;
    alice.gone("pair/1").await;
    alice.gone(&kais).await;
}
