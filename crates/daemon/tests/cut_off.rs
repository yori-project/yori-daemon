//! A connection the machine cuts off (its key let in here no more) is told
//! why, and the machine goes on listening until it has been: its last message,
//! `LetInNoMore`, reaches it however the network fares, the closing packet only
//! saying it again; a connection ended while its key is still let in is told
//! nothing of the kind, so its client dials again. Every socket is on
//! 127.0.0.1, every home a scratch one.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Admission, Config, Daemon, Grant, Launch, Log, version};
use yori_net::DeviceKey;
use yori_net::quic::{Connection, Dialer, Ended, RecvStream, SendStream, Timers};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, Role, ServerMsg};

use crate::support::eventually;

const WAIT: Duration = Duration::from_secs(30);

/// A private scratch home `/tmp/yori-XXXXXX`, listening on loopback only,
/// deleted on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\n").unwrap();
        Scratch(home)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A daemon with its home in `home`, listening on the network as `yori
/// daemon` does, for as long as the second is kept; and what it logs.
async fn daemon_in(home: &Path) -> (Arc<Daemon>, yori_daemon::network::OnTheNetwork, Logged) {
    let logged = Logged::default();
    let mut config = Config::new(Some(home.into()), None, version::info("cut-off"), Launch::InProcess, Vec::new());
    config.any_port = true;
    let into = logged.clone();
    config.log = Log::to(move |m| into.0.lock().unwrap().push(m.to_string()));
    let daemon = Daemon::start(config).await.unwrap();
    let on = daemon.listen_on_the_network();
    (daemon, on, logged)
}

/// What a daemon logged.
#[derive(Clone, Default)]
struct Logged(Arc<std::sync::Mutex<Vec<String>>>);

impl Logged {
    /// Wait until a line holding `text` is logged.
    async fn until(&self, text: &str) {
        eventually(WAIT, async || {
            let logged = self.0.lock().unwrap().join("\n");
            if logged.contains(text) { Ok(()) } else { Err(logged) }
        })
        .await
        .unwrap_or_else(|logged| panic!("never logged {text:?}: {logged}"));
    }
}

/// One connection's client end, said hello on: everything it is sent read
/// in this version's shape.
struct Client<R, W> {
    rd: proto::Reader<R>,
    wr: proto::Writer<W>,
    next: u64,
}

type Piped = Client<ReadHalf<DuplexStream>, WriteHalf<DuplexStream>>;

impl Piped {
    /// This machine's own socket.
    async fn local(daemon: &Arc<Daemon>) -> Piped {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(daemon.clone().serve(r, w, Grant::Machine)));
        Piped::greeted(ours).await
    }

    /// A connection the way `admission` lets it in, through a pipe of
    /// `buffer` bytes, not yet said hello.
    fn admitted(daemon: &Arc<Daemon>, admission: Admission, buffer: usize) -> Piped {
        let (ours, theirs) = tokio::io::duplex(buffer);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(daemon.clone().serve_admitted(r, w, admission)));
        let (r, w) = tokio::io::split(ours);
        Client { rd: proto::reader(r), wr: proto::writer(w), next: 0 }
    }

    async fn greeted(ours: DuplexStream) -> Piped {
        let (r, w) = tokio::io::split(ours);
        let mut c = Client { rd: proto::reader(r), wr: proto::writer(w), next: 0 };
        assert!(matches!(c.hello().await, Some(Greeting::Welcome(_))));
        c
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Client<R, W> {
    /// Say hello: what the daemon greets it with.
    async fn hello(&mut self) -> Option<Greeting> {
        proto::send_hello(&mut self.wr, &Hello { version: PROTOCOL_VERSION, name: "kai".into() }).await.unwrap();
        timeout(WAIT, proto::recv_greeting(&mut self.rd)).await.unwrap().unwrap()
    }

    /// Ask on channel 0: the answer (an error too), what came before it
    /// passed over.
    async fn ask(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        self.next += 1;
        let id = self.next;
        proto::send_on(&mut self.wr, 0, &msg(id)).await.unwrap();
        loop {
            let (_, m) = timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut self.rd)).await.unwrap().unwrap().unwrap();
            if m.id() == Some(id) {
                return m;
            }
        }
    }

    /// Everything it is sent from now until its connection ends.
    async fn told_to_the_end(mut self) -> Vec<ServerMsg> {
        let mut told = Vec::new();
        while let Ok(Some((_, msg))) = proto::recv_on::<_, ServerMsg>(&mut self.rd).await {
            told.push(msg);
        }
        told
    }

    /// Where the daemon listens on the network now.
    async fn listening(&mut self) -> Vec<String> {
        match self.ask(|id| ClientMsg::Net { id }).await {
            ServerMsg::Net { net, .. } => net.listening,
            other => panic!("{other:?}"),
        }
    }

    /// A session called `name`, after a fresh folder in `home`, with one
    /// `cat` in it.
    async fn session(&mut self, home: &Path, name: &str) {
        let folder = home.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let cwd = Some(folder.to_string_lossy().into_owned());
        let command = Some(vec!["cat".to_string()]);
        let made = self.ask(|id| ClientMsg::Create {
            id,
            name: None,
            command,
            cwd,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        });
        assert!(matches!(made.await, ServerMsg::Created { .. }));
    }

    async fn untrust(&mut self, who: &str, session: Option<&str>) {
        let session = session.map(str::to_string);
        let answer = self.ask(|id| ClientMsg::Untrust { id, who: who.into(), session, check: false }).await;
        assert!(matches!(answer, ServerMsg::Untrusted { .. }), "{answer:?}");
    }
}

