//! The QUIC transport over loopback: a dialer
//! reaches a listener by key, and the key reported is the one the peer
//! proved; another key at the address, an ALPN not offered, a peer with a
//! P-256 key or none, a ninth connection with one key and a second stream
//! are each refused; a refusal says why; no early data. Everything binds
//! 127.0.0.1 (or ::1) on a port the OS picks, and dials only those.

use crate::dialing::{Dialed, dialed_and_accepted};
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Alpn, DialError, Dialer, Ended, Listener, PER_KEY, Timers};
use yori_net::tls::Expect;

const WAIT: Duration = Duration::from_secs(10);

/// A listener on 127.0.0.1, its key, and what it logged.
fn listener() -> (Listener, DeviceKey, Arc<Mutex<Vec<String>>>) {
    let key = DeviceKey::generate().unwrap();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let log = lines.clone();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let l =
        Listener::on(socket, &key, Timers::default(), Arc::new(move |s| log.lock().unwrap().push(s)), None).unwrap();
    (l, key, lines)
}

fn at(l: &Listener) -> Vec<String> {
    vec![l.local_addr().to_string()]
}

#[tokio::test]
async fn a_dialer_reaches_a_machine_by_key_and_each_learns_the_others_proved_key() {
    let (mut l, server_key, _) = listener();
    assert!(l.local_addr().ip().is_loopback() && l.local_addr().port() != 0);
    let laptop = DeviceKey::generate().unwrap();
    let dialer = Dialer::new(laptop.clone(), Timers::default());
    let addrs = at(&l);
    let (dialed, arrived) = dialed_and_accepted(
        &dialer,
        &mut l,
        Dialed { name: "studio", addresses: &addrs, expect: Expect::Key(server_key.public()), alpn: ALPN },
    )
    .await;
    assert_eq!(dialed.peer(), server_key.public());
    assert_eq!(arrived.peer(), laptop.public(), "the key the dialer proved");
    assert_eq!(arrived.alpn(), Alpn::Yori(yori_proto::major::Major::One), "the client protocol's newest major");
    assert!(arrived.remote().address().unwrap().ip().is_loopback());

    // One stream each way carries bytes.
    let (mut send, mut recv) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let (mut back, mut got) = arrived.accept_stream(WAIT).await.unwrap();
    let mut buf = [0u8; 5];
    got.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"hello");
    back.write_all(b"there").await.unwrap();
    recv.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"there");
    assert!(dialed.rtt() < Duration::from_secs(1));
}

#[tokio::test]
async fn an_address_answering_with_another_key_is_refused_saying_so() {
    let (l, _, _) = listener();
    let someone_else = DeviceKey::generate().unwrap().public();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let e = dialer.dial("studio", &at(&l), Expect::Key(someone_else), ALPN).await.unwrap_err();
    let DialError::WrongKey(why) = e else { panic!("expected another key: {e}") };
    assert!(why.starts_with(&format!("studio at {} isn't the machine you know as studio", l.local_addr())), "{why}");
}

#[tokio::test]
async fn of_several_addresses_the_one_with_the_right_key_wins_and_a_dead_one_is_reported() {
    let (mut l, key, _) = listener();
    let (other, _, _) = listener();
    // Nothing answers here.
    let dead = UdpSocket::bind("127.0.0.1:0").unwrap();
    let dead_at = dead.local_addr().unwrap().to_string();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).patience(Duration::from_secs(1));
    let addresses = vec![dead_at.clone(), other.local_addr().to_string(), l.local_addr().to_string()];
    let accepting = tokio::spawn(async move { l.accept().await.map(|c| c.peer()) });
    let won = dialer.dial("studio", &addresses, Expect::Key(key.public()), ALPN).await.unwrap();
    assert_eq!(won.peer(), key.public());
    assert!(accepting.await.unwrap().is_some());

    let e = dialer.dial("studio", std::slice::from_ref(&dead_at), Expect::Key(key.public()), ALPN).await.unwrap_err();
    // Nothing answered at all: just not there, not an error.
    let DialError::NoAnswer(why) = e else { panic!("expected no answer: {e}") };
    assert!(why.starts_with(&format!("can't reach studio at {dead_at} (no answer)")), "{why}");
    assert!(why.contains("its UDP port"), "{why}");
}

