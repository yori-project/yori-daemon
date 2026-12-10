//! A connection's protocol major, settled before its first message: on
//! this machine's socket by the preamble, answered with major 1 (whose
//! hello is welcomed, and whose requests the daemon doesn't know are
//! answered `Unsupported`, the connection carrying on) or refused naming
//! the side to update; a legacy hello read whole after the four bytes
//! that tell it apart; over the network by the protocol name the
//! connection agreed on. Every home a scratch one, every socket on
//! loopback.

use bytes::Bytes;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;
use tokio::time::timeout;
use yori_daemon::{Admission, Config, Daemon, Grant, Launch, version};

use crate::support;
use yori_net::DeviceKey;
use yori_net::quic::{ALPN_1, Dialer, Timers};
use yori_net::tls::Expect;
use yori_proto::m1::{self, Told};
use yori_proto::major::{Major, Majors, SPOKEN_AFTER_LEGACY};
use yori_proto::settle::answer::{Answer, Heard, read_answer};
use yori_proto::settle::dial::{Settled, settle};
use yori_proto::settle::preamble::encode_preamble;
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, Role, ServerMsg};

const WAIT: Duration = Duration::from_secs(30);

/// A private scratch home `/tmp/yori-XXXXXX` with `config`, deleted on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(config: &str) -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        std::fs::write(home.join("config.toml"), config).unwrap();
        Scratch(home)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const LOOPBACK: &str = "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n";

/// A daemon in `home`, serving its socket there: the daemon and the
/// socket's path.
async fn daemon_in(home: &Scratch) -> (Arc<Daemon>, PathBuf, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let mut config = Config::new(Some(home.0.clone()), None, version::info("settling"), Launch::InProcess, Vec::new());
    config.any_port = true;
    let daemon = Daemon::start(config).await.unwrap();
    let socket = home.0.join("test.sock");
    let listener = Daemon::bind_unix(&socket).unwrap();
    let serving = tokio::spawn(daemon.clone().serve_unix(listener));
    (daemon, socket, serving)
}

type Rd = proto::Reader<tokio::net::unix::OwnedReadHalf>;
type Wr = proto::Writer<tokio::net::unix::OwnedWriteHalf>;

/// A connection to `socket` that wrote a preamble offering `offered`:
/// the daemon's answer, and the connection.
async fn preamble(socket: &PathBuf, offered: Majors) -> (Heard, Rd, Wr) {
    let (mut r, mut w) = tokio::net::UnixStream::connect(socket).await.unwrap().into_split();
    w.write_all(&encode_preamble(offered)).await.unwrap();
    let heard = timeout(WAIT, read_answer(&mut r)).await.unwrap().unwrap();
    (heard, proto::reader(r), proto::writer(w))
}

/// Say major 1's hello on `wr`: the daemon's greeting.
async fn hello_in_major_1<R, W>(rd: &mut proto::Reader<R>, wr: &mut proto::Writer<W>) -> m1::Greeting
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let hello = m1::Hello { name: "kai".into(), capabilities: vec!["sessions".into()] };
    proto::send_frame(wr, Bytes::from(m1::encode_hello(&hello))).await.unwrap();
    let frame = timeout(WAIT, proto::recv_frame(rd)).await.unwrap().unwrap().expect("a greeting");
    m1::decode_greeting(&frame).unwrap()
}

/// A request of a later release's, a case of `ToDaemon`'s `oneof` this
/// build lacks (field 40, two bytes long), with id `id` (below 128, one
/// byte as a varint) on channel 0.
fn unknown_request(id: u8) -> Bytes {
    assert!(id < 0x80, "one byte");
    Bytes::from(vec![0x10, id, 0xc2, 0x02, 2, 8, 1])
}

/// Each request of `ids` is answered `Unsupported` on channel 0 with its
/// id, naming field 40: the connection carries on.
async fn each_is_unsupported<R, W>(rd: &mut proto::Reader<R>, wr: &mut proto::Writer<W>, ids: &[u8])
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    for &id in ids {
        proto::send_frame(wr, unknown_request(id)).await.unwrap();
        let Told::Unsupported(unsupported) = answer(rd).await else { panic!("unsupported") };
        assert_eq!((unsupported.channel, unsupported.id, unsupported.field), (0, u64::from(id), 40));
    }
}

