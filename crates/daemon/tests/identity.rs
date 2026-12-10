//! Identity and roles: this
//! machine's key and name, the trust store and what each key it trusts is
//! let do, who started a terminal, live changes to a grant, and numbering
//! that tells a member nothing about sessions it can't see. Every
//! connection here is a transport's: the local socket's grant, a key the
//! trust store admits (as the QUIC transport will hand it over), or a key
//! the test gives (as the scenario harness does).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Admission, Config, Daemon, Grant, Launch, version};
use yori_net::{DeviceKey, PublicKey};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, Role, ServerMsg, SessionInfo};

use crate::support::hand_over::{Asker, hand_over, successor};
use crate::support::{eventually, holds};

const WAIT: Duration = Duration::from_secs(30);

/// A private scratch home `/tmp/yori-XXXXXX`, deleted on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        Scratch(PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap()))
    }

    /// A folder in it, for a session to be named after.
    fn folder(&self, name: &str) -> String {
        let dir = self.0.join("work").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir.display().to_string()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A daemon with its home in `home`, its holders in this process.
async fn daemon_in(home: &Path) -> Arc<Daemon> {
    let config = Config::new(Some(home.into()), None, version::info("identity"), Launch::InProcess, Vec::new());
    Daemon::start(config).await.unwrap()
}

/// As [`daemon_in`], with what it logs.
async fn logging_daemon_in(home: &Path) -> (Arc<Daemon>, Arc<std::sync::Mutex<Vec<String>>>) {
    let logged: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let mut config = Config::new(Some(home.into()), None, version::info("identity"), Launch::InProcess, Vec::new());
    let lines = logged.clone();
    config.log = yori_daemon::Log::to(move |line| lines.lock().unwrap().push(line.to_string()));
    (Daemon::start(config).await.unwrap(), logged)
}

fn new_key() -> PublicKey {
    DeviceKey::generate().unwrap().public()
}

struct Client {
    id: u64,
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    channel: Option<u16>,
}

impl Client {
    /// A connection the way `admission` lets it in (none: this machine's
    /// own socket's grant), not yet said hello.
    fn unwelcomed(daemon: &Arc<Daemon>, admission: Option<Admission>) -> Client {
        Client::unwelcomed_through(daemon, admission, 1 << 20)
    }

    /// As [`Client::unwelcomed`], through a pipe of `buffer` bytes.
    fn unwelcomed_through(daemon: &Arc<Daemon>, admission: Option<Admission>, buffer: usize) -> Client {
        let (ours, theirs) = tokio::io::duplex(buffer);
        let (r, w) = tokio::io::split(theirs);
        match admission {
            Some(a) => drop(tokio::spawn(daemon.clone().serve_admitted(r, w, a))),
            None => drop(tokio::spawn(daemon.clone().serve(r, w, Grant::Machine))),
        }
        let (r, w) = tokio::io::split(ours);
        Client { id: 0, rd: proto::reader(r), wr: proto::writer(w), channel: None }
    }

    /// Say hello as `name`: what the daemon greets it with.
    async fn hello(&mut self, name: &str) -> Option<Greeting> {
        proto::send_hello(&mut self.wr, &Hello { version: PROTOCOL_VERSION, name: name.into() }).await.unwrap();
        let greeting = proto::recv_greeting(&mut self.rd).await.unwrap();
        if let Some(Greeting::Welcome(w)) = &greeting {
            self.id = w.client_id;
        }
        greeting
    }

    async fn connect_as(daemon: &Arc<Daemon>, name: &str, admission: Option<Admission>) -> Client {
        let mut c = Client::unwelcomed(daemon, admission);
        match c.hello(name).await {
            Some(Greeting::Welcome(_)) => c,
            other => panic!("expected Welcome, got {other:?}"),
        }
    }

    /// A connection the way `admission` lets it in, saying hello as `name`.
    async fn connect(daemon: &Arc<Daemon>, name: &str, admission: Admission) -> Client {
        Client::connect_as(daemon, name, Some(admission)).await
    }

    /// This machine's own socket.
    async fn local(daemon: &Arc<Daemon>) -> Client {
        Client::connect_as(daemon, "alice", None).await
    }

    /// `key` over the network, as the trust store admits it.
    async fn remote(daemon: &Arc<Daemon>, name: &str, key: &PublicKey) -> Client {
        Client::connect(daemon, name, daemon.admit(key).unwrap()).await
    }

    async fn send(&mut self, msg: ClientMsg) {
        let channel = if msg.is_request() { 0 } else { self.channel.expect("attach a terminal first") };
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    /// The next message and its channel, granting back credit.
    async fn next_on(&mut self) -> Option<(u16, ServerMsg)> {
        let (channel, msg) = timeout(WAIT, proto::recv_on(&mut self.rd))
            .await
            .expect("timed out waiting for the daemon")
            .ok()
            .flatten()?;
        match &msg {
            ServerMsg::Attached { .. } => self.channel = Some(channel),
            ServerMsg::Closed if self.channel == Some(channel) => self.channel = None,
            _ => {}
        }
        if msg.credited() > 0 {
            let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
            let _ = proto::send_on(&mut self.wr, channel, &credit).await;
        }
        Some((channel, msg))
    }

    async fn next(&mut self) -> ServerMsg {
        self.next_on().await.expect("the daemon hung up").1
    }

    /// The next answer to a request: not terminal traffic, an event or a notice.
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
                | ServerMsg::Event { .. }
                | ServerMsg::Error { id: None, .. } => {}
                other => return other,
            }
        }
    }

    /// Ask, and expect a refusal: its message.
    async fn refused(&mut self, msg: ClientMsg) -> String {
        let what = format!("{msg:?}");
        self.send(msg).await;
        match self.reply().await {
            ServerMsg::Error { message, .. } => message,
            other => panic!("{what} was answered {other:?}"),
        }
    }

    async fn create(&mut self, folder: &str, keep: Option<bool>) -> String {
        let command = Some(vec!["cat".to_string()]);
        let cwd = Some(folder.to_string());
        self.send(ClientMsg::Create { id: 0, name: None, command, cwd, cols: 80, rows: 24, keep, conversation: None })
            .await;
        match self.reply().await {
            ServerMsg::Created { terminal, .. } => terminal,
            other => panic!("expected Created, got {other:?}"),
        }
    }

    async fn start(&mut self, session: &str) -> Result<String, String> {
        let command = Some(vec!["cat".to_string()]);
        let msg = ClientMsg::Start {
            id: 0,
            session: session.into(),
            name: None,
            command,
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        };
        self.send(msg).await;
        match self.reply().await {
            ServerMsg::Created { terminal, .. } => Ok(terminal),
            ServerMsg::Error { message, .. } => Err(message),
            other => panic!("expected Created, got {other:?}"),
        }
    }

    async fn attach(&mut self, address: &str) {
        self.send(ClientMsg::Attach { id: 0, terminal: address.into(), cols: 80, rows: 24 }).await;
        match self.reply().await {
            ServerMsg::Attached { .. } => {}
            other => panic!("{address} wasn't attached: {other:?}"),
        }
    }

    async fn done(&mut self, msg: ClientMsg) {
        let what = format!("{msg:?}");
        self.send(msg).await;
        match self.reply().await {
            ServerMsg::Done { .. } => {}
            other => panic!("{what} wasn't done: {other:?}"),
        }
    }

    async fn list(&mut self) -> Vec<SessionInfo> {
        self.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
        loop {
            if let ServerMsg::Snapshot { sessions, .. } = self.reply().await {
                return sessions;
            }
        }
    }

    async fn key(&mut self, new: bool) -> yori_proto::KeyInfo {
        self.send(ClientMsg::Key { id: 0, new }).await;
        match self.reply().await {
            ServerMsg::Key { key, .. } => key,
            other => panic!("expected Key, got {other:?}"),
        }
    }

    async fn net(&mut self) -> yori_proto::NetStatus {
        self.send(ClientMsg::Net { id: 0 }).await;
        match self.reply().await {
            ServerMsg::Net { net, .. } => net,
            other => panic!("expected Net, got {other:?}"),
        }
    }

    async fn trust(&mut self) -> yori_proto::TrustInfo {
        self.send(ClientMsg::Trust { id: 0 }).await;
        match self.reply().await {
            ServerMsg::Trust { trust, .. } => trust,
            other => panic!("expected Trust, got {other:?}"),
        }
    }

    async fn trust_add(&mut self, key: &PublicKey, name: &str) -> yori_proto::TrustedDevice {
        self.send(ClientMsg::TrustAdd { id: 0, key: *key.as_bytes(), name: name.into() }).await;
        match self.reply().await {
            ServerMsg::Trusted { device, .. } => device,
            other => panic!("expected Trusted, got {other:?}"),
        }
    }

    async fn untrust(&mut self, who: &str, session: Option<&str>, check: bool) -> yori_proto::Untrusted {
        self.send(ClientMsg::Untrust { id: 0, who: who.into(), session: session.map(str::to_string), check }).await;
        match self.reply().await {
            ServerMsg::Untrusted { untrusted, .. } => untrusted,
            other => panic!("expected Untrusted, got {other:?}"),
        }
    }

    async fn types(&mut self, text: &str) {
        self.send(ClientMsg::Input(text.as_bytes().to_vec().into())).await;
    }

    /// Wait for `text` among the output on the attached channel.
    async fn sees(&mut self, text: &str) {
        let mut seen = Vec::new();
        loop {
            match self.next().await {
                ServerMsg::Output(b) | ServerMsg::Screen(b) => seen.extend_from_slice(&b),
                _ => {}
            }
            if String::from_utf8_lossy(&seen).contains(text) {
                return;
            }
        }
    }
}