/// `key` dialing the daemon `alice` is connected to, at `at`, said hello
/// on: its connection, and its client end.
async fn dial(alice: &mut Piped, key: &DeviceKey, at: SocketAddr) -> (Connection, Client<RecvStream, SendStream>) {
    let (conn, mut client) = dial_unwelcomed(alice, key, at).await;
    assert!(matches!(client.hello().await, Some(Greeting::Welcome(_))));
    (conn, client)
}

/// As [`dial`], its hello not yet said.
async fn dial_unwelcomed(
    alice: &mut Piped,
    key: &DeviceKey,
    at: SocketAddr,
) -> (Connection, Client<RecvStream, SendStream>) {
    dial_unwelcomed_with(alice, key, at, Timers::default()).await
}

/// As [`dial_unwelcomed`], on `timers`.
async fn dial_unwelcomed_with(
    alice: &mut Piped,
    key: &DeviceKey,
    at: SocketAddr,
    timers: Timers,
) -> (Connection, Client<RecvStream, SendStream>) {
    let server = match alice.ask(|id| ClientMsg::Key { id, new: false }).await {
        ServerMsg::Key { key, .. } => yori_net::PublicKey::from_bytes(key.key).unwrap(),
        other => panic!("{other:?}"),
    };
    let dialer = Dialer::new(key.clone(), timers);
    let expect = yori_net::tls::Expect::Key(server);
    let conn = dialer.dial("studio", &[at.to_string()], expect, yori_net::quic::ALPN).await.unwrap();
    let (send, recv) = conn.open_stream().await.unwrap();
    (conn, Client { rd: proto::reader(recv), wr: proto::writer(send), next: 0 })
}

/// A relay on loopback in front of the daemon: every datagram passes both
/// ways, but while it [`Lossy::loses`], everything the daemon sends is
/// lost, as a member's network loses it (Wi-Fi, a window full).
pub(crate) struct Lossy {
    pub(crate) at: SocketAddr,
    losing: Arc<AtomicBool>,
    lost: Arc<AtomicUsize>,
    tasks: [tokio::task::JoinHandle<()>; 2],
}

impl Drop for Lossy {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

impl Lossy {
    pub(crate) async fn to(daemon: SocketAddr) -> Lossy {
        Lossy::delaying(daemon, Duration::ZERO).await
    }