/// The next frame that answers a request: past the news an owner is told
/// as it connects (this machine's relay, whether it goes direct).
async fn answer<R: tokio::io::AsyncRead + Unpin>(rd: &mut proto::Reader<R>) -> Told {
    loop {
        let frame = timeout(WAIT, proto::recv_frame(rd)).await.unwrap().unwrap().expect("an answer");
        match m1::decode_told(&frame).unwrap() {
            Told::Message { msg, .. } if msg.id().is_none() => continue,
            told => return told,
        }
    }
}

#[tokio::test]
async fn a_preamble_is_answered_with_major_1_whose_hello_is_welcomed_and_unknown_requests_answered() {
    let home = Scratch::new("");
    let (_daemon, socket, serving) = daemon_in(&home).await;
    let (heard, mut rd, mut wr) = preamble(&socket, SPOKEN_AFTER_LEGACY).await;
    assert_eq!(heard, Heard::Answer(Answer::Chosen(1)));
    let m1::Greeting::Welcome(welcome) = hello_in_major_1(&mut rd, &mut wr).await else { panic!("welcomed") };
    assert_eq!(welcome.role, Role::Owner, "this machine's socket is its owner's");
    assert_eq!(welcome.capabilities, proto::CAPABILITIES);
    let said = version::info("settling");
    assert_eq!(welcome.build.build, said.build);
    assert_eq!(welcome.build.release, said.version.split('+').next().unwrap());
    each_is_unsupported(&mut rd, &mut wr, &[7, 8]).await;
    // A channel past the last refuses that request alone.
    let past = Bytes::from(vec![0x08, 0xac, 0x02, 0x10, 9]); // channel 300, id 9
    proto::send_frame(&mut wr, past).await.unwrap();
    let Told::Refused(refusal) = answer(&mut rd).await else { panic!("refused") };
    assert_eq!((refusal.id, refusal.why.as_str()), (9, "there is no channel 300: channels go up to 256"));
    each_is_unsupported(&mut rd, &mut wr, &[10]).await;
    serving.abort();
}

#[tokio::test]
async fn a_hello_in_major_1_past_its_bound_is_refused_before_it_is_decoded() {
    let home = Scratch::new("");
    let (_daemon, socket, serving) = daemon_in(&home).await;
    let (heard, mut rd, mut wr) = preamble(&socket, SPOKEN_AFTER_LEGACY).await;
    assert_eq!(heard, Heard::Answer(Answer::Chosen(1)));
    // Empty capabilities, two bytes each: past the bound, they would be
    // tens of thousands of names.
    let empties = [0x12, 0x00].repeat(m1::MAX_HELLO / 2 + 1);
    let mut hello = vec![0x1a]; // field 3, the hello, length-delimited
    let mut length = empties.len();
    while length >= 0x80 {
        hello.push((length & 0x7f) as u8 | 0x80);
        length >>= 7;
    }
    hello.push(length as u8);
    hello.extend(empties);
    proto::send_frame(&mut wr, Bytes::from(hello)).await.unwrap();
    let frame = timeout(WAIT, proto::recv_frame(&mut rd)).await.unwrap().unwrap().expect("a greeting");
    let greeting = m1::decode_greeting(&frame).unwrap();
    assert_eq!(greeting, m1::Greeting::Refused(format!("a hello is at most {} bytes", m1::MAX_HELLO)));
    serving.abort();
}

#[tokio::test]
async fn a_client_settles_major_1_with_its_daemon_through_the_preamble() {
    let home = Scratch::new("");
    let (_daemon, socket, serving) = daemon_in(&home).await;
    let connect = || async { Ok(tokio::net::UnixStream::connect(&socket).await?.into_split()) };
    let Settled::Major { major, mut rd, mut wr } = settle(connect, SPOKEN_AFTER_LEGACY).await.unwrap() else {
        panic!("settled on a major")
    };
    assert_eq!(major, Major::One);
    assert!(matches!(hello_in_major_1(&mut rd, &mut wr).await, m1::Greeting::Welcome(_)));
    serving.abort();
}

#[tokio::test]
async fn a_preamble_sharing_no_major_or_malformed_is_refused_naming_the_side_to_update_and_closed() {
    let home = Scratch::new("");
    let (_daemon, socket, serving) = daemon_in(&home).await;
    let refused =
        [(Majors { lowest: 2, highest: 3 }, "update the daemon"), (Majors { lowest: 0, highest: 1 }, "malformed")];
    for (offered, says) in refused {
        let (heard, mut rd, _wr) = preamble(&socket, offered).await;
        let Heard::Answer(Answer::Refused(why)) = heard else { panic!("{offered:?} refused: {heard:?}") };
        assert!(why.contains(says), "{why}");
        assert!(timeout(WAIT, proto::recv_frame(&mut rd)).await.unwrap().unwrap().is_none(), "closed after");
    }
    serving.abort();
}