#[tokio::test]
async fn a_key_is_made_on_the_first_start_privately_and_kept_across_restarts() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let path = home.0.join("device.key");
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(&home.0).unwrap().permissions().mode() & 0o777, 0o700);
    let first = Client::local(&d).await.key(false).await;
    assert_eq!(first.fingerprint, yori_net::fingerprint(&first.key));
    let written = std::fs::read(&path).unwrap();
    d.stop_writing();
    drop(d);
    let again = daemon_in(&home.0).await;
    assert_eq!(Client::local(&again).await.key(false).await, first, "the same key after a restart");
    assert_eq!(std::fs::read(&path).unwrap(), written, "never written over");
}

#[tokio::test]
async fn a_new_key_is_made_only_when_asked_and_by_an_owner_of_the_machine() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let old = alice.key(false).await;
    let new = alice.key(true).await;
    assert_ne!(new.key, old.key);
    assert_eq!(alice.key(false).await, new);
    // A member may see the machine's key, never replace it.
    let kai = new_key();
    let folder = home.folder("pair");
    alice.create(&folder, None).await;
    d.trust_member(&kai, "kai", d.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    let mut kai = Client::remote(&d, "kai", &kai).await;
    assert_eq!(kai.key(false).await, new);
    assert!(kai.refused(ClientMsg::Key { id: 0, new: true }).await.contains("only an owner of this machine"));
}

#[tokio::test]
async fn a_key_removed_between_admission_and_hello_is_refused_at_hello() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    alice.create(&home.folder("pair"), None).await;
    let kai = new_key();
    d.trust_member(&kai, "kai", d.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    // Let in by its transport, but its hello held back meanwhile.
    let mut late = Client::unwelcomed(&d, Some(d.admit(&kai).unwrap()));
    let removed = alice.untrust("kai", None, false).await;
    assert_eq!((removed.entirely, removed.disconnected), (true, 0), "not connected yet");
    let expected = format!("this machine doesn't trust your key {}", kai.fingerprint().short());
    assert_eq!(late.hello("kai").await, Some(Greeting::Refused(expected)));
    // A session taken meanwhile is gone from what it is given, too.
    d.trust_member(&kai, "kai", d.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    alice.create(&home.folder("more"), None).await;
    d.trust_member(&kai, "kai", d.session_id("more").unwrap(), Role::Viewer).await.unwrap();
    let mut late = Client::unwelcomed(&d, Some(d.admit(&kai).unwrap()));
    alice.untrust("kai", Some("pair"), false).await;
    assert!(matches!(late.hello("kai").await, Some(Greeting::Welcome(w)) if w.role == Role::Viewer));
    let listed: Vec<String> = late.list().await.into_iter().map(|s| s.name).collect();
    assert_eq!(listed, ["more"]);

    // Removed while its `Welcome` is being written to it (it doesn't read,
    // through a pipe too small for the `Welcome`): never served after.
    let mut stalled = Client::unwelcomed_through(&d, Some(d.admit(&kai).unwrap()), 8);
    proto::send_hello(&mut stalled.wr, &Hello { version: PROTOCOL_VERSION, name: "kai".into() }).await.unwrap();
    // It is registered once it has said hello: then removed.
    eventually(WAIT, async || {
        let connections = alice.net().await.connections;
        if connections.iter().any(|c| c.fingerprint == kai.fingerprint()) { Ok(()) } else { Err(connections) }
    })
    .await
    .unwrap_or_else(|connections| panic!("never registered: {connections:?}"));
    let removed = alice.untrust("kai", None, false).await;
    assert_eq!(removed.disconnected, 2, "the one welcomed before, and this one: {removed:?}");
    // Whatever it reads now, it is never let use pair.
    if let Ok(Some(Greeting::Welcome(_))) = proto::recv_greeting(&mut stalled.rd).await {
        let start = ClientMsg::Start {
            id: 0,
            session: "pair".into(),
            name: None,
            command: Some(vec!["cat".into()]),
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        };
        let _ = proto::send_on(&mut stalled.wr, 0, &start).await;
        while let Ok(Some((_, msg))) = proto::recv_on::<_, ServerMsg>(&mut stalled.rd).await {
            assert!(!matches!(msg, ServerMsg::Created { .. }), "started a terminal after its removal");
        }
    }
    let running = alice.list().await.iter().find(|s| s.name == "pair").map_or(0, |s| s.terminals.len());
    assert_eq!(running, 1, "only Alice's");

    // Refused at hello, and never reading its refusal (a pipe too small for
    // it): no change to the trust store waits on it.
    let anna = new_key();
    d.trust_member(&anna, "anna", d.session_id("pair").unwrap(), Role::Viewer).await.unwrap();
    let mut deaf = Client::unwelcomed_through(&d, Some(d.admit(&anna).unwrap()), 8);
    alice.untrust("anna", None, false).await;
    proto::send_hello(&mut deaf.wr, &Hello { version: PROTOCOL_VERSION, name: "anna".into() }).await.unwrap();
    let added = timeout(WAIT, alice.trust_add(&new_key(), "desk")).await;
    assert!(added.is_ok(), "a trust change waited on a peer that doesn't read its refusal");
    drop(deaf);
}

#[tokio::test]
async fn a_member_named_as_a_devices_fingerprint_never_shadows_it() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let laptop = new_key();
    alice.trust_add(&laptop, "laptop").await;
    alice.create(&home.folder("pair"), None).await;
    let prefix = laptop.fingerprint().hex()[..8].to_string();
    let kai = new_key();
    d.trust_member(&kai, &prefix, d.session_id("pair").unwrap(), Role::Viewer).await.unwrap();
    let trust = alice.trust().await;
    assert_eq!(trust.members[0].name, "unnamed", "a name that reads as a fingerprint is none");
    let preview = alice.untrust(&prefix, None, true).await;
    assert_eq!((preview.name.as_str(), preview.key), ("laptop", *laptop.as_bytes()), "the prefix names the laptop");
    let user = std::env::var("USER").unwrap_or_default();
    if !user.is_empty() {
        let refused = alice.refused(ClientMsg::TrustName { id: 0, who: "laptop".into(), name: user }).await;
        assert!(refused.contains("already called"), "this machine's own user's name is reserved: {refused}");
    }
}