    /// As [`Lossy::to`], each of the daemon's datagrams that passes taking
    /// `delay` to arrive, as across a long network.
    pub(crate) async fn delaying(daemon: SocketAddr, delay: Duration) -> Lossy {
        use tokio::net::UdpSocket;
        let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let back = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        back.connect(daemon).await.unwrap();
        let at = front.local_addr().unwrap();
        let (losing, lost) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
        let member = Arc::new(std::sync::Mutex::new(None::<SocketAddr>));
        let up = tokio::spawn({
            let (front, back, member) = (front.clone(), back.clone(), member.clone());
            async move {
                let mut buf = vec![0u8; 65536];
                while let Ok((n, from)) = front.recv_from(&mut buf).await {
                    *member.lock().unwrap() = Some(from);
                    let _ = back.send(&buf[..n]).await;
                }
            }
        });
        let down = tokio::spawn({
            let (losing, lost) = (losing.clone(), lost.clone());
            async move {
                let mut buf = vec![0u8; 65536];
                while let Ok(n) = back.recv(&mut buf).await {
                    let to = *member.lock().unwrap();
                    match (losing.load(Ordering::Relaxed), to) {
                        (true, _) => drop(lost.fetch_add(1, Ordering::Relaxed)),
                        (false, Some(to)) if delay.is_zero() => drop(front.send_to(&buf[..n], to).await),
                        (false, Some(to)) => {
                            let (front, datagram) = (front.clone(), buf[..n].to_vec());
                            drop(tokio::spawn(async move {
                                tokio::time::sleep(delay).await;
                                let _ = front.send_to(&datagram, to).await;
                            }));
                        }
                        (false, None) => {}
                    }
                }
            }
        });
        Lossy { at, losing, lost, tasks: [up, down] }
    }

    /// From now on, lose everything the daemon sends (or, `false`, stop).
    pub(crate) fn loses(&self, losing: bool) {
        self.losing.store(losing, Ordering::Relaxed);
    }

    /// How many of the daemon's datagrams were lost.
    pub(crate) fn lost(&self) -> usize {
        self.lost.load(Ordering::Relaxed)
    }
}

/// Wait until the daemon listens nowhere: nobody is left to let in, and
/// every connection it cut off has been told.
async fn until_not_listening(alice: &mut Piped) {
    eventually(WAIT, async || {
        let listening = alice.listening().await;
        if listening.is_empty() { Ok(()) } else { Err(listening) }
    })
    .await
    .unwrap_or_else(|still| panic!("still listening, with nobody left to let in: {still:?}"));
}

/// An owner removing the very key it is connected with is cut off by its
/// own request, which ends with its connection, never answered: the
/// daemon still decides again whether to listen once it has been told,
/// and with nobody left to let in, it stops.
#[tokio::test]
async fn an_owner_removing_its_own_key_leaves_the_daemon_listening_only_until_it_is_told() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Piped::local(&daemon).await;
    let desk = DeviceKey::generate().unwrap();
    let trusted = alice.ask(|id| ClientMsg::TrustAdd { id, key: *desk.public().as_bytes(), name: "desk".into() });
    assert!(matches!(trusted.await, ServerMsg::Trusted { .. }));
    assert!(!alice.listening().await.is_empty(), "a device to let in");

    let mut own = Piped::admitted(&daemon, daemon.admit(&desk.public()).unwrap(), 1 << 20);
    assert!(matches!(own.hello().await, Some(Greeting::Welcome(_))));
    let untrust = ClientMsg::Untrust { id: 1, who: "desk".into(), session: None, check: false };
    proto::send_on(&mut own.wr, 0, &untrust).await.unwrap();
    let told = timeout(WAIT, own.told_to_the_end()).await.expect("its connection never ended");
    assert!(matches!(told.last(), Some(ServerMsg::LetInNoMore { .. })), "{told:?}");
    until_not_listening(&mut alice).await;
}

