//! A machine that ends this home's connection (#231): its word that it lets
//! this home in no more (`LetInNoMore`) is another machine's text, made safe
//! where it comes in; and a machine that stops reading what
//! this client sends, though it keeps the connection open, has the client
//! dial it again rather than hold a link every request fails on. The
//! machine is one the test plays over QUIC, so it can say anything.

use crate::support;

use support::{Machine, within};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::mpsc;
use yori_client::{Client, MachineState};
use yori_net::quic::{Connection, Listener, RecvStream, SendStream, Timers};
use yori_proto::{self as proto, ClientMsg, Greeting, ServerMsg, Welcome};

/// A machine the test plays: each connection is greeted, its subscription
/// answered with no sessions, and handed to the test to do as it says.
struct Played {
    /// Its device key.
    key: [u8; 32],
    greeted: mpsc::UnboundedReceiver<Greeted>,
    accepting: tokio::task::JoinHandle<()>,
}

impl Drop for Played {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

/// One connection to the played machine, greeted and subscribed.
struct Greeted {
    conn: Connection,
    send: proto::Writer<SendStream>,
    recv: proto::Reader<RecvStream>,
}

impl Played {
    /// Played, and known to `home` as `studio`.
    fn known_to(home: &Machine) -> Played {
        let key = yori_net::DeviceKey::generate().unwrap();
        let mut listener =
            Listener::bind("127.0.0.1:0".parse().unwrap(), &key, Timers::default(), std::sync::Arc::new(|_| {}), None)
                .unwrap();
        let at = listener.local_addr().to_string();
        let (tx, greeted) = mpsc::unbounded_channel();
        let accepting = tokio::spawn(async move {
            while let Some(conn) = listener.accept().await {
                if let Some(g) = greet(conn).await {
                    let _ = tx.send(g);
                }
            }
        });
        home.yori(&["machines", "add", "studio", &at, "--key", &key.public().to_string()]);
        Played { key: *key.public().as_bytes(), greeted, accepting }
    }

    /// The next connection made to it, once greeted.
    async fn next(&mut self) -> Greeted {
        within("a connection to the played machine", self.greeted.recv()).await.unwrap()
    }
}

/// Take `conn`'s stream, welcome it, and answer its subscription with no
/// sessions: what a daemon does before anything else.
async fn greet(conn: Connection) -> Option<Greeted> {
    let (send, recv) = conn.accept_stream(std::time::Duration::from_secs(10)).await.ok()?;
    let (mut rd, mut wr) = (proto::reader(recv), proto::writer(send));
    proto::recv_hello(&mut rd).await.ok()?;
    let capabilities = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let welcome = Welcome { client_id: 1, role: proto::Role::Owner, capabilities };
    proto::send_greeting(&mut wr, &Greeting::Welcome(welcome)).await.ok()?;
    loop {
        let (_, msg) = proto::recv_on::<_, ClientMsg>(&mut rd).await.ok()??;
        if let ClientMsg::Subscribe { id, .. } = msg {
            let snapshot = ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None };
            proto::send_on(&mut wr, 0, &snapshot).await.ok()?;
            return Some(Greeted { conn, send: wr, recv: rd });
        }
    }
}

/// `home`'s client of the played machine, once it has connected.
async fn connected(home: &Machine, played: &mut Played) -> (Client, Greeted) {
    let dialing = tokio::spawn(Client::connect_to_with(home.options("alice"), "studio"));
    let greeted = played.next().await;
    let client = within("connecting", dialing).await.unwrap().unwrap();
    (client, greeted)
}

/// The machine's word that it lets this home in no more, full of escapes,
/// a bidi override, newlines and far too long, is shown made safe: every
/// unsafe character a space, cut short, saying so.
#[tokio::test]
async fn a_machines_word_that_it_lets_this_home_in_no_more_is_made_safe_before_it_is_shown() {
    let laptop = Machine::new();
    let _here = laptop.connect("alice").await;
    let mut played = Played::known_to(&laptop);
    let (client, mut greeted) = connected(&laptop, &mut played).await;
    let mut state = client.state();

    let why = format!("\x1b]0;owned\x07\u{202e}gone\r\nfor good {}", "x".repeat(64 << 10));
    proto::send_on(&mut greeted.send, 0, &ServerMsg::LetInNoMore { why }).await.unwrap();
    // Its stream finished, and once the client has all of it, the
    // connection closed saying nothing: what it said on the stream is all
    // there is.
    let mut send = greeted.send.into_inner();
    send.shutdown().await.unwrap();
    within("the stream delivered", send.stopped()).await;
    greeted.conn.close();
    let shown = within("told it is let in no more", async {
        loop {
            if let MachineState::NotTrusted { why } = state.now() {
                return why;
            }
            state.next().await.expect("the client is kept");
        }
    })
    .await;
    let unsafe_char = shown.chars().find(|c| c.is_control() || *c == '\u{202e}');
    let start: String = shown.chars().take(40).collect();
    assert_eq!(unsafe_char, None, "shown as it came: {start:?}…");
    assert!(shown.starts_with(" ]0;owned  gone  for good x"), "{start:?}");
    assert!(shown.ends_with('…'), "not said to be cut: {} characters", shown.chars().count());
    assert_eq!(shown.chars().count(), yori_net::name::MAX_PEER_TEXT + 1);
}