#[tokio::test]
async fn a_new_key_is_refused_over_the_network() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let laptop = new_key();
    Client::local(&d).await.trust_add(&laptop, "laptop").await;
    let mut from_laptop = Client::remote(&d, "matt", &laptop).await;
    let before = from_laptop.key(false).await;
    let refused = from_laptop.refused(ClientMsg::Key { id: 0, new: true }).await;
    assert!(refused.contains("only on this machine"), "{refused}");
    assert_eq!(from_laptop.key(false).await, before, "nothing changed");
}

#[tokio::test]
async fn a_listen_that_cant_be_read_keeps_networking_shut_and_says_why() {
    for config in ["[network]\nlisten = \"everywhere\"\n", "name = \n", "network = 3\n"] {
        let home = Scratch::new();
        std::fs::write(home.0.join("config.toml"), config).unwrap();
        let d = daemon_in(&home.0).await;
        let net = Client::local(&d).await.net().await;
        let why = net.not_listening.unwrap_or_default();
        assert!(why.ends_with("nothing is listened on until it is fixed"), "{config:?}: {why}");
        assert!(net.problems.iter().any(|p| p.contains("nothing is listened on")), "{config:?}: {:?}", net.problems);
    }
}

#[tokio::test]
async fn a_fifo_or_a_symlink_for_a_key_trust_store_or_settings_never_holds_the_daemon_up() {
    for file in ["device.key", "trust.json", "config.toml"] {
        for kind in ["fifo", "symlink", "dangling symlink"] {
            let home = Scratch::new();
            let path = home.0.join(file);
            match kind {
                "fifo" => {
                    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
                    // SAFETY: a NUL-terminated path that outlives the call.
                    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
                }
                "symlink" => {
                    std::fs::write(home.0.join("elsewhere"), "x").unwrap();
                    std::os::unix::fs::symlink(home.0.join("elsewhere"), &path).unwrap();
                }
                _ => std::os::unix::fs::symlink(home.0.join("nowhere"), &path).unwrap(),
            }
            let started = timeout(WAIT, daemon_in(&home.0)).await;
            let d = started.unwrap_or_else(|_| panic!("{file} as a {kind} held the daemon up"));
            let mut alice = Client::local(&d).await;
            let net = alice.net().await;
            // config.toml may be a symlink (it holds no secret): a dangling
            // one is no file, and one to a regular file is read.
            let unsaid = file == "config.toml" && kind == "dangling symlink";
            assert_eq!(net.problems.is_empty(), unsaid, "{file} as a {kind}: {net:?}");
            if file == "device.key" {
                assert!(alice.refused(ClientMsg::Key { id: 0, new: false }).await.contains("device.key can't be used"));
                assert!(std::fs::symlink_metadata(&path).is_ok(), "left as it was");
            }
        }
    }
}

#[tokio::test]
async fn a_config_toml_that_is_a_symlink_to_a_file_is_read() {
    let home = Scratch::new();
    std::fs::write(home.0.join("dotfiles-config.toml"), "name = \"studio\"\n").unwrap();
    std::os::unix::fs::symlink(home.0.join("dotfiles-config.toml"), home.0.join("config.toml")).unwrap();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    assert_eq!(alice.key(false).await.name, "studio");
    assert!(alice.net().await.problems.is_empty());
}

#[tokio::test]
async fn a_members_cap_holds_however_many_connections_start_at_once() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    alice.create(&home.folder("pair"), None).await;
    let kai = new_key();
    d.trust_member(&kai, "kai", d.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    // Four connections of Kai's, each asking for 8 at once: 32 asked, 16 may run.
    let mut asking = Vec::new();
    for _ in 0..4 {
        let mut c = Client::remote(&d, "kai", &kai).await;
        asking.push(tokio::spawn(async move {
            for _ in 0..8 {
                let start = ClientMsg::Start {
                    id: 0,
                    session: "pair".into(),
                    name: None,
                    command: Some(vec!["cat".into()]),
                    cwd: None,
                    cols: 80,
                    rows: 24,
                    keep: None,
                    conversation: None,
                };
                c.send(start).await;
            }
            let mut started = 0;
            for _ in 0..8 {
                if let ServerMsg::Created { .. } = c.reply().await {
                    started += 1;
                }
            }
            started
        }));
    }
    let mut started = 0;
    for a in asking {
        started += a.await.unwrap();
    }
    assert_eq!(started, 16, "exactly the cap");
    let list = alice.list().await;
    let running = list[0].terminals.iter().filter(|t| t.state == yori_proto::TerminalState::Running).count();
    assert_eq!(running, 17, "Kai's 16 and Alice's own");
}

#[tokio::test]
async fn an_unknown_key_is_refused_before_anything_is_served() {
    let d = Daemon::new();
    let stranger = new_key();
    let refused = d.admit(&stranger).unwrap_err().to_string();
    assert_eq!(refused, format!("this machine doesn't trust your key {}", stranger.fingerprint().short()));
}