/// A member cut off while its network loses everything the machine sends
/// it is still told why once the network is back: its last message is delivered
/// as any message is, sent again until it arrives, and only then is the
/// connection closed, its closing packet saying why again. A close at once
/// would take the message with it, neither ever sent again, and its client
/// would dial into nothing.
#[tokio::test]
async fn a_member_cut_off_while_its_network_loses_what_the_machine_sends_is_told_why_once_it_is_back() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Piped::local(&daemon).await;
    alice.session(&home.0, "pair").await;
    let kai = DeviceKey::generate().unwrap();
    daemon.trust_member(&kai.public(), "kai", daemon.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    let relay = Lossy::to(alice.listening().await[0].parse().unwrap()).await;
    let (conn, mut kais) = dial(&mut alice, &kai, relay.at).await;

    // Kai is removed, and held before anything of the cut-off is sent:
    // from then on, what the machine sends Kai is lost.
    let pause = daemon.pause_before_cut_off();
    let removing = tokio::spawn({
        let daemon = daemon.clone();
        async move { Piped::local(&daemon).await.untrust("kai", None).await }
    });
    timeout(WAIT, pause.reached.notified()).await.expect("Kai was never cut off");
    relay.loses(true);
    pause.go.notify_one();
    // Kai's client goes on writing meanwhile, as a client does.
    proto::send_on(&mut kais.wr, 0, &ClientMsg::Net { id: 7 }).await.unwrap();
    let reading = tokio::spawn(kais.told_to_the_end());
    // The outage itself, the fault this test is about: past the served
    // connection's close wait, twice over, and well inside the idle timeout.
    tokio::time::sleep(proto::timers::get().served_close_wait * 2).await;
    relay.loses(false);

    let told = timeout(WAIT, reading).await.expect("Kai's connection never ended").unwrap();
    assert!(relay.lost() > 0, "nothing the machine sent was lost");
    let last = matches!(told.last(), Some(ServerMsg::LetInNoMore { why }) if why.contains("your key"));
    assert!(last, "never told it is let in no more, its last message lost: {told:?}");
    match timeout(WAIT, conn.closed()).await.unwrap() {
        Ended::Refused(why) => assert!(why.contains("your key"), "{why}"),
        other => panic!("closed without saying why: {other:?}"),
    }
    // The machine never said it stopped reading: a client told so ends its
    // connection a moment after its next write fails, maybe before its
    // last message is sent it again.
    let stopped = conn.path().stats().frame_rx.stop_sending;
    assert_eq!(stopped, 0, "told the machine stopped reading, while its last message was still on its way");
    timeout(WAIT, removing).await.unwrap().unwrap();
}

/// A member removed while its `Welcome` is about to be written is welcomed
/// all the same and then cut off as any connection is (#231): its last
/// message says why, so its client is told rather than seeing its
/// connection end with nothing said.
#[tokio::test]
async fn a_member_removed_as_it_is_welcomed_is_told_why_as_its_last_message() {
    let home = Scratch::new();
    let (daemon, _on, logged) = daemon_in(&home.0).await;
    let mut alice = Piped::local(&daemon).await;
    alice.session(&home.0, "pair").await;
    let kai = DeviceKey::generate().unwrap();
    daemon.trust_member(&kai.public(), "kai", daemon.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    let pause = daemon.pause_before_welcome();
    let mut kais = Piped::admitted(&daemon, daemon.admit(&kai.public()).unwrap(), 1 << 20);
    let greeting = tokio::spawn(async move { (kais.hello().await, kais) });
    timeout(WAIT, pause.reached.notified()).await.expect("Kai was never about to be welcomed");
    // Removed: its connection is hung up on in the same step as this is
    // logged, before the removal waits for anything.
    let removing = tokio::spawn({
        let daemon = daemon.clone();
        async move { Piped::local(&daemon).await.untrust("kai", None).await }
    });
    logged.until("is no longer trusted").await;
    pause.go.notify_one();

    let (greeted, kais) = timeout(WAIT, greeting).await.unwrap().unwrap();
    assert!(matches!(greeted, Some(Greeting::Welcome(_))), "{greeted:?}");
    let told = timeout(WAIT, kais.told_to_the_end()).await.expect("Kai's connection never ended");
    let last = matches!(told.last(), Some(ServerMsg::LetInNoMore { why }) if why.contains("your key"));
    assert!(last, "never told it is let in no more: {told:?}");
    timeout(WAIT, removing).await.unwrap().unwrap();
}

/// The same over the network: the owner's own connection, cut off by its
/// own removal, is told why as its last message and closed refused,
/// though nobody is left to let in and the request that removed it ended
/// with it (#231).
#[tokio::test]
async fn an_owner_removing_its_own_key_over_the_network_is_told_why_before_the_daemon_stops_listening() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Piped::local(&daemon).await;
    let desk = DeviceKey::generate().unwrap();
    let trusted = alice.ask(|id| ClientMsg::TrustAdd { id, key: *desk.public().as_bytes(), name: "desk".into() });
    assert!(matches!(trusted.await, ServerMsg::Trusted { .. }));
    let at = alice.listening().await[0].parse().unwrap();
    let (conn, mut own) = dial(&mut alice, &desk, at).await;

    // Held once its own request, the removal, has been stopped with it.
    let pause = daemon.pause_after_requests_stopped();
    let untrust = ClientMsg::Untrust { id: 1, who: "desk".into(), session: None, check: false };
    proto::send_on(&mut own.wr, 0, &untrust).await.unwrap();
    timeout(WAIT, pause.reached.notified()).await.expect("never hung up on");
    assert!(!alice.listening().await.is_empty(), "stopped listening before it was told why");
    pause.go.notify_one();
    let told = timeout(WAIT, own.told_to_the_end()).await.expect("its connection never ended");
    assert!(matches!(told.last(), Some(ServerMsg::LetInNoMore { .. })), "{told:?}");
    match timeout(WAIT, conn.closed()).await.unwrap() {
        Ended::Refused(why) => assert!(why.contains("your key"), "{why}"),
        other => panic!("closed without saying why: {other:?}"),
    }
    until_not_listening(&mut alice).await;
}