#[tokio::test]
async fn a_legacy_hello_is_read_whole_after_the_four_bytes_that_tell_it_from_a_preamble() {
    let home = Scratch::new("");
    let (_daemon, socket, serving) = daemon_in(&home).await;
    let (r, w) = tokio::net::UnixStream::connect(&socket).await.unwrap().into_split();
    let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
    proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "dee".into() }).await.unwrap();
    let greeting = timeout(WAIT, proto::recv_greeting(&mut rd)).await.unwrap().unwrap();
    assert!(matches!(greeting, Some(Greeting::Welcome(_))), "{greeting:?}");
    proto::send_on(&mut wr, 0, &ClientMsg::Status { id: 1 }).await.unwrap();
    // An owner is told the latest release first.
    loop {
        let (_, answer) = timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut rd)).await.unwrap().unwrap().unwrap();
        if answer.id() == Some(1) {
            assert!(matches!(answer, ServerMsg::Status { .. }), "{answer:?}");
            break;
        }
    }
    serving.abort();
}

#[tokio::test]
async fn a_connection_settled_on_yori_1_over_the_network_says_hello_in_major_1() {
    let home = Scratch::new(LOOPBACK);
    let (daemon, _socket, serving) = daemon_in(&home).await;
    let _on = daemon.listen_on_the_network();
    let laptop = DeviceKey::generate().unwrap();
    let (at, server) = trusting(&daemon, &laptop).await;
    let dialer = Dialer::new(laptop, Timers::default());
    let addresses = [at];
    let dialing = dialer.dial("studio", &addresses, Expect::Key(server), ALPN_1);
    let conn = timeout(WAIT, dialing).await.unwrap().unwrap();
    let (send, recv) = conn.open_stream().await.unwrap();
    let (mut rd, mut wr) = (proto::reader(recv), proto::writer(send));
    let m1::Greeting::Welcome(welcome) = hello_in_major_1(&mut rd, &mut wr).await else { panic!("welcomed") };
    assert_eq!(welcome.role, Role::Owner, "a trusted device");
    each_is_unsupported(&mut rd, &mut wr, &[3]).await;
    serving.abort();
}

/// Trust `key` as a device of `daemon`'s, on a local connection in
/// legacy: where the daemon listens on the network, and its key.
async fn trusting(daemon: &Arc<Daemon>, key: &DeviceKey) -> (String, yori_net::PublicKey) {
    let mut alice = Asker::greeted(daemon, None).await;
    let trusted =
        alice.ask(|id| ClientMsg::TrustAdd { id, key: *key.public().as_bytes(), name: "laptop".into() }).await;
    assert!(matches!(trusted, ServerMsg::Trusted { .. }), "{trusted:?}");
    let ServerMsg::Net { net, .. } = alice.ask(|id| ClientMsg::Net { id }).await else { panic!("net") };
    let ServerMsg::Key { key, .. } = alice.ask(|id| ClientMsg::Key { id, new: false }).await else { panic!("key") };
    (net.listening[0].clone(), yori_net::PublicKey::from_bytes(key.key).unwrap())
}

/// A connection in legacy, said hello on: the machine's owner on this
/// machine's socket, or let in as `admission` says.
struct Asker {
    rd: proto::Reader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
    wr: proto::Writer<tokio::io::WriteHalf<tokio::io::DuplexStream>>,
    next: u64,
}

impl Asker {
    async fn greeted(daemon: &Arc<Daemon>, admission: Option<Admission>) -> Asker {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        match admission {
            Some(admission) => drop(tokio::spawn(daemon.clone().serve_admitted(r, w, admission))),
            None => drop(tokio::spawn(daemon.clone().serve(r, w, Grant::Machine))),
        }
        let (r, w) = tokio::io::split(ours);
        let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
        proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "alice".into() }).await.unwrap();
        let greeting = timeout(WAIT, proto::recv_greeting(&mut rd)).await.unwrap().unwrap();
        assert!(matches!(greeting, Some(Greeting::Welcome(_))), "{greeting:?}");
        Asker { rd, wr, next: 0 }
    }

    /// Ask on channel 0: the answer, what came before it passed over.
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
}