#[tokio::test]
async fn a_members_grant_is_exactly_its_sessions_and_its_name_its_trust_entrys() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let pair = alice.create(&home.folder("pair"), None).await;
    alice.create(&home.folder("secret"), None).await;
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", d.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    // Kai says hello as "matt": his name here is his trust entry's.
    let mut kai = Client::remote(&d, "matt", &kai_key).await;
    let list = kai.list().await;
    assert_eq!(list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["pair"], "only the session his key gives");
    kai.attach(&pair).await;
    let list = alice.list().await;
    let pair_listing = list.iter().find(|s| s.name == "pair").unwrap();
    let member = pair_listing.member(kai.id).expect("kai is a member");
    assert_eq!(member.name, "kai", "a remote Hello's name is ignored");
    assert_eq!(member.fingerprint, Some(kai_key.fingerprint()));
    assert_eq!(member.role, Role::Editor);
    // Alice, on the local socket, has no fingerprint.
    alice.attach(&pair).await;
    let presence = loop {
        if let ServerMsg::Presence(p) = alice.next().await
            && p.member(alice.id).is_some()
        {
            break p;
        }
    };
    assert_eq!(presence.member(alice.id).unwrap().fingerprint, None);
    assert_eq!(presence.member(kai.id).unwrap().fingerprint, Some(kai_key.fingerprint()));
    assert_eq!(presence.member(kai.id).unwrap().name, "kai");
    // Refused as if it didn't exist.
    assert!(kai.refused(ClientMsg::Join { id: 0, session: "secret".into() }).await.contains("no session called"));
    assert!(kai.refused(ClientMsg::Status { id: 0 }).await.contains("only an owner of this machine"));
}

#[tokio::test]
async fn a_paired_device_is_owner_of_the_machine_but_for_a_restart_and_adding_trust() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let laptop = new_key();
    let device = alice.trust_add(&laptop, "laptop").await;
    assert_eq!((device.name.as_str(), device.fingerprint), ("laptop", laptop.fingerprint()));
    let mut from_laptop = Client::remote(&d, "matt", &laptop).await;
    from_laptop.create(&home.folder("api"), None).await;
    from_laptop.send(ClientMsg::Status { id: 0 }).await;
    assert!(matches!(from_laptop.reply().await, ServerMsg::Status { .. }));
    let mut from_laptop_in_major_one = Asker::admitted(&d, d.admit(&laptop).unwrap()).await;
    let refused = from_laptop_in_major_one.hand_over(successor("identity"), true).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("only on this machine")),
        "{refused:?}"
    );
    let checked = hand_over(&d, successor("identity"), true).await;
    assert!(matches!(checked, ServerMsg::HandoverOk { .. }), "allowed on the local socket: {checked:?}");
    let refused =
        from_laptop.refused(ClientMsg::TrustAdd { id: 0, key: *new_key().as_bytes(), name: "x".into() }).await;
    assert!(refused.contains("only on this machine"), "{refused}");
    // Exec and files: allowed to a paired device, refused to a member.
    let exec = ClientMsg::Exec { id: 0, argv: vec!["true".into()], cwd: None, env: vec![], stdin: None, timeout: None };
    from_laptop.send(exec.clone()).await;
    assert!(matches!(from_laptop.reply().await, ServerMsg::ExecStarted { .. }));
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", d.session_id("api").unwrap(), Role::Editor).await.unwrap();
    let mut kai = Client::remote(&d, "kai", &kai_key).await;
    assert!(kai.refused(exec).await.contains("only an owner of this machine"));
    let read = ClientMsg::ReadFile { id: 0, path: "/etc/hostname".into() };
    assert!(kai.refused(read).await.contains("only an owner of this machine"));
}

#[tokio::test]
async fn trust_lists_who_may_connect_names_them_uniquely_and_renames_by_name_or_fingerprint() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let (one, two) = (new_key(), new_key());
    assert_eq!(alice.trust_add(&one, "studio").await.name, "studio");
    assert_eq!(alice.trust_add(&two, "studio").await.name, "studio-2", "a clash is suffixed");
    assert_eq!(alice.trust_add(&one, "other").await.name, "studio", "trusting again changes nothing");
    let trust = alice.trust().await;
    assert_eq!(trust.devices.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["studio", "studio-2"]);
    assert!(trust.devices.iter().all(|d| d.added == yori_proto::Added::Ssh));
    alice.done(ClientMsg::TrustName { id: 0, who: two.fingerprint().hex()[..8].into(), name: "desk".into() }).await;
    let refused = alice.refused(ClientMsg::TrustName { id: 0, who: "desk".into(), name: "studio".into() }).await;
    assert!(refused.contains("already called"), "{refused}");
    let refused = alice.refused(ClientMsg::TrustName { id: 0, who: "abc".into(), name: "x".into() }).await;
    assert!(refused.contains("at least 8 hex digits"), "{refused}");
    assert_eq!(alice.trust().await.devices[1].name, "desk");
    // Written down: a daemon started later trusts the same.
    let on_disk = std::fs::read_to_string(home.0.join("trust.json")).unwrap();
    assert!(on_disk.contains("\"desk\"") && on_disk.starts_with("{\n  \"format\": 1,"), "{on_disk}");
    // Not a key at all, and a weak one (of small order), are refused.
    let mut off_curve = [0u8; 32];
    off_curve[0] = 2;
    for bad in [off_curve, [0; 32]] {
        let refused = alice.refused(ClientMsg::TrustAdd { id: 0, key: bad, name: "x".into() }).await;
        assert!(refused.contains("isn't an Ed25519 public key"), "{refused}");
    }
}

#[tokio::test]
async fn an_editor_ends_what_they_started_from_another_connection_with_the_same_key_and_no_other_editor_can() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    alice.create(&home.folder("pair"), None).await;
    let pair = d.session_id("pair").unwrap();
    let (kai_key, ann_key) = (new_key(), new_key());
    d.trust_member(&kai_key, "kai", pair, Role::Editor).await.unwrap();
    d.trust_member(&ann_key, "ann", pair, Role::Editor).await.unwrap();
    let mut kai = Client::remote(&d, "kai", &kai_key).await;
    let started = kai.start("pair").await.unwrap();
    drop(kai);
    let mut ann = Client::remote(&d, "ann", &ann_key).await;
    let refused = ann.refused(ClientMsg::Kill { id: 0, terminal: started.clone() }).await;
    assert!(refused.contains("only the terminals they started"), "{refused}");
    let mut kai_again = Client::remote(&d, "kai", &kai_key).await;
    kai_again.done(ClientMsg::Kill { id: 0, terminal: started }).await;
}

#[tokio::test]
async fn who_started_a_terminal_is_kept_across_a_restart() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    alice.create(&home.folder("pair"), None).await;
    let pair = d.session_id("pair").unwrap();
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", pair, Role::Editor).await.unwrap();
    let started = Client::remote(&d, "kai", &kai_key).await.start("pair").await.unwrap();
    // A planned restart: the next daemon adopts the holders and reads the
    // sessions file, which says who started it.
    assert!(matches!(hand_over(&d, successor("identity"), false).await, ServerMsg::HandoverOk { .. }));
    d.handed_over().await;
    let next = daemon_in(&home.0).await;
    let mut kai = Client::remote(&next, "kai", &kai_key).await;
    kai.done(ClientMsg::Kill { id: 0, terminal: started }).await;
    let mut alice = Client::local(&next).await;
    alice.done(ClientMsg::Kill { id: 0, terminal: "pair/1".into() }).await;
}