/// A device cut off whose last message was never handed to the transport
/// (it reads nothing, and what it asked for fills its stream) has nothing
/// on its way to wait for: it is closed at once, and the daemon, with
/// nobody left to let in, stops listening, though the network loses
/// everything it sends now (#231).
#[tokio::test]
async fn a_device_cut_off_whose_last_message_never_went_out_is_closed_without_waiting_for_it() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Piped::local(&daemon).await;
    let desk = DeviceKey::generate().unwrap();
    let trusted = alice.ask(|id| ClientMsg::TrustAdd { id, key: *desk.public().as_bytes(), name: "desk".into() });
    assert!(matches!(trusted.await, ServerMsg::Trusted { .. }));
    let relay = Lossy::to(alice.listening().await[0].parse().unwrap()).await;
    let (conn, mut desks) = dial(&mut alice, &desk, relay.at).await;
    // Five commands, each printing a little over a channel's credit: more
    // together than a stream holds unread. The desk runs them all and
    // reads nothing, until its stream is full.
    for id in 0..5 {
        let argv = ["head", "-c", "1100000", "/dev/zero"].map(String::from).to_vec();
        let exec = ClientMsg::Exec { id: 100 + id, argv, cwd: None, env: Vec::new(), stdin: None, timeout: None };
        proto::send_on(&mut desks.wr, 0, &exec).await.unwrap();
    }
    let window = u64::from(yori_net::quic::STREAM_WINDOW);
    eventually(WAIT, async || {
        let heard = conn.path().stats().udp_rx.bytes;
        if heard >= window { Ok(()) } else { Err(heard) }
    })
    .await
    .unwrap_or_else(|heard| panic!("only {heard} bytes reached the desk"));

    // From here the network loses all the daemon sends.
    relay.loses(true);
    let cut = tokio::time::Instant::now();
    alice.untrust("desk", None).await;
    until_not_listening(&mut alice).await;
    let took = cut.elapsed();
    let wait = proto::timers::get().idle_timeout;
    assert!(took < wait, "listened {took:?} on, waiting {wait:?} for a last message never sent");
    drop((conn, desks));
}

/// The same with its connection's reader held up, every request it may
/// queue already waiting, so the reader is slow to see it was hung up on:
/// the daemon still listens until it has been told, however long the
/// removal waits for it (#231).
#[tokio::test]
async fn an_owner_removing_its_own_key_while_its_reader_is_held_up_is_told_why_before_the_daemon_stops_listening() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Piped::local(&daemon).await;
    let desk = DeviceKey::generate().unwrap();
    let trusted = alice.ask(|id| ClientMsg::TrustAdd { id, key: *desk.public().as_bytes(), name: "desk".into() });
    assert!(matches!(trusted.await, ServerMsg::Trusted { .. }));
    let at = alice.listening().await[0].parse().unwrap();
    let (conn, mut own) = dial(&mut alice, &desk, at).await;

    // The removal, then more requests than wait behind it: the reader
    // waits for room to queue the last.
    let untrust = ClientMsg::Untrust { id: 1, who: "desk".into(), session: None, check: false };
    proto::send_on(&mut own.wr, 0, &untrust).await.unwrap();
    for id in 2..80 {
        proto::send_on(&mut own.wr, 0, &ClientMsg::Net { id }).await.unwrap();
    }
    let told = timeout(WAIT, own.told_to_the_end()).await.expect("its connection never ended");
    assert!(matches!(told.last(), Some(ServerMsg::LetInNoMore { .. })), "{:?}", told.last());
    match timeout(WAIT, conn.closed()).await.unwrap() {
        Ended::Refused(why) => assert!(why.contains("your key"), "{why}"),
        other => panic!("closed without saying why: {other:?}"),
    }
    until_not_listening(&mut alice).await;
}