#[tokio::test]
async fn a_refusal_reaches_the_dialer_with_its_reason() {
    let (mut l, key, _) = listener();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let addrs = at(&l);
    let (dialed, arrived) = dialed_and_accepted(
        &dialer,
        &mut l,
        Dialed { name: "studio", addresses: &addrs, expect: Expect::Key(key.public()), alpn: ALPN },
    )
    .await;
    arrived.refuse("this machine doesn't trust your key 4f2c…a91e");
    let ended = tokio::time::timeout(WAIT, dialed.closed()).await.unwrap();
    assert_eq!(ended, Ended::Refused("this machine doesn't trust your key 4f2c…a91e".into()));
}

#[tokio::test]
async fn a_refusals_reason_reaches_the_dialer_made_safe_to_show() {
    let (mut l, key, _) = listener();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let addrs = at(&l);
    let (dialed, arrived) = dialed_and_accepted(
        &dialer,
        &mut l,
        Dialed { name: "studio", addresses: &addrs, expect: Expect::Any, alpn: ALPN },
    )
    .await;
    assert_eq!(dialed.peer(), key.public());
    // Anyone the dialer reaches with any key may say this as it closes.
    arrived.refuse("no\u{1b}]52;c;aGk=\u{7}\nyori: forged\u{202e}");
    let ended = tokio::time::timeout(WAIT, dialed.closed()).await.unwrap();
    let Ended::Refused(why) = ended else { panic!("{ended:?}") };
    assert!(!why.chars().any(yori_net::name::is_unsafe_char), "{why:?}");
    assert!(why.starts_with("no ") && why.contains("yori: forged"), "{why:?}");
}

#[tokio::test]
async fn an_alpn_not_offered_fails_the_handshake() {
    let (l, key, _) = listener();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let e = dialer.dial("studio", &at(&l), Expect::Key(key.public()), b"http/1.1").await.unwrap_err();
    assert!(e.to_string().contains("doesn't speak this protocol"), "{e}");
}

#[tokio::test]
async fn a_ninth_connection_with_one_key_is_refused_saying_why() {
    let (mut l, key, _) = listener();
    let addresses = at(&l);
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let accepted = Arc::new(Mutex::new(Vec::new()));
    let keep = accepted.clone();
    tokio::spawn(async move {
        while let Some(c) = l.accept().await {
            keep.lock().unwrap().push(c);
        }
    });
    let expect = Expect::Key(key.public());
    let mut open = Vec::new();
    for _ in 0..PER_KEY {
        open.push(dialer.dial("studio", &addresses, expect, ALPN).await.unwrap());
    }
    let ninth = dialer.dial("studio", &addresses, expect, ALPN).await.unwrap();
    let ended = tokio::time::timeout(WAIT, ninth.closed()).await.unwrap();
    assert_eq!(ended, Ended::Busy(format!("this machine already has {PER_KEY} connections open with your key")));
    // Another key still gets in.
    let other = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let c = other.dial("studio", &addresses, expect, ALPN).await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(300), c.closed()).await.is_err(), "kept open");
    // One closed (and so dropped where it was accepted) makes room again.
    open.pop().unwrap().close();
    let deadline = tokio::time::Instant::now() + WAIT;
    while !accepted.lock().unwrap().iter().any(|c| c.ended().is_some()) {
        assert!(tokio::time::Instant::now() < deadline, "the accepted side never saw the close");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    accepted.lock().unwrap().retain(|c| c.ended().is_none());
    let again = dialer.dial("studio", &addresses, expect, ALPN).await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(300), again.closed()).await.is_err(), "kept open");
}

#[tokio::test]
async fn a_second_stream_is_never_let_open() {
    let (mut l, key, _) = listener();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let addrs = at(&l);
    let (dialed, arrived) = dialed_and_accepted(
        &dialer,
        &mut l,
        Dialed { name: "studio", addresses: &addrs, expect: Expect::Key(key.public()), alpn: ALPN },
    )
    .await;
    let (mut first, _r) = dialed.open_stream().await.unwrap();
    first.write_all(b"x").await.unwrap();
    let _kept = arrived.accept_stream(WAIT).await.unwrap();
    // The machine allows one: a second can't even be opened.
    let second = tokio::time::timeout(Duration::from_millis(500), dialed.open_stream()).await;
    assert!(second.is_err(), "a second stream opened");
    // Nor may the accepting side open one towards the dialer.
    let back = tokio::time::timeout(Duration::from_millis(500), arrived.open_stream()).await;
    assert!(back.is_err(), "the accepting side opened a stream");
}