#[tokio::test]
async fn a_member_may_run_at_most_16_terminals_they_started_in_a_session() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    alice.create(&home.folder("pair"), None).await;
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", d.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    let mut kai = Client::remote(&d, "kai", &kai_key).await;
    let mut started = Vec::new();
    for _ in 0..16 {
        started.push(kai.start("pair").await.unwrap());
    }
    let refused = kai.start("pair").await.unwrap_err();
    assert_eq!(refused, "you already run 16 terminals in pair");
    // Owners aren't capped by it, and one ending makes room.
    alice.start("pair").await.unwrap();
    kai.done(ClientMsg::Kill { id: 0, terminal: started[0].clone() }).await;
    let t = eventually(WAIT, async || kai.start("pair").await)
        .await
        .unwrap_or_else(|why| panic!("no room once one of the 16 had ended: {why}"));
    started.push(t);
    assert_eq!(started.len(), 17, "room once one of the 16 had ended");
}

#[tokio::test]
async fn removing_a_session_from_a_member_closes_its_channels_there_before_done_and_sends_nothing_after() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let pair = alice.create(&home.folder("pair"), None).await;
    let other = alice.create(&home.folder("other"), None).await;
    let (pair_id, other_id) = (d.session_id("pair").unwrap(), d.session_id("other").unwrap());
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", pair_id, Role::Editor).await.unwrap();
    d.trust_member(&kai_key, "kai", other_id, Role::Viewer).await.unwrap();
    let mut kai = Client::remote(&d, "kai", &kai_key).await;
    kai.list().await;
    kai.attach(&pair).await;
    alice.attach(&pair).await;
    // Kai attached first, so he drives: Alice, an owner, takes control.
    alice.done(ClientMsg::TakeControl { id: 0 }).await;
    alice.types("before\r").await;
    alice.sees("before").await;

    // What would end, asked first: nothing changes.
    let preview = alice.untrust("kai", Some("pair"), true).await;
    assert_eq!((preview.entirely, preview.disconnected), (false, 0));
    assert_eq!((preview.sessions.clone(), preview.watching.clone()), (vec!["pair".to_string()], vec![pair.clone()]));
    assert!(kai.list().await.iter().any(|s| s.name == "pair"), "a check changes nothing");
    // Kai watches a terminal of `other` too, which he keeps.
    kai.attach(&other).await;

    let done = alice.untrust("kai", Some("pair"), false).await;
    assert_eq!(done.sessions, ["pair"]);
    assert!(!done.entirely);
    // Alice is told only now; after it, typing in pair reaches Kai no more.
    alice.types("after-removal\r").await;
    alice.sees("after-removal").await;
    // Until his channel closed and he was told, then until it is quiet.
    let mut closed = Vec::new();
    let mut told = None;
    let mut seen = Vec::new();
    loop {
        let quiet = if closed.is_empty() || told.is_none() { WAIT } else { Duration::from_millis(300) };
        let Ok(Some((channel, msg))) = timeout(quiet, kai.next_on()).await else { break };
        match msg {
            ServerMsg::Closed => closed.push(channel),
            ServerMsg::Error { id: None, message } => told = Some(message),
            ServerMsg::Output(b) => seen.extend_from_slice(&b),
            _ => {}
        }
    }
    assert!(!String::from_utf8_lossy(&seen).contains("after-removal"), "nothing after the removal reached Kai");
    assert_eq!(closed.len(), 1, "only pair's channel closed: {closed:?}");
    assert_eq!(told.as_deref(), Some("your access to pair was removed"));
    let list = kai.list().await;
    assert_eq!(list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["other"]);
    let refused = kai.refused(ClientMsg::Attach { id: 0, terminal: pair.clone(), cols: 80, rows: 24 }).await;
    assert!(refused.contains("no "), "{refused}");
    // And Alice's listing of pair no longer has Kai.
    let listed = alice.list().await;
    let pair_listing = listed.iter().find(|s| s.name == "pair").unwrap();
    assert!(pair_listing.member(kai.id).is_none());
    assert!(listed.iter().find(|s| s.name == "other").unwrap().member(kai.id).is_some());
}

#[tokio::test]
async fn removing_a_key_closes_every_connection_with_it_saying_why_and_it_is_refused_after() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let pair = alice.create(&home.folder("pair"), None).await;
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", d.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    let mut one = Client::remote(&d, "kai", &kai_key).await;
    let mut two = Client::remote(&d, "kai", &kai_key).await;
    one.attach(&pair).await;
    let preview = alice.untrust(&kai_key.fingerprint().hex()[..8], None, true).await;
    assert_eq!((preview.entirely, preview.disconnected), (true, 2));
    let done = alice.untrust("kai", None, false).await;
    assert_eq!((done.entirely, done.disconnected, done.name.as_str()), (true, 2, "kai"));
    for c in [&mut one, &mut two] {
        let mut told = None;
        while let Some((_, msg)) = c.next_on().await {
            if let ServerMsg::LetInNoMore { why } = msg {
                told = Some(why);
            }
        }
        let expected = format!("this machine no longer trusts your key {}", kai_key.fingerprint().short());
        assert_eq!(told, Some(expected));
    }
    assert!(d.admit(&kai_key).is_err(), "its reconnection is refused");
    assert!(alice.trust().await.members.is_empty());
}

#[tokio::test]
async fn a_lowered_role_takes_effect_at_once_and_a_driver_stops_driving() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let pair = alice.create(&home.folder("pair"), None).await;
    let pair_id = d.session_id("pair").unwrap();
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", pair_id, Role::Editor).await.unwrap();
    let mut kai = Client::remote(&d, "kai", &kai_key).await;
    kai.attach(&pair).await;
    // Kai is first to attach, so he drives.
    let driving = loop {
        if let ServerMsg::Presence(p) = kai.next().await {
            break p.driver;
        }
    };
    assert_eq!(driving, Some(kai.id));
    d.trust_member(&kai_key, "kai", pair_id, Role::Viewer).await.unwrap();
    let now = loop {
        if let ServerMsg::Presence(p) = kai.next().await
            && p.member(kai.id).is_some_and(|m| m.role == Role::Viewer)
        {
            break p;
        }
    };
    assert_eq!(now.driver, None, "a viewer never drives");
    assert!(kai.refused(ClientMsg::TakeControl { id: 0 }).await.contains("viewer"));
}

/// The role `trust.json` gives `key` in session `id` now, as written.
fn written_role(home: &Path, key: &PublicKey, id: u64) -> Option<yori_net::trust::TrustRole> {
    let yori_net::trust::TrustLoad::Read(t) = yori_net::trust::load(home) else { return None };
    t.member(key)?.roles().find(|(session, _)| *session == id).map(|(_, role)| role)
}

