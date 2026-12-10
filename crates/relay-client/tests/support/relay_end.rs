//! A relay's end of the relay protocol, built here from the protocol
//! crate's pieces as a relay of any release is: over QUIC it lists the
//! application protocol names it is given, and over TLS on TCP it answers
//! the request as it is told. Each connection that settles a major is
//! challenged in it; one that settles none in common is told the majors
//! answer it is given. What a relay does after the challenge is the relay's
//! own, and the tests that need it reach the relay program.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::task::JoinHandle;
use yori_relay_client::RelayAt;
use yori_relay_protocol::Pin;
use yori_relay_protocol::capabilities::Capabilities;
use yori_relay_protocol::frame::{FromRelay, ToRelay};
use yori_relay_protocol::handshake::check::Check;
use yori_relay_protocol::handshake::quic::{self, Settled};
use yori_relay_protocol::link::{self, Link};
use yori_relay_protocol::major::Major;
use yori_relay_protocol::upgrade::answer::UPGRADE_REQUIRED;
use yori_relay_protocol::upgrade::{self, ALPN};
use yori_test_relay::certificates::{Certificates, Shown};
use yori_test_relay::waiting::WAIT;

/// The relay end, listening on loopback until dropped.
pub struct RelayEnd {
    at: SocketAddr,
    pin: Pin,
    /// The request head each machine sent over TCP, in order.
    requests: Arc<Mutex<Vec<String>>>,
    serving: JoinHandle<()>,
}

impl Drop for RelayEnd {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

impl RelayEnd {
    /// Over QUIC, listing `names` as its application protocol names, and
    /// writing `majors_answer` to a machine that settles `yori-majors`.
    pub fn over_quic(names: Vec<Vec<u8>>, majors_answer: Vec<u8>) -> RelayEnd {
        let shown = Certificates::new().shown;
        let endpoint = quic_endpoint(&shown, names);
        let at = endpoint.local_addr().unwrap();
        let serving = tokio::spawn(serve_quic(endpoint, majors_answer));
        RelayEnd { at, pin: shown.pin, requests: Arc::default(), serving }
    }

    /// Over TLS on TCP, answering every request with `answer`, and
    /// challenging a machine in the major it names when it is a `101`;
    /// but a request whose `Upgrade` doesn't list that major is answered
    /// `426` listing it, as the deployed relay answers one that doesn't
    /// list legacy.
    pub async fn over_tcp(answer: String, switched_to: Option<Major>) -> RelayEnd {
        let shown = Certificates::new().shown;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let requests = Arc::<Mutex<Vec<String>>>::default();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_tls(&shown, vec![ALPN.to_vec()])));
        let serving = tokio::spawn(serve_tcp(listener, acceptor, (answer, switched_to), requests.clone()));
        RelayEnd { at, pin: shown.pin, requests, serving }
    }

    /// Where a machine reaches it, by its pin: over UDP, given as long as
    /// a test waits, when `over_udp`, and over TCP at once when not.
    pub fn at(&self, over_udp: bool) -> RelayAt {
        let udp_patience = if over_udp { WAIT } else { std::time::Duration::ZERO };
        RelayAt { host: "127.0.0.1".to_string(), port: self.at.port(), check: Check::Pinned(self.pin), udp_patience }
    }

    /// The request heads machines sent it over TCP.
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// TLS 1.3 showing `shown`, offering `alpn`.
fn server_tls(shown: &Shown, alpn: Vec<Vec<u8>>) -> rustls::ServerConfig {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![shown.certificate_der()], shown.key_der())
        .unwrap();
    tls.alpn_protocols = alpn;
    tls
}

/// A relay's QUIC endpoint on 127.0.0.1, listing `names`.
fn quic_endpoint(shown: &Shown, names: Vec<Vec<u8>>) -> quinn::Endpoint {
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(server_tls(shown, names)).unwrap();
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    server.transport_config(Arc::new(yori_relay_protocol::transport::transport(true).unwrap()));
    quinn::Endpoint::server(server, "127.0.0.1:0".parse().unwrap()).unwrap()
}

async fn serve_quic(endpoint: quinn::Endpoint, majors_answer: Vec<u8>) {
    while let Some(incoming) = endpoint.accept().await {
        let majors_answer = majors_answer.clone();
        tokio::spawn(async move {
            let Ok(connection) = incoming.await else { return };
            let Ok((mut send, receive)) = connection.open_bi().await else { return };
            match quic::settled(&connection) {
                Some(Settled::Major(major)) => {
                    challenges(link::over(receive, send, Some(connection.clone()), major)).await;
                }
                Some(Settled::NoMajorInCommon) => {
                    let _ = send.write_all(&majors_answer).await;
                    let _ = send.finish();
                }
                None => {}
            }
            connection.closed().await;
        });
    }
}

async fn serve_tcp(
    listener: tokio::net::TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
    (answer, switched_to): (String, Option<Major>),
    requests: Arc<Mutex<Vec<String>>>,
) {
    loop {
        let Ok((machine, _)) = listener.accept().await else { return };
        let (acceptor, answer, requests) = (acceptor.clone(), answer.clone(), requests.clone());
        tokio::spawn(async move {
            let Ok(mut machine) = acceptor.accept(machine).await else { return };
            let head = request_head(&mut machine).await;
            let (answer, switched_to) = match switched_to {
                Some(major) if !asks_for(&head, major) => (upgrade_required(major), None),
                _ => (answer, switched_to),
            };
            requests.lock().unwrap().push(head);
            if machine.write_all(answer.as_bytes()).await.is_err() {
                return;
            }
            let Some(major) = switched_to else { return drop(machine.shutdown().await) };
            let (read, write) = tokio::io::split(machine);
            challenges(link::over(read, write, None, major)).await;
        });
    }
}

/// Whether the request `head` asks for `major`: its `Upgrade` lists the
/// major's name. A relay switches to no major it wasn't asked for.
fn asks_for(head: &str, major: Major) -> bool {
    head.lines().filter_map(|line| line.split_once(':')).any(|(name, value)| {
        name.trim().eq_ignore_ascii_case("upgrade") && upgrade::lists(value.as_bytes(), &major.name())
    })
}

/// What a relay answers a request that asks for no major it speaks, as
/// the deployed relay answers one that doesn't ask for legacy: `426`,
/// listing `major`'s name.
fn upgrade_required(major: Major) -> String {
    let name = major.name();
    format!("HTTP/1.1 {UPGRADE_REQUIRED} Upgrade Required\r\nUpgrade: {name}\r\nContent-Length: 0\r\n\r\n")
}

/// The request's head, read a byte at a time to its empty line, so
/// nothing after it is taken.
async fn request_head(machine: &mut (impl tokio::io::AsyncRead + Unpin)) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let Ok(byte) = machine.read_u8().await else { break };
        head.push(byte);
    }
    String::from_utf8_lossy(&head).into_owned()
}

/// Challenge the machine on `link`, then hold the link until it hangs up.
async fn challenges(link: Link<FromRelay, ToRelay>) {
    let Link { sender, mut receiver } = link;
    sender.control(FromRelay::Challenge { nonce: [7; 32], capabilities: Capabilities::default() });
    while receiver.next().await.is_ok() {}
}