#[tokio::test]
async fn a_peer_with_another_kind_of_key_or_none_fails_the_handshake() {
    let (mut l, key, _) = listener();
    let addr = l.local_addr();
    // Whoever gets in is answered one byte.
    tokio::spawn(async move {
        while let Some(c) = l.accept().await {
            tokio::spawn(async move {
                if let Ok((mut s, mut r)) = c.accept_stream(WAIT).await {
                    let mut b = [0u8; 1];
                    if r.read_exact(&mut b).await.is_ok() {
                        let _ = s.write_all(&b).await;
                    }
                }
                c.closed().await;
            });
        }
    });
    for what in ["genuine", "p256", "none", "impostor"] {
        let config = foreign_client(what, key.public());
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let runtime = quinn::default_runtime().unwrap();
        let endpoint = quinn::Endpoint::new(quinn::EndpointConfig::default(), None, socket, runtime).unwrap();
        let connecting = endpoint.connect_with(config, addr, "yori").unwrap();
        let outcome = tokio::time::timeout(WAIT, async {
            let conn = connecting.await?;
            // TLS 1.3: the server checks the client's key after the client
            // thinks the handshake is done, so the refusal comes next.
            let (mut s, mut r) = conn.open_bi().await?;
            s.write_all(b"x").await.map_err(|_| quinn::ConnectionError::LocallyClosed)?;
            let mut b = [0u8; 1];
            r.read_exact(&mut b).await.map_err(|_| quinn::ConnectionError::LocallyClosed)?;
            Ok::<_, quinn::ConnectionError>(())
        })
        .await
        .expect("an outcome");
        // A genuine Ed25519 key of its own gets in, the same way.
        assert_eq!(outcome.is_ok(), what == "genuine", "{what}: {outcome:?}");
    }
}

/// A rustls client that shows a P-256 raw key, or no key at all.
fn foreign_client(what: &str, server: yori_net::PublicKey) -> quinn::ClientConfig {
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _};
    use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyServer(server)));
    let mut config = match what {
        "p256" => {
            let rng = ring::rand::SystemRandom::new();
            let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
            let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng).unwrap();
            let mut spki =
                vec![0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08];
            spki.extend_from_slice(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00]);
            spki.extend_from_slice(pair.public_key().as_ref());
            let der = PrivatePkcs8KeyDer::from(pkcs8.as_ref().to_vec());
            let signing = rustls::crypto::ring::sign::any_ecdsa_type(&der.into()).unwrap();
            let certified = Arc::new(rustls::sign::CertifiedKey::new(vec![CertificateDer::from(spki)], signing));
            builder
                .with_client_cert_resolver(Arc::new(rustls::client::AlwaysResolvesClientRawPublicKeys::new(certified)))
        }
        // Someone else's public key, signed for with a key of its own: a
        // peer holding only someone's public key can't connect as them.
        "impostor" | "genuine" => {
            let rng = ring::rand::SystemRandom::new();
            let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
            let own = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
            let own: [u8; 32] = own.public_key().as_ref().try_into().unwrap();
            let shown = match what {
                "genuine" => yori_net::PublicKey::from_bytes(own).unwrap(),
                _ => DeviceKey::generate().unwrap().public(),
            };
            let spki = yori_net::tls::spki(&shown);
            let signing =
                rustls::crypto::ring::sign::any_eddsa_type(&PrivatePkcs8KeyDer::from(pkcs8.as_ref().to_vec())).unwrap();
            let certified = Arc::new(rustls::sign::CertifiedKey::new(vec![CertificateDer::from(spki)], signing));
            builder
                .with_client_cert_resolver(Arc::new(rustls::client::AlwaysResolvesClientRawPublicKeys::new(certified)))
        }
        _ => builder.with_no_client_auth(),
    };
    config.alpn_protocols = vec![ALPN.to_vec()];
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(config).unwrap();
    quinn::ClientConfig::new(Arc::new(crypto))
}