#[tokio::test]
async fn member_role_lowers_a_driver_at_once_written_before_it_is_answered_and_raises_again() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let pair = alice.create(&home.folder("pair"), None).await;
    let pair_id = d.session_id("pair").unwrap();
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", pair_id, Role::Editor).await.unwrap();
    let mut kai = Client::remote(&d, "kai", &kai_key).await;
    let mut other = Client::remote(&d, "kai", &kai_key).await;
    kai.attach(&pair).await;
    other.attach(&pair).await;
    let driving = loop {
        if let ServerMsg::Presence(p) = kai.next().await
            && p.driver.is_some()
        {
            break p.driver;
        }
    };
    assert_eq!(driving, Some(kai.id), "first to attach while nobody drives");
    // Over the network, from a paired device: an Owner of the machine.
    let laptop = new_key();
    alice.trust_add(&laptop, "laptop").await;
    let mut from_laptop = Client::remote(&d, "matt", &laptop).await;
    let lower = ClientMsg::MemberRole { id: 0, who: "kai".into(), session: "pair".into(), role: Role::Viewer };
    from_laptop.done(lower.clone()).await;
    // Written before it was answered.
    assert_eq!(written_role(&home.0, &kai_key, pair_id), Some(yori_net::trust::TrustRole::Viewer));
    // Every connection of the key has it: the driver stopped, and each is
    // told (its connections take it one after the other, while none of
    // them may start driving).
    let ids = [kai.id, other.id];
    for c in [&mut kai, &mut other] {
        let now = loop {
            if let ServerMsg::Presence(p) = c.next().await
                && ids.iter().all(|id| p.member(*id).is_some_and(|m| m.role == Role::Viewer))
            {
                break p;
            }
        };
        assert_eq!(now.driver, None, "a viewer never drives");
    }
    assert!(kai.refused(ClientMsg::TakeControl { id: 0 }).await.contains("viewers can't drive"));
    // The same again changes nothing, and is answered.
    from_laptop.done(lower).await;
    // Raised again, by fingerprint: the first key now takes what nobody drives.
    let who = kai_key.fingerprint().hex()[..8].to_string();
    alice.done(ClientMsg::MemberRole { id: 0, who, session: format!("#{pair_id:016x}"), role: Role::Editor }).await;
    assert_eq!(written_role(&home.0, &kai_key, pair_id), Some(yori_net::trust::TrustRole::Editor));
    kai.done(ClientMsg::TakeControl { id: 0 }).await;
}

#[tokio::test]
async fn member_role_is_refused_to_a_member_for_an_owner_and_where_there_is_no_role_writing_nothing() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    alice.create(&home.folder("pair"), None).await;
    alice.create(&home.folder("busy"), None).await;
    let pair_id = d.session_id("pair").unwrap();
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", pair_id, Role::Viewer).await.unwrap();
    let laptop = new_key();
    alice.trust_add(&laptop, "laptop").await;
    let before = std::fs::read(home.0.join("trust.json")).unwrap();
    let ask = |who: &str, session: &str, role| ClientMsg::MemberRole {
        id: 0,
        who: who.into(),
        session: session.into(),
        role,
    };
    // A member, even about themselves: the daemon decides, never the client.
    let mut kai = Client::remote(&d, "kai", &kai_key).await;
    let refused = kai.refused(ask("kai", "pair", Role::Editor)).await;
    assert!(refused.contains("only an owner of this machine"), "{refused}");
    let refused = alice.refused(ask("kai", "pair", Role::Owner)).await;
    assert!(refused.contains("a member is a viewer or an editor"), "{refused}");
    let refused = alice.refused(ask("kai", "busy", Role::Editor)).await;
    assert_eq!(refused, "kai has no role in busy");
    let refused = alice.refused(ask("laptop", "pair", Role::Viewer)).await;
    assert!(refused.contains("laptop is an owner of this machine"), "{refused}");
    let refused = alice.refused(ask("nobody", "pair", Role::Viewer)).await;
    assert!(refused.contains("no device or member is called"), "{refused}");
    let refused = alice.refused(ask("kai", "nosuch", Role::Viewer)).await;
    assert!(refused.contains("no session called"), "{refused}");
    assert_eq!(std::fs::read(home.0.join("trust.json")).unwrap(), before, "nothing was written");
    assert_eq!(written_role(&home.0, &kai_key, pair_id), Some(yori_net::trust::TrustRole::Viewer));
}

#[tokio::test]
async fn a_member_is_told_only_its_own_numbering_and_member_ids_count_nothing() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    alice.create(&home.folder("pair"), None).await;
    alice.create(&home.folder("busy"), None).await;
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", d.session_id("pair").unwrap(), Role::Viewer).await.unwrap();
    let mut kai = Client::remote(&d, "kai", &kai_key).await;
    kai.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
    let ServerMsg::Snapshot { seq, .. } = kai.reply().await else { panic!("expected a snapshot") };
    assert_eq!(seq, 0, "a member's numbering starts afresh");
    // A lot happens in a session Kai can't see, then one change in his.
    for _ in 0..5 {
        alice.start("busy").await.unwrap();
    }
    alice.start("pair").await.unwrap();
    let mut seqs = Vec::new();
    while seqs.is_empty() || seqs.len() < 2 {
        if let ServerMsg::Event { seq, .. } = kai.next().await {
            seqs.push(seq);
        }
        if seqs.len() == 1 {
            // A terminal started is one change, maybe two (listed, then its folder).
            if let Ok(Some((_, ServerMsg::Event { seq, .. }))) =
                timeout(Duration::from_millis(200), kai.next_on()).await
            {
                seqs.push(seq);
            }
            break;
        }
    }
    assert_eq!(seqs[0], 1, "no gap for the busy session's changes: {seqs:?}");
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
    // Member ids are random: three connections in a row aren't counted.
    let ids = [Client::local(&d).await.id, Client::local(&d).await.id, Client::local(&d).await.id];
    assert!(!(ids[1] == ids[0] + 1 && ids[2] == ids[1] + 1), "{ids:?}");
}

#[tokio::test]
async fn the_settings_are_read_and_what_was_ignored_is_in_net() {
    let home = Scratch::new();
    std::fs::write(
        home.0.join("config.toml"),
        "name = \"studio\"\nkeep_by_default = true\ncolour = 1\n[network]\nidle_timeout = 1000\n",
    )
    .unwrap();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    assert_eq!(alice.key(false).await.name, "studio");
    let net = alice.net().await;
    assert!(net.problems.iter().any(|p| p == "config.toml: `colour` isn't a setting; ignored"), "{:?}", net.problems);
    assert!(net.problems.iter().any(|p| p.contains("network.idle_timeout")), "{:?}", net.problems);
    assert!(net.listening.is_empty());
    assert!(net.not_listening.as_deref().unwrap().contains("nothing to let in"), "{net:?}");
    // keep_by_default: kept unless asked not to be.
    let kept = alice.create(&home.folder("api"), None).await;
    let not = alice.create(&home.folder("scratch"), Some(false)).await;
    let list = alice.list().await;
    let keep = |address: &str| {
        let (s, t) = address.split_once('/').unwrap();
        list.iter().find(|x| x.name == s).unwrap().terminals.iter().find(|x| x.number.to_string() == t).unwrap().keep
    };
    assert!(keep(&kept) && !keep(&not));
}

#[tokio::test]
async fn net_says_why_it_doesnt_listen_and_lists_network_connections() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let laptop = new_key();
    alice.trust_add(&laptop, "laptop").await;
    let from_laptop = Client::remote(&d, "matt", &laptop).await;
    let net = alice.net().await;
    assert_eq!(net.connections.len(), 1, "the local socket isn't a network connection: {net:?}");
    let c = &net.connections[0];
    assert_eq!(
        (c.member, c.name.as_str(), c.fingerprint, c.owner),
        (from_laptop.id, "laptop", laptop.fingerprint(), true)
    );
    assert!(net.not_listening.is_some(), "this build has no network transport yet");
    // A member can't see it.
    let kai_key = new_key();
    alice.create(&home.folder("pair"), None).await;
    d.trust_member(&kai_key, "kai", d.session_id("pair").unwrap(), Role::Viewer).await.unwrap();
    let mut kai = Client::remote(&d, "kai", &kai_key).await;
    assert!(kai.refused(ClientMsg::Net { id: 0 }).await.contains("only an owner of this machine"));
    let trusted = alice.trust().await;
    assert!(trusted.devices[0].last_seen.is_some(), "a device's last connection is noted");
}