/// A machine that lets this home in no more gives up every chat this
/// home holds of it at once, though none of them was open here: each session
/// marked ended.
#[tokio::test]
async fn a_machine_that_lets_this_home_in_no_more_has_every_chat_of_it_given_up() {
    let laptop = Machine::new();
    let _here = laptop.connect("alice").await;
    let mut played = Played::known_to(&laptop);
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let machine = laptop.home.join("chat/machines").join(hex(&played.key));
    let sessions = ["#1", "#2"].map(|session| machine.join(hex(session.as_bytes())));
    for session in &sessions {
        std::fs::create_dir_all(session).unwrap();
        std::fs::write(session.join("known"), b"what this home knows there").unwrap();
    }
    let (client, mut greeted) = connected(&laptop, &mut played).await;
    let mut state = client.state();
    let why = "your access to studio was removed".to_string();
    proto::send_on(&mut greeted.send, 0, &ServerMsg::LetInNoMore { why }).await.unwrap();
    let mut send = greeted.send.into_inner();
    send.shutdown().await.unwrap();
    within("the stream delivered", send.stopped()).await;
    greeted.conn.close();
    within("told it is let in no more", async {
        while !matches!(state.now(), MachineState::NotTrusted { .. }) {
            state.next().await.expect("the client is kept");
        }
    })
    .await;
    for session in &sessions {
        assert!(session.join("gone").exists(), "{} not given up", session.display());
    }
}

/// A machine that refuses this client at its greeting, in words full of
/// escapes, is said refusing it in words made safe.
#[tokio::test]
async fn a_machines_refusal_at_its_greeting_is_made_safe_before_it_is_said() {
    let laptop = Machine::new();
    let _here = laptop.connect("alice").await;
    let key = yori_net::DeviceKey::generate().unwrap();
    let mut listener =
        Listener::bind("127.0.0.1:0".parse().unwrap(), &key, Timers::default(), std::sync::Arc::new(|_| {}), None)
            .unwrap();
    let at = listener.local_addr().to_string();
    laptop.yori(&["machines", "add", "studio", &at, "--key", &key.public().to_string()]);
    let refusing = tokio::spawn(async move {
        let conn = listener.accept().await.unwrap();
        let (send, recv) = conn.accept_stream(std::time::Duration::from_secs(10)).await.unwrap();
        let (mut rd, mut wr) = (proto::reader(recv), proto::writer(send));
        proto::recv_hello(&mut rd).await.unwrap();
        let why = "not you\x1b[2J\u{202e}\never".to_string();
        proto::send_greeting(&mut wr, &Greeting::Refused(why)).await.unwrap();
        let mut send = wr.into_inner();
        send.shutdown().await.unwrap();
        send.stopped().await;
        conn
    });
    let refused = within("refused", Client::connect_to_with(laptop.options("alice"), "studio")).await;
    let said = refused.err().expect("refused").to_string();
    assert!(said.contains("not you [2J  ever"), "{said:?}");
    drop(within("the refusal sent", refusing).await);
}

/// A machine that stops reading what this client sends (it said so:
/// STOP_SENDING) but keeps the connection open, answering keepalives, has
/// the client end the link a moment after its write fails and dial again,
/// never keeping a link every request fails on.
#[tokio::test]
async fn a_machine_that_stops_reading_but_keeps_the_connection_open_is_dialed_again() {
    let laptop = Machine::new();
    let _here = laptop.connect("alice").await;
    let mut played = Played::known_to(&laptop);
    let (client, mut greeted) = connected(&laptop, &mut played).await;

    // A request it reads, then stops reading, then answers: once the
    // client has the answer it has heard the stop too, sent before it.
    let stopping = async {
        let id = loop {
            if let (_, ClientMsg::Trust { id }) = proto::recv_on(&mut greeted.recv).await.unwrap().unwrap() {
                break id;
            }
        };
        greeted.recv.get_mut().stop_reading().unwrap();
        let trust = proto::TrustInfo { devices: Vec::new(), members: Vec::new() };
        proto::send_on(&mut greeted.send, 0, &ServerMsg::Trust { id, trust }).await.unwrap();
    };
    let (asked, ()) =
        within("the request before the machine stopped reading", async { tokio::join!(client.trust(), stopping) })
            .await;
    assert!(asked.is_ok(), "{:?}", asked.err());
    // A request now is written, and the write fails: it isn't sent.
    let asked = within("the request after the machine stopped reading", client.trust()).await;
    assert!(asked.is_err(), "{asked:?}");
    let again = played.next().await;
    drop((greeted, again));
}