/// A verifier that takes the server's raw key, as a hostile client would.
#[derive(Debug)]
struct AnyServer(#[allow(dead_code)] yori_net::PublicKey);

impl rustls::client::danger::ServerCertVerifier for AnyServer {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        vec![rustls::SignatureScheme::ED25519, rustls::SignatureScheme::ECDSA_NISTP256_SHA256]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn a_client_offering_early_data_gets_a_full_handshake_and_no_ticket() {
    let (mut l, key, _) = listener();
    let addr: SocketAddr = l.local_addr();
    // The server answers each stream with a byte, sent after anything it
    // sends at the end of its handshake (a ticket, were there one).
    tokio::spawn(async move {
        while let Some(c) = l.accept().await {
            tokio::spawn(async move {
                if let Ok((mut send, _recv)) = c.accept_stream(WAIT).await {
                    let _ = send.write_all(b"y").await;
                }
                c.closed().await;
            });
        }
    });
    // A client that would resume and send early data if it could.
    let me = DeviceKey::generate().unwrap();
    let (mut tls, _) = yori_net::tls::client(&me, Expect::Key(key.public()), &[ALPN]).unwrap();
    tls.resumption = rustls::client::Resumption::in_memory_sessions(8);
    tls.enable_early_data = true;
    let crypto = Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap());
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let endpoint =
        quinn::Endpoint::new(quinn::EndpointConfig::default(), None, socket, quinn::default_runtime().unwrap())
            .unwrap();
    for attempt in 0..2 {
        let connecting = endpoint.connect_with(quinn::ClientConfig::new(crypto.clone()), addr, "yori").unwrap();
        // Early data needs a ticket from before: there never is one.
        let connecting = match connecting.into_0rtt() {
            Ok(_) => panic!("attempt {attempt}: early data was possible"),
            Err(connecting) => connecting,
        };
        let conn = tokio::time::timeout(WAIT, connecting).await.unwrap().unwrap();
        let (mut s, mut r) = conn.open_bi().await.unwrap();
        s.write_all(b"x").await.unwrap();
        // The server's answer has come, and with it all it sent before.
        let mut answer = [0u8; 1];
        tokio::time::timeout(WAIT, r.read_exact(&mut answer)).await.unwrap().unwrap();
        assert_eq!(&answer, b"y", "attempt {attempt}");
        conn.close(0u32.into(), b"");
    }
}

#[tokio::test]
async fn a_connection_idle_longer_than_its_timeout_lives_on_by_keepalives_and_ends_when_closed() {
    let key = DeviceKey::generate().unwrap();
    // Keepalives a second apart against a 10 s timeout: a loaded machine
    // would have to starve the connection 9 s to end it.
    let timers = Timers { idle_timeout: Duration::from_secs(10), keepalive: Duration::from_secs(1) };
    let mut l = Listener::on(UdpSocket::bind("127.0.0.1:0").unwrap(), &key, timers, Arc::new(|_| {}), None).unwrap();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), timers);
    let addrs = at(&l);
    let (dialed, arrived) = dialed_and_accepted(
        &dialer,
        &mut l,
        Dialed { name: "studio", addresses: &addrs, expect: Expect::Key(key.public()), alpn: ALPN },
    )
    .await;
    // Nothing sent for longer than the idle timeout: keepalives keep it.
    tokio::time::sleep(Duration::from_secs(11)).await;
    assert_eq!(dialed.ended(), None);
    assert_eq!(arrived.ended(), None);
    dialed.close();
    let ended = tokio::time::timeout(WAIT, arrived.closed()).await.unwrap();
    assert_eq!(ended, Ended::Closed);
}

#[tokio::test]
async fn listening_on_a_port_in_use_says_so() {
    let taken = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = taken.local_addr().unwrap();
    let key = DeviceKey::generate().unwrap();
    let e = Listener::bind(addr, &key, Timers::default(), Arc::new(|_| {}), None).err().expect("refused");
    assert_eq!(e.to_string(), format!("UDP port {} on 127.0.0.1 is in use", addr.port()));
}

#[tokio::test]
async fn ipv6_loopback_works_where_the_host_has_it() {
    let Ok(socket) = UdpSocket::bind("[::1]:0") else { return };
    let key = DeviceKey::generate().unwrap();
    let mut l = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let addrs = at(&l);
    let (dialed, arrived) = dialed_and_accepted(
        &dialer,
        &mut l,
        Dialed { name: "studio", addresses: &addrs, expect: Expect::Key(key.public()), alpn: ALPN },
    )
    .await;
    assert_eq!(dialed.peer(), key.public());
    assert!(arrived.remote().address().unwrap().is_ipv6());
}