#[tokio::test]
async fn a_damaged_key_leaves_networking_off_and_the_local_socket_working() {
    let home = Scratch::new();
    std::fs::write(home.0.join("device.key"), "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n")
        .unwrap();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let refused = alice.refused(ClientMsg::Key { id: 0, new: false }).await;
    assert!(refused.contains("device.key can't be used"), "{refused}");
    let net = alice.net().await;
    assert!(net.problems.iter().any(|p| p.contains("yori key --new")), "{net:?}");
    let laptop = new_key();
    alice.trust_add(&laptop, "laptop").await;
    let refused = d.admit(&laptop).unwrap_err().to_string();
    assert!(refused.contains("lets nobody in over the network now"), "fail closed: {refused}");
    // The local socket works as before.
    alice.create(&home.folder("api"), None).await;
    let new = alice.key(true).await;
    assert_eq!(alice.key(false).await, new);
    assert!(alice.net().await.problems.is_empty());
}

#[tokio::test]
async fn the_log_never_holds_the_private_key() {
    let home = Scratch::new();
    let logged = Arc::new(std::sync::Mutex::new(String::new()));
    let mut config = Config::new(Some(home.0.clone()), None, version::info("identity"), Launch::InProcess, Vec::new());
    let sink = logged.clone();
    config.log = yori_daemon::Log::to(move |m| {
        let mut l = sink.lock().unwrap();
        l.push_str(m);
        l.push('\n');
    });
    let d = Daemon::start(config).await.unwrap();
    let mut alice = Client::local(&d).await;
    alice.key(true).await;
    alice.refused(ClientMsg::TrustAdd { id: 0, key: [0; 32], name: "x".into() }).await;
    let _ = d.admit(&new_key());
    let pem = std::fs::read_to_string(home.0.join("device.key")).unwrap();
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    // What it logs, and what `yori daemon` logs once it listens.
    let said = d.limits_said().await.join("\n");
    let logged = format!("{}\n{said}", logged.lock().unwrap());
    assert!(logged.contains("this machine is") && logged.contains("has a new key"), "{logged}");
    assert!(!logged.contains(&body) && !logged.contains("PRIVATE KEY"), "{logged}");
}

#[tokio::test]
async fn a_member_leaving_for_good_gives_up_only_its_own_role_and_an_owner_has_none_to_give_up() {
    // Leave gives up access. The daemon
    // decides, by the asking connection's own key.
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let pair = alice.create(&home.folder("pair"), None).await;
    alice.create(&home.folder("other"), None).await;
    let (pair_id, other_id) = (d.session_id("pair").unwrap(), d.session_id("other").unwrap());
    let (kai_key, sam_key) = (new_key(), new_key());
    d.trust_member(&kai_key, "kai", pair_id, Role::Editor).await.unwrap();
    d.trust_member(&kai_key, "kai", other_id, Role::Viewer).await.unwrap();
    d.trust_member(&sam_key, "sam", pair_id, Role::Viewer).await.unwrap();
    let mut kai = Client::remote(&d, "kai", &kai_key).await;
    let mut kai_too = Client::remote(&d, "kai", &kai_key).await;
    kai_too.attach(&pair).await;

    // An owner of the machine has no role to give up; a session the key
    // has no role in is refused.
    let owner = alice.refused(ClientMsg::LeaveForGood { id: 0, session: "pair".into() }).await;
    assert!(owner.contains("no access to give up"), "{owner}");
    let mut sam = Client::remote(&d, "sam", &sam_key).await;
    let none = sam.refused(ClientMsg::LeaveForGood { id: 0, session: "other".into() }).await;
    assert!(none.contains("no role in other"), "{none}");

    // Kai leaves pair for good: his role there goes, his other session
    // and Sam's role stay; his other connection is detached from pair.
    kai.done(ClientMsg::LeaveForGood { id: 0, session: "pair".into() }).await;
    let trust = alice.trust().await;
    let kai_entry = trust.members.iter().find(|m| m.name == "kai").expect("kai keeps his other session");
    assert_eq!(kai_entry.sessions.iter().map(|s| s.session).collect::<Vec<_>>(), [other_id]);
    let sam_entry = trust.members.iter().find(|m| m.name == "sam").expect("sam is untouched");
    assert_eq!(sam_entry.sessions.iter().map(|s| s.session).collect::<Vec<_>>(), [pair_id]);
    let told = loop {
        match kai_too.next_on().await {
            Some((_, ServerMsg::Error { id: None, message })) => break message,
            Some(_) => {}
            None => panic!("kai's other connection closed before it was told"),
        }
    };
    assert_eq!(told, "your access to pair was removed");
    // The connection that asked stays open, without pair.
    assert_eq!(kai.list().await.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["other"]);
    let again = kai.refused(ClientMsg::Attach { id: 0, terminal: pair.clone(), cols: 80, rows: 24 }).await;
    assert!(again.contains("no "), "{again}");
    // Coming back needs a new invite: a new connection with his key sees
    // only the session he kept.
    let mut kai_later = Client::remote(&d, "kai", &kai_key).await;
    assert_eq!(kai_later.list().await.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["other"]);
}

#[tokio::test]
async fn a_member_that_never_reads_leaving_for_good_holds_up_no_other_change_to_trust() {
    // The re-review's case: a member fills what is waiting for it, then
    // leaves for good without reading. Its answer waits at most a bounded
    // while, never holding the trust store's lock, so an owner's change to
    // trust still goes through.
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let mut bob = Client::local(&d).await;
    let pair = alice.create(&home.folder("pair"), None).await;
    let pair_id = d.session_id("pair").unwrap();
    let (kai_key, sam_key) = (new_key(), new_key());
    d.trust_member(&kai_key, "kai", pair_id, Role::Viewer).await.unwrap();
    d.trust_member(&sam_key, "sam", pair_id, Role::Viewer).await.unwrap();
    // Kai's pipe holds a few hundred bytes, and he never reads after attaching.
    let mut kai = Client::unwelcomed_through(&d, Some(d.admit(&kai_key).unwrap()), 256);
    assert!(matches!(kai.hello("kai").await, Some(Greeting::Welcome(_))));
    kai.attach(&pair).await;
    alice.attach(&pair).await;
    // Output in many pieces, more than Kai's queue holds; Alice reads hers.
    // Five lines at a time, each five once the last five's echo has come
    // back to her, so they come in hundreds of pieces.
    for i in 0..1200 {
        alice.types(&format!("line-{i}\r")).await;
        if i % 5 == 4 {
            alice.sees(&format!("line-{i}\r")).await;
        }
    }
    kai.send(ClientMsg::LeaveForGood { id: 7, session: "pair".into() }).await;
    // His leave is under way once his role is gone from trust.
    eventually(WAIT, async || holds(!alice.trust().await.members.iter().any(|m| m.name == "kai")))
        .await
        .expect("kai's leave never changed trust");
    // Bob, an owner, removes Sam meanwhile: answered, not held up for ever.
    let removed = timeout(Duration::from_secs(15), bob.untrust("sam", None, false)).await;
    assert!(removed.is_ok(), "an owner's change to trust was held up by a member that doesn't read");
    assert!(!alice.trust().await.members.iter().any(|m| m.name == "sam"));
}