#[tokio::test]
async fn a_terminal_whose_starter_lost_access_is_refused_at_its_hello_in_either_major() {
    let home = Scratch::new(LOOPBACK);
    let (daemon, socket, serving) = daemon_in(&home).await;
    let _on = daemon.listen_on_the_network();
    let kai = DeviceKey::generate().unwrap();
    trusting(&daemon, &kai).await;
    // Kai starts a terminal, which writes its token down, then loses access.
    let mut by_kai = Asker::greeted(&daemon, Some(daemon.admit(&kai.public()).unwrap())).await;
    let folder = home.0.join("api");
    std::fs::create_dir_all(&folder).unwrap();
    let command = vec!["/bin/sh".into(), "-c".into(), "echo $YORI_TERMINAL_TOKEN > token; exec cat".into()];
    let made = by_kai
        .ask(|id| ClientMsg::Create {
            id,
            name: Some("api".into()),
            command: Some(command),
            cwd: Some(folder.display().to_string()),
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    assert!(matches!(made, ServerMsg::Created { .. }), "{made:?}");
    let token = support::eventually(WAIT, async || {
        let token = std::fs::read_to_string(folder.join("token")).unwrap_or_default();
        if token.trim().len() == 32 { Ok(token.trim().to_string()) } else { Err(token) }
    })
    .await
    .unwrap();
    let mut alice = Asker::greeted(&daemon, None).await;
    let removed = alice.ask(|id| ClientMsg::Untrust { id, who: "laptop".into(), session: None, check: false }).await;
    assert!(matches!(removed, ServerMsg::Untrusted { .. }), "{removed:?}");

    // A process carrying the terminal's token, as anything run in it does.
    for major in ["legacy", "1"] {
        let said = carrying(&token, &socket, major).await;
        assert!(said.contains("REFUSED api"), "in {major}: {said}");
        assert!(said.contains("was started by someone who has no access to this machine now"), "in {major}: {said}");
    }
    serving.abort();
}

/// What this test binary, run again carrying `token` in its environment
/// ([`a_client_carrying_a_terminals_token`]), prints of its greeting on
/// `socket` in `major`.
async fn carrying(token: &str, socket: &std::path::Path, major: &str) -> String {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", "settling::a_client_carrying_a_terminals_token", "--ignored", "--nocapture"]);
    child.env("YORI_TERMINAL_TOKEN", token).env("YORI_TEST_SOCKET", socket).env("YORI_TEST_MAJOR", major);
    child.stdin(std::process::Stdio::null());
    let ran = timeout(WAIT, tokio::task::spawn_blocking(move || child.output().unwrap())).await.unwrap().unwrap();
    String::from_utf8_lossy(&ran.stdout).into_owned()
}

/// Not a test: a client run by the tests here carrying a terminal's
/// token. It says hello on `YORI_TEST_SOCKET` in `YORI_TEST_MAJOR`
/// (`legacy`, or `1` after a preamble) and prints `WELCOME`, or `REFUSED`
/// and why.
#[tokio::test]
#[ignore = "run carrying a terminal's token by the other tests"]
async fn a_client_carrying_a_terminals_token() {
    let (Ok(socket), Ok(major)) = (std::env::var("YORI_TEST_SOCKET"), std::env::var("YORI_TEST_MAJOR")) else { return };
    let socket = PathBuf::from(socket);
    let refused = match major.as_str() {
        "legacy" => {
            let (r, w) = tokio::net::UnixStream::connect(&socket).await.unwrap().into_split();
            let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
            proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "kai".into() }).await.unwrap();
            match timeout(WAIT, proto::recv_greeting(&mut rd)).await.unwrap().unwrap() {
                Some(Greeting::Refused(why)) => Some(why),
                other => other.map(|_| None).expect("a greeting"),
            }
        }
        _ => {
            let (heard, mut rd, mut wr) = preamble(&socket, SPOKEN_AFTER_LEGACY).await;
            assert_eq!(heard, Heard::Answer(Answer::Chosen(1)));
            match hello_in_major_1(&mut rd, &mut wr).await {
                m1::Greeting::Refused(why) => Some(why),
                m1::Greeting::Welcome(_) => None,
            }
        }
    };
    match refused {
        Some(why) => println!("REFUSED {why}"),
        None => println!("WELCOME"),
    }
}