/// A listener closed by its closer has told each connection it accepted
/// before the closer returns: a process that ends at once after (a daemon
/// handing over, restarting in place or exiting) leaves no other end
/// waiting out its idle timeout.
#[test]
fn a_listener_let_go_of_has_told_every_other_end_before_its_process_ends() {
    let key = DeviceKey::generate().unwrap();
    // The listener's process: it runs only while this thread drives it, so
    // nothing of it runs once it has let go.
    let there = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let (mut l, closer) = {
        let _in = there.enter();
        let l = Listener::on(UdpSocket::bind("127.0.0.1:0").unwrap(), &key, Timers::default(), Arc::new(|_| {}), None)
            .unwrap();
        let closer = l.closer();
        (l, closer)
    };
    // The dialer's, on a thread of its own: hello there, and an answer back.
    let (addrs, server) = (at(&l), key.public());
    let dialing = std::thread::spawn(move || {
        let here = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
        let (dialed, stream) = here.block_on(async {
            let dialed = dialer.dial("studio", &addrs, Expect::Key(server), ALPN).await.unwrap();
            let (mut send, mut recv) = dialed.open_stream().await.unwrap();
            send.write_all(b"hello").await.unwrap();
            let mut buf = [0u8; 5];
            recv.read_exact(&mut buf).await.unwrap();
            (dialed, (send, recv))
        });
        (here, dialed, stream)
    });
    // It takes the connection and answers, as a daemon serves one.
    let (arrived, stream) = there.block_on(async {
        let conn = tokio::time::timeout(WAIT, l.accept()).await.unwrap().unwrap();
        let (mut send, mut recv) = conn.accept_stream(WAIT).await.unwrap();
        let mut buf = [0u8; 5];
        recv.read_exact(&mut buf).await.unwrap();
        send.write_all(b"there").await.unwrap();
        // Until the dialer has the answer.
        while !dialing.is_finished() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        (conn, (send, recv))
    });
    let (here, dialed, _stream) = dialing.join().unwrap();
    // It lets go, and its process ends at once. The closer returns once
    // every close has gone out (WAIT only bounds it), so a loaded machine
    // can't end the process first.
    there.block_on(closer.close_by(tokio::time::Instant::now() + WAIT));
    drop((l, arrived, stream));
    drop(there);
    // Told now, well within the idle timeout (30 s).
    let ended = here.block_on(async { tokio::time::timeout(WAIT, dialed.closed()).await });
    assert_eq!(ended, Ok(Ended::Closed));
}

/// A listener let go of to restart says
/// so to every connection it accepted, where one let go of for good says
/// nothing.
#[tokio::test]
async fn a_listener_let_go_of_to_restart_says_so_to_every_other_end() {
    for restarting in [true, false] {
        let (mut l, key, _) = listener();
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
        let addrs = at(&l);
        let (dialed, arrived) = dialed_and_accepted(
            &dialer,
            &mut l,
            Dialed { name: "studio", addresses: &addrs, expect: Expect::Key(key.public()), alpn: ALPN },
        )
        .await;
        let deadline = tokio::time::Instant::now() + WAIT;
        match restarting {
            true => l.closer().close_to_restart_by(deadline).await,
            false => l.closer().close_by(deadline).await,
        }
        let ended = tokio::time::timeout(WAIT, dialed.closed()).await.unwrap();
        assert_eq!(ended, if restarting { Ended::Restarting } else { Ended::Closed });
        if restarting {
            assert_eq!(ended.to_string(), "its daemon is restarting");
        }
        drop(arrived);
    }
}

/// A listener that has let go, while its
/// process still holds the port (a daemon between closing its connections
/// and exiting), turns a dial away. The dialer is told that apart from an
/// error: the machine takes no connection now, as one too busy doesn't.
#[tokio::test]
async fn a_dial_turned_away_by_a_listener_that_takes_none_now_is_told_apart() {
    let (l, key, _) = listener();
    let addrs = at(&l);
    let closer = l.closer();
    closer.close_to_restart_by(tokio::time::Instant::now() + WAIT).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let e = dialer.dial("studio", &addrs, Expect::Key(key.public()), ALPN).await.unwrap_err();
    let DialError::Busy(why) = e else { panic!("expected it to take none now: {e:?}") };
    assert!(why.contains("(it is too busy to take a connection now)"), "{why}");
    drop((l, closer));
}

