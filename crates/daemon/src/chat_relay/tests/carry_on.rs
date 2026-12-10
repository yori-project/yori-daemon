//! A daemon that carries on after a handover that failed: what its chat relay
//! couldn't do while sealed is done now, a device key changed meanwhile among
//! it, and what it can't do is said.

use crate::chat_relay::{WallClock, store};
use crate::log::Log;
use crate::worktrees::scratch::Scratch;
use crate::{Config, Daemon, Launch, version};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_chat::store::{InMemoryKeyPackageStorage, MemoryCounters, MemoryGroups};
use yori_chat::{Chat, ChatId, ChatKey, Home, MemoryStores, RelayIdentity};
use yori_net::DeviceKey;
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, ServerMsg};

const WAIT: Duration = Duration::from_secs(10);

type TestHome = Home<MemoryGroups, InMemoryKeyPackageStorage, MemoryCounters>;
pub(super) type TestChat = Chat<MemoryGroups, InMemoryKeyPackageStorage, MemoryCounters>;

/// One connection to a daemon, on its own socket.
pub(super) type Link = (proto::Reader<ReadHalf<DuplexStream>>, proto::Writer<WriteHalf<DuplexStream>>);

#[tokio::test(flavor = "multi_thread")]
async fn a_device_key_changed_while_sealed_is_taken_as_the_daemon_carries_on_its_old_chats_gone() {
    let home = Scratch::new();
    let (d, _) = started(&home).await;
    let session = start_session(&home, &d).await;
    let own = d.identity.device_key().unwrap();
    open_as(&d, session, &own);
    let folder = store::dir(home.path()).join(format!("{session:016x}"));
    assert!(folder.exists(), "the chat is kept");

    // Handing over: the key changes, and the relay, sealed, writes nothing.
    d.chat_relays.seal();
    let identity = d.identity.clone();
    let key = tokio::task::spawn_blocking(move || identity.new_key()).await.unwrap().unwrap();
    d.chat_rebound(&key).await;
    assert!(folder.exists(), "a sealed relay wrote");

    // The handover failed: the new key is taken, and the chat that named
    // the old one goes.
    d.carry_on_relaying_chats().await;
    assert!(!folder.exists(), "the chat that named the old key is kept still");
    let new = d.identity.device_key().unwrap().public();
    let status = d.chat_relays.look(session, own.public().as_bytes(), 0).unwrap().expect("its session lives").status;
    let relay = RelayIdentity::from_bytes(status.relay().expect("a relay")).unwrap();
    assert_eq!(relay.device(), &new, "relayed as the old key");
    assert_eq!(status.open(), None, "the chat that named the old key is had still");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_carrying_on_without_its_device_key_says_so() {
    let home = Scratch::new();
    std::fs::write(yori_net::key::key_file(home.path()), b"no key").unwrap();
    let (d, logged) = started(&home).await;
    d.carry_on_relaying_chats().await;
    let logged = logged.lock().unwrap().join("\n");
    assert!(logged.contains("as it carries on"), "{logged}");
}

/// An in-process daemon in `home`, and what it says in its log.
pub(super) async fn started(home: &Scratch) -> (Arc<Daemon>, Arc<Mutex<Vec<String>>>) {
    let logged: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut config =
        Config::new(Some(home.path().to_path_buf()), None, version::info("carry-on"), Launch::InProcess, Vec::new());
    config.any_port = true;
    let lines = logged.clone();
    config.log = Log::to(move |line| lines.lock().unwrap().push(line.to_string()));
    (Daemon::start(config).await.unwrap(), logged)
}

/// A connection on the machine's own socket, welcomed.
pub(super) async fn connect(d: &Arc<Daemon>) -> Link {
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    drop(tokio::spawn(d.clone().serve(r, w, crate::Grant::Machine)));
    let (r, w) = tokio::io::split(ours);
    let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
    let hello = Hello { version: proto::PROTOCOL_VERSION, name: "a test's".into() };
    proto::send_hello(&mut wr, &hello).await.unwrap();
    assert!(matches!(proto::recv_greeting(&mut rd).await.unwrap(), Some(Greeting::Welcome(_))));
    (rd, wr)
}

/// A session running `cat`, started on the machine's own socket: its id.
pub(super) async fn start_session(home: &Scratch, d: &Arc<Daemon>) -> u64 {
    let (mut rd, mut wr) = connect(d).await;
    let folder = home.path().join("api");
    std::fs::create_dir_all(&folder).unwrap();
    let (cwd, command) = (Some(folder.display().to_string()), Some(vec!["cat".to_string()]));
    let create =
        ClientMsg::Create { id: 1, name: None, command, cwd, cols: 80, rows: 24, keep: None, conversation: None };
    proto::send_on(&mut wr, 0, &create).await.unwrap();
    loop {
        let got = timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut rd)).await.unwrap().unwrap();
        match got {
            Some((_, ServerMsg::Created { .. })) => break,
            Some((_, msg)) if msg.id() == Some(1) => panic!("not created: {msg:?}"),
            Some(_) => {}
            None => panic!("the daemon hung up"),
        }
    }
    d.session_id("api").unwrap()
}

/// `session`'s chat opened by the machine's own device, `own`: its side.
pub(super) fn open_as(d: &Daemon, session: u64, own: &DeviceKey) -> TestChat {
    let device = *own.public().as_bytes();
    let status = d.chat_relays.look(session, &device, 0).unwrap().expect("its session lives").status;
    let chat_key = ChatKey::generate().unwrap();
    let bound = chat_key.bind(own);
    let home: TestHome = Home::new(chat_key, bound, MemoryStores::default(), Arc::new(WallClock)).unwrap();
    let relay = RelayIdentity::from_bytes(status.relay().expect("a relay")).unwrap();
    let id = yori_proto::chat_id::chat_id(&super::room::next_of(&status), &[7; 16]);
    let chat = home.create(&relay, &ChatId::from_bytes(id.to_vec())).unwrap();
    assert_eq!(d.chat_relays.open(session, device, &chat.public_state().unwrap()).unwrap(), Ok(()));
    chat
}
