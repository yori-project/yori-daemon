//! Test relays for machines whose network blocks one of the two
//! transports: UDP that never answers, or TCP that is refused. Each holds
//! a port of the test's own beside the relay's, and picks others while
//! one was taken meanwhile.

use crate::{Options, TestRelay, anywhere};
use anyhow::Result;
use std::net::{SocketAddr, TcpListener, UdpSocket};

/// How many times a relay with a port held for it is started on other
/// ports, when the ones picked were taken meanwhile.
const PORT_TRIES: usize = 16;

impl TestRelay {
    /// A relay for machines whose network lets no UDP through: at its TCP
    /// port's number, UDP is the socket that comes back, which never
    /// answers. (Its own UDP is on another port.)
    pub async fn where_udp_is_blocked() -> (TestRelay, UdpSocket) {
        tokio::task::spawn_blocking(|| {
            for _ in 0..PORT_TRIES {
                let silent = UdpSocket::bind(anywhere()).unwrap();
                let options = Options { tcp_at: Some(silent.local_addr().unwrap()), ..Options::default() };
                if let Ok(relay) = TestRelay::started_once(options) {
                    return (relay, silent);
                }
            }
            panic!("no port was free for both a silent UDP socket and the relay's TCP");
        })
        .await
        .unwrap()
    }

    /// A relay whose limits file holds `limits`, whose UDP is at a port
    /// where TCP is refused: a machine that knows it by that port is
    /// answered over UDP alone. What holds that port for TCP comes back with
    /// it, bound and not listening, so nothing beside the test takes it.
    pub async fn where_tcp_is_closed(limits: &str) -> (TestRelay, tokio::net::TcpSocket) {
        let limits = limits.to_string();
        tokio::task::spawn_blocking(move || {
            for _ in 0..PORT_TRIES {
                let refusing = tokio::net::TcpSocket::new_v4().unwrap();
                refusing.bind(anywhere()).unwrap();
                let tcp = TcpListener::bind(anywhere()).unwrap().local_addr().unwrap();
                let listen = Some(refusing.local_addr().unwrap());
                let options = Options { listen, tcp_at: Some(tcp), limits: Some(limits.clone()), ..Options::default() };
                if let Ok(relay) = TestRelay::started_once(options) {
                    return (relay, refusing);
                }
            }
            panic!("no ports were free for the relay beside the TCP one held");
        })
        .await
        .unwrap()
    }

    /// A relay whose TCP is at `port` on 127.0.0.1, with its UDP on another:
    /// what takes UDP at `port` is the test's. Refused if `port` is taken.
    pub async fn with_tcp_at(port: u16) -> Result<TestRelay> {
        TestRelay::try_with(Options { tcp_at: Some(SocketAddr::new(anywhere().ip(), port)), ..Options::default() })
            .await
    }
}