/// A dial is "nothing listens there"
/// only when every address said so. Each other way of getting no
/// connection is told apart, since only that one bears out the same word
/// said of an open connection: an address that says nothing, a daemon
/// that takes no connection now, a name that doesn't resolve, no socket
/// to dial from, and one refusing beside one that only says nothing.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn only_a_dial_refused_at_every_address_is_nothing_listening() {
    let key = DeviceKey::generate().unwrap();
    let dialer = || Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).patience(Duration::from_secs(1));
    let dial = async |dialer: Dialer, addresses: &[String]| {
        dialer.dial("studio", addresses, Expect::Key(key.public()), ALPN).await.unwrap_err()
    };
    let (_held, refuses) = refusing("127.0.0.1:0");
    let (_held_too, refuses_too) = refusing("127.0.0.1:0");
    let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
    let silent_at = silent.local_addr().unwrap().to_string();

    let e = dial(dialer(), &[refuses.clone(), refuses_too]).await;
    assert!(matches!(e, DialError::NotListening(_)), "{e:?}");
    let e = dial(dialer(), std::slice::from_ref(&silent_at)).await;
    assert!(matches!(e, DialError::NoAnswer(_)), "{e:?}");
    let e = dial(dialer(), &[refuses.clone(), silent_at]).await;
    assert!(matches!(e, DialError::NoAnswer(_)), "one may only be out of reach: {e:?}");
    // A daemon that has let go and still holds its port takes none now.
    let (l, _, _) = listener();
    let closer = l.closer();
    closer.close_by(tokio::time::Instant::now() + WAIT).await;
    let e = dial(dialer(), &at(&l)).await;
    assert!(matches!(e, DialError::Busy(_)), "{e:?}");
    let e = dial(dialer(), &[refuses.clone(), "no-such-host.invalid".into()]).await;
    assert!(matches!(e, DialError::Partly(_)), "{e:?}");
    let e = dial(dialer(), &["no-such-host.invalid".into()]).await;
    assert!(matches!(e, DialError::Unreachable(_)), "{e:?}");
    let no_socket = dialer().binding(Arc::new(|_| Err(std::io::Error::other("none to be had"))));
    let e = dial(no_socket, std::slice::from_ref(&refuses)).await;
    assert!(matches!(&e, DialError::Unreachable(why) if why.contains("no socket to dial from")), "{e:?}");
    // Another key answering is its own error, as ever.
    let (other, _, _) = listener();
    let e = dial(dialer(), &at(&other)).await;
    assert!(matches!(e, DialError::WrongKey(_)), "{e:?}");
    drop((l, closer));
}

/// A loopback port nothing listens on, kept so for as long as this is
/// held: a socket connected to itself takes datagrams from nobody else,
/// so the OS answers each "port unreachable", and no other process is
/// given the port meanwhile.
#[cfg(target_os = "linux")]
fn refusing(at: &str) -> (UdpSocket, String) {
    let socket = UdpSocket::bind(at).unwrap();
    let addr = socket.local_addr().unwrap();
    socket.connect(addr).unwrap();
    (socket, addr.to_string())
}

/// A machine that is up with no daemon
/// listening says so (ICMP "port unreachable"), and the dial fails on
/// that, not once its patience (the real 10 s) has run out: the failure
/// names what it heard, which a dial that timed out never does.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_dial_to_a_port_nothing_listens_on_fails_at_once_saying_so() {
    let key = DeviceKey::generate().unwrap();
    for local in ["127.0.0.1:0", "[::1]:0"] {
        let (_held, at) = refusing(local);
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).patience(WAIT * 6);
        let started = std::time::Instant::now();
        let e = dialer.dial("studio", std::slice::from_ref(&at), Expect::Key(key.public()), ALPN).await.unwrap_err();
        // Told apart from one that only timed out: its machine is up.
        let DialError::NotListening(why) = e else { panic!("expected nothing listening: {e:?}") };
        assert!(why.starts_with(&format!("can't reach studio at {at} (nothing listens there)")), "{why}");
        assert!(started.elapsed() < WAIT, "it waited {:?}", started.elapsed());
    }
}

/// A dialer connected to a listener through a relay on `local`'s
/// loopback, so the listener's machine can stop listening without the
/// listener closing anything.
#[cfg(target_os = "linux")]
struct Relayed {
    ends: Option<Ends>,
    /// The address dialed: the relay's, and where its listener is.
    at: SocketAddr,
    to: SocketAddr,
    back: Arc<tokio::net::UdpSocket>,
    /// The task that takes what the dialer sends; none while it refuses.
    up: Mutex<Option<tokio::task::JoinHandle<()>>>,
    _down: tokio::task::JoinHandle<()>,
    dialer_at: Arc<Mutex<Option<SocketAddr>>>,
    _listener: Option<Listener>,
}