/// A member still let in elsewhere whose removal from one session can't be
/// handed to it (it doesn't read, and what it is owed fills its queue) is
/// ended with nothing said of being let in no more (#231): it is let in
/// still, so its client dials again and is let in, to the session it kept,
/// never told it was refused.
#[tokio::test]
async fn a_member_still_let_in_that_cant_take_its_removal_from_a_session_is_ended_never_told_it_is_let_in_no_more() {
    let home = Scratch::new();
    let d = daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let pair = alice.create(&home.folder("pair"), None).await;
    alice.create(&home.folder("other"), None).await;
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", d.session_id("pair").unwrap(), Role::Viewer).await.unwrap();
    d.trust_member(&kai_key, "kai", d.session_id("other").unwrap(), Role::Viewer).await.unwrap();
    // Kai's pipe holds a few hundred bytes, and he never reads after attaching.
    let mut kai = Client::unwelcomed_through(&d, Some(d.admit(&kai_key).unwrap()), 256);
    assert!(matches!(kai.hello("kai").await, Some(Greeting::Welcome(_))));
    // He watches the chats of both sessions.
    let mut watches = Vec::new();
    for (id, session) in [(9, "other"), (10, "pair")] {
        kai.send(ClientMsg::ChatWatch { id, session: session.into() }).await;
        watches.push(loop {
            if let Some((channel, ServerMsg::ChatWatching { .. })) = kai.next_on().await {
                break channel;
            }
        });
    }
    let (watch, pairs) = (watches[0], watches[1]);
    kai.attach(&pair).await;
    alice.attach(&pair).await;
    // Output in many pieces, more than Kai's queue holds; Alice reads hers.
    for i in 0..1200 {
        alice.types(&format!("line-{i}\r")).await;
        if i % 5 == 4 {
            alice.sees(&format!("line-{i}\r")).await;
        }
    }
    // Kai's connection is held as it is ended; from then on he reads
    // everything he is sent, writing nothing (it reads nothing more).
    let pause = d.pause_before_cut_off();
    let removing = tokio::spawn({
        let d = d.clone();
        async move { Client::local(&d).await.untrust("kai", Some("pair"), false).await }
    });
    timeout(WAIT, pause.reached.notified()).await.expect("kai's connection was never ended");
    let reading = tokio::spawn(async move {
        let mut told = Vec::new();
        while let Ok(Some(told_on)) = proto::recv_on::<_, ServerMsg>(&mut kai.rd).await {
            told.push(told_on);
        }
        told
    });
    pause.go.notify_one();
    let told = timeout(WAIT, reading).await.expect("kai's connection never ended").unwrap();
    let said: Vec<&(u16, ServerMsg)> = told.iter().filter(|(_, m)| !matches!(m, ServerMsg::Output(_))).collect();
    let cut_off = said.iter().any(|(_, m)| matches!(m, ServerMsg::LetInNoMore { .. }));
    assert!(!cut_off, "told it is let in no more, though it is: {said:?}");
    // The chat of the session he keeps is his still: its watch is closed,
    // as a connection's end closes it, never ended for want of a role.
    let on_watch: Vec<&ServerMsg> = said.iter().filter(|(c, _)| *c == watch).map(|(_, m)| m).collect();
    assert!(matches!(on_watch.as_slice(), [.., ServerMsg::Closed]), "{on_watch:?}");
    let ended = on_watch.iter().any(|m| matches!(m, ServerMsg::ChatEnded(_)));
    assert!(!ended, "the chat of a session he keeps ended: {on_watch:?}");
    // The chat of the session taken from him says so.
    let on_pairs: Vec<&ServerMsg> = said.iter().filter(|(c, _)| *c == pairs).map(|(_, m)| m).collect();
    let no_role = on_pairs.iter().any(|m| matches!(m, ServerMsg::ChatEnded(proto::ChatEnd::NoRole)));
    assert!(no_role, "the chat of the session taken never said so: {on_pairs:?}");
    timeout(WAIT, removing).await.unwrap().unwrap();
    // Let in still: connecting again, it is welcomed, to the session it kept.
    let mut again = Client::remote(&d, "kai", &kai_key).await;
    assert_eq!(again.list().await.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["other"]);
}

/// A member ended while still let in, its key then removed entirely
/// before its connection's end has told it anything, is cut off as any
/// connection is: its last message says it is let in no more (#231).
#[tokio::test]
async fn a_member_removed_entirely_as_it_is_ended_still_let_in_is_told_it_is_let_in_no_more() {
    let home = Scratch::new();
    let (d, logged) = logging_daemon_in(&home.0).await;
    let mut alice = Client::local(&d).await;
    let pair = alice.create(&home.folder("pair"), None).await;
    alice.create(&home.folder("other"), None).await;
    let kai_key = new_key();
    d.trust_member(&kai_key, "kai", d.session_id("pair").unwrap(), Role::Viewer).await.unwrap();
    d.trust_member(&kai_key, "kai", d.session_id("other").unwrap(), Role::Viewer).await.unwrap();
    // Kai's pipe holds a few hundred bytes, and he never reads after attaching.
    let mut kai = Client::unwelcomed_through(&d, Some(d.admit(&kai_key).unwrap()), 256);
    assert!(matches!(kai.hello("kai").await, Some(Greeting::Welcome(_))));
    kai.attach(&pair).await;
    alice.attach(&pair).await;
    for i in 0..1200 {
        alice.types(&format!("line-{i}\r")).await;
        if i % 5 == 4 {
            alice.sees(&format!("line-{i}\r")).await;
        }
    }
    // Ended still let in, as pair is taken from him: held there.
    let pause = d.pause_before_cut_off();
    let ending = tokio::spawn({
        let d = d.clone();
        async move { Client::local(&d).await.untrust("kai", Some("pair"), false).await }
    });
    timeout(WAIT, pause.reached.notified()).await.expect("kai's connection was never ended");
    // Removed entirely meanwhile: his connection is hung up on as cut off
    // as this is logged.
    let removing = tokio::spawn({
        let d = d.clone();
        async move { Client::local(&d).await.untrust("kai", None, false).await }
    });
    eventually(WAIT, async || holds(logged.lock().unwrap().iter().any(|l| l.contains("is no longer trusted"))))
        .await
        .expect("kai was never removed entirely");
    let reading = tokio::spawn(async move {
        let mut told = Vec::new();
        while let Ok(Some((_, msg))) = proto::recv_on::<_, ServerMsg>(&mut kai.rd).await {
            told.push(msg);
        }
        told
    });
    pause.go.notify_one();
    let told = timeout(WAIT, reading).await.expect("kai's connection never ended").unwrap();
    assert!(matches!(told.last(), Some(ServerMsg::LetInNoMore { .. })), "{:?}", told.last());
    timeout(WAIT, ending).await.unwrap().unwrap();
    timeout(WAIT, removing).await.unwrap().unwrap();
}