/// A member let in by its key and removed before its hello, the last one
/// there was to let in, is refused at its hello saying why, and its close
/// says so too: the daemon listens on until it has been told (#231).
#[tokio::test]
async fn a_member_removed_before_its_hello_is_refused_saying_why_though_nobody_is_left_to_let_in() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Piped::local(&daemon).await;
    alice.session(&home.0, "pair").await;
    let kai = DeviceKey::generate().unwrap();
    daemon.trust_member(&kai.public(), "kai", daemon.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    let at = alice.listening().await[0].parse().unwrap();
    let pause = daemon.pause_after_admit();
    let (conn, mut kais) = dial_unwelcomed(&mut alice, &kai, at).await;
    // Let in by its key, its hello not yet read: removed, the last there
    // was to let in.
    timeout(WAIT, pause.reached.notified()).await.expect("never let in");
    alice.untrust("kai", None).await;
    pause.go.notify_one();

    let greeted = kais.hello().await;
    assert!(matches!(&greeted, Some(Greeting::Refused(why)) if why.contains("your key")), "{greeted:?}");
    match timeout(WAIT, conn.closed()).await.unwrap() {
        Ended::Refused(why) => assert!(why.contains("your key"), "{why}"),
        other => panic!("closed without saying why: {other:?}"),
    }
    until_not_listening(&mut alice).await;
}

/// The last message is sent again for as long as this machine's network
/// settings keep a connection it hears nothing from (`idle_timeout`): with
/// a long one set, an outage past the default idle timeout still ends with
/// the member told why (#231).
#[tokio::test]
async fn a_last_message_is_sent_again_for_as_long_as_the_idle_timeout_set_for_the_machine() {
    let home = Scratch::new();
    let config = "[network]\nlisten = [\"127.0.0.1\"]\nidle_timeout = 20\n";
    std::fs::write(home.0.join("config.toml"), config).unwrap();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Piped::local(&daemon).await;
    alice.session(&home.0, "pair").await;
    let kai = DeviceKey::generate().unwrap();
    daemon.trust_member(&kai.public(), "kai", daemon.session_id("pair").unwrap(), Role::Editor).await.unwrap();
    let relay = Lossy::to(alice.listening().await[0].parse().unwrap()).await;
    // Kai's side keeps a quiet connection as long as the machine does.
    let timers = Timers { idle_timeout: Duration::from_secs(20), ..Timers::default() };
    let (conn, mut kais) = dial_unwelcomed_with(&mut alice, &kai, relay.at, timers).await;
    assert!(matches!(kais.hello().await, Some(Greeting::Welcome(_))));

    let pause = daemon.pause_before_cut_off();
    let removing = tokio::spawn({
        let daemon = daemon.clone();
        async move { Piped::local(&daemon).await.untrust("kai", None).await }
    });
    timeout(WAIT, pause.reached.notified()).await.expect("Kai was never cut off");
    relay.loses(true);
    pause.go.notify_one();
    let reading = tokio::spawn(kais.told_to_the_end());
    // The outage, the fault this test is about: past the default idle
    // timeout, within the one set.
    tokio::time::sleep(proto::timers::get().idle_timeout + Duration::from_secs(2)).await;
    relay.loses(false);

    let told = timeout(WAIT, reading).await.expect("Kai's connection never ended").unwrap();
    let last = matches!(told.last(), Some(ServerMsg::LetInNoMore { why }) if why.contains("your key"));
    assert!(last, "never told it is let in no more, its last message given up on: {told:?}");
    drop(conn);
    timeout(WAIT, removing).await.unwrap().unwrap();
}