#[cfg(target_os = "linux")]
impl Relayed {
    /// A keepalive every 100 ms, and an idle timeout of 60 s.
    async fn connect(local: &'static str) -> Relayed {
        let key = DeviceKey::generate().unwrap();
        let mut l =
            Listener::on(UdpSocket::bind(local).unwrap(), &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
        let to = l.local_addr();
        // Keeps `at` the relay's while it refuses (connected to itself, it
        // takes datagrams from nobody), and sends what comes back.
        let held = UdpSocket::bind(local).unwrap();
        let at = held.local_addr().unwrap();
        socket2::SockRef::from(&held).set_reuse_address(true).unwrap();
        held.connect(at).unwrap();
        held.set_nonblocking(true).unwrap();
        let held = Arc::new(tokio::net::UdpSocket::from_std(held).unwrap());
        let back = Arc::new(tokio::net::UdpSocket::bind(local).await.unwrap());
        let dialer_at = Arc::new(Mutex::new(None));
        let down = tokio::spawn({
            let (held, back, dialer_at) = (held.clone(), back.clone(), dialer_at.clone());
            async move {
                let mut buf = vec![0u8; 65536];
                while let Ok((n, _)) = back.recv_from(&mut buf).await {
                    let dialer = *dialer_at.lock().unwrap();
                    if let Some(dialer) = dialer {
                        let _ = held.send_to(&buf[..n], dialer).await;
                    }
                }
            }
        });
        let mut r = Relayed { ends: None, at, to, back, up: Mutex::new(None), _down: down, dialer_at, _listener: None };
        r.listens();
        let timers = Timers { keepalive: Duration::from_millis(100), idle_timeout: Duration::from_secs(60) };
        let dialers = Arc::new(Mutex::new(None));
        let kept = dialers.clone();
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), timers).binding(Arc::new(move |_| {
            let socket = UdpSocket::bind(local)?;
            *kept.lock().unwrap() = Some(socket.try_clone()?);
            Ok(socket)
        }));
        let at = vec![r.at.to_string()];
        let (dialed, arrived) = dialed_and_accepted(
            &dialer,
            &mut l,
            Dialed { name: "studio", addresses: &at, expect: Expect::Key(key.public()), alpn: ALPN },
        )
        .await;
        r.ends = Some(Ends { dialed, arrived, dialers: dialers.lock().unwrap().take().unwrap() });
        r._listener = Some(l);
        r
    }

    /// Its port takes datagrams (again), and passes them on.
    fn listens(&self) {
        let front = socket2::Socket::new(socket2::Domain::for_address(self.at), socket2::Type::DGRAM, None).unwrap();
        front.set_reuse_address(true).unwrap();
        front.bind(&self.at.into()).unwrap();
        front.set_nonblocking(true).unwrap();
        let front = tokio::net::UdpSocket::from_std(front.into()).unwrap();
        let (back, to, dialer_at) = (self.back.clone(), self.to, self.dialer_at.clone());
        *self.up.lock().unwrap() = Some(tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok((n, from)) = front.recv_from(&mut buf).await {
                *dialer_at.lock().unwrap() = Some(from);
                let _ = back.send_to(&buf[..n], to).await;
            }
        }));
    }

    /// Nothing is passed on, and its port refuses: as a machine whose
    /// daemon is gone answers, though the listener here lives on.
    async fn stops_listening(&self) {
        let up = self.up.lock().unwrap().take().unwrap();
        up.abort();
        let _ = up.await;
    }
}

#[cfg(target_os = "linux")]
impl std::ops::Deref for Relayed {
    type Target = Ends;
    fn deref(&self) -> &Ends {
        self.ends.as_ref().unwrap()
    }
}

/// The two ends of a relayed connection.
#[cfg(target_os = "linux")]
struct Ends {
    dialed: yori_net::quic::Connection,
    arrived: yori_net::quic::Connection,
    /// The socket the dialer dialed from, again.
    dialers: UdpSocket,
}

/// The machine a connection goes to stops
/// listening without a word (its daemon crashed). The next datagram sent
/// there (a keepalive) is answered "port unreachable", and the connection
/// says so at once, long before its idle timeout (60 s here). It doesn't
/// end on that: the answer proves nothing by itself (anyone can forge
/// one). Whoever holds the connection ends it once they know, and it then
/// says why. Over IPv4 and over IPv6.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_connection_whose_machine_stops_listening_says_so_at_once_and_ends_only_when_told() {
    for local in ["127.0.0.1:0", "[::1]:0"] {
        let r = Relayed::connect(local).await;
        let path = r.dialed.path();
        let said = tokio::time::timeout(Duration::from_millis(500), path.said_not_listening());
        assert!(said.await.is_err(), "{local}: said of a machine that listens");

        r.stops_listening().await;
        tokio::time::timeout(WAIT, path.said_not_listening()).await.expect("said well before the idle timeout");
        // Its keepalives are refused one after another, and it stays open.
        assert!(tokio::time::timeout(Duration::from_millis(500), r.dialed.closed()).await.is_err(), "{local}: ended");
        assert_eq!(r.dialed.ended(), None);

        path.end_not_running();
        let ended = tokio::time::timeout(WAIT, r.dialed.closed()).await.unwrap();
        assert_eq!(ended, Ended::NotRunning, "{local}");
        assert_eq!(ended.to_string(), "nothing listens there any more: its daemon isn't running");
        assert_eq!(path.closed().await, Ended::NotRunning);
    }
}

/// A "port unreachable" that isn't true (forged, or from a machine that
/// listens again a moment later) ends nothing: the connection says it
/// heard one, and carries on.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_port_unreachable_for_a_connection_whose_machine_lives_ends_nothing() {
    let r = Relayed::connect("127.0.0.1:0").await;
    let path = r.dialed.path();
    let (mut send, mut recv) = r.dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let (mut back, mut from_dialer) = r.arrived.accept_stream(WAIT).await.unwrap();
    let mut buf = [0u8; 5];
    from_dialer.read_exact(&mut buf).await.unwrap();

    r.stops_listening().await;
    tokio::time::timeout(WAIT, path.said_not_listening()).await.expect("said");
    r.listens();
    assert_eq!(r.dialed.ended(), None);
    // And it still carries bytes both ways.
    send.write_all(b"again").await.unwrap();
    from_dialer.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"again");
    back.write_all(b"there").await.unwrap();
    recv.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"there");
    assert_eq!(r.dialed.ended(), None);
}

/// A connection this end closed ended as closed here, though its machine
/// answers the close itself "port unreachable" a moment later.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_connection_closed_here_ended_so_though_its_machine_refuses_the_close() {
    let r = Relayed::connect("127.0.0.1:0").await;
    r.stops_listening().await;
    r.dialed.close();
    assert_eq!(r.dialed.closed().await, Ended::Closed);
    // The close went to a port that refuses, and its keepalives before it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(r.dialed.ended(), Some(Ended::Closed));
}

/// Asking the OS for a socket's ICMP errors also makes each one the
/// error of the socket's next plain read or write, ahead of a datagram
/// that waits (`platform/icmp.rs`). The transport has to read on: a
/// connection whose socket is told errors that aren't about its machine
/// (here "port unreachable" for another address, sent from the same
/// socket, a hundred of them) goes on carrying bytes, and doesn't end.
/// Today that is quinn's doing (its tokio socket reads again after any
/// error); this holds an upgrade of it to that.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_connection_goes_on_while_errors_for_another_address_arrive() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let r = Relayed::connect("127.0.0.1:0").await;
    let (mut send, mut recv) = r.dialed.open_stream().await.unwrap();
    send.write_all(b"x").await.unwrap();
    let (mut back, _from_dialer) = r.arrived.accept_stream(WAIT).await.unwrap();
    // The other machine keeps writing, as a terminal's output does.
    let writer = tokio::spawn(async move {
        let chunk = vec![7u8; 4096];
        while back.write_all(&chunk).await.is_ok() {
            tokio::task::yield_now().await;
        }
    });
    let read = Arc::new(AtomicUsize::new(0));
    let reader = tokio::spawn({
        let read = read.clone();
        async move {
            let mut buf = vec![0u8; 65536];
            while let Ok(n @ 1..) = recv.read(&mut buf).await {
                read.fetch_add(n, Ordering::Relaxed);
            }
        }
    });
    let (_held, elsewhere) = refusing("127.0.0.1:0");
    let elsewhere: SocketAddr = elsewhere.parse().unwrap();
    let mut most_between = 0;
    for _ in 0..100 {
        let before = read.load(Ordering::Relaxed);
        send_past_a_pending_error(&r.dialers, b"anyone?", elsewhere);
        tokio::time::sleep(Duration::from_millis(5)).await;
        most_between = most_between.max(read.load(Ordering::Relaxed) - before);
    }
    assert!(most_between > 0, "nothing was read while the errors came");
    // And after them: still open, still carrying.
    let before = read.load(Ordering::Relaxed);
    let until = std::time::Instant::now() + WAIT;
    while read.load(Ordering::Relaxed) == before {
        assert!(std::time::Instant::now() < until, "the connection carries nothing any more");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(r.dialed.ended(), None);
    writer.abort();
    reader.abort();
}

/// Send `datagram` from `socket` to `to`. The socket's pending error (the
/// "port unreachable" an earlier datagram brought back, which the OS
/// gives once to whichever read or write of the socket comes next) may be
/// handed to this send rather than to the transport's next read, when the
/// transport hasn't read since it came: then nothing was sent, and it is
/// sent again.
#[cfg(target_os = "linux")]
fn send_past_a_pending_error(socket: &UdpSocket, datagram: &[u8], to: SocketAddr) {
    loop {
        match socket.send_to(datagram, to) {
            Ok(_) => return,
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
            Err(e) => panic!("sending to {to}: {e}"),
        }
    }
}
