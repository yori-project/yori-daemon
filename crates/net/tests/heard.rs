//! What a connection counts as hearing its peer: only what the peer itself
//! sent. A relay, or anything else on the way, that replays the peer's
//! packets or sends packets of its own to the connection's address is
//! never heard, so it can't keep a connection whose peer has gone looking
//! alive (`Hearing`, and so "isn't answering", follow [`Path::heard`]).

use crate::dialing::{Dialed, dialed_and_accepted};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::UdpSocket;
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Listener, Timers};
use yori_net::tls::Expect;

/// How many packets the meddler plays to the dialer.
const PLAYED: usize = 20;

/// Between two of them.
const EVERY: Duration = Duration::from_millis(10);

/// Long enough for what the listener sent before the cut to arrive.
const SETTLE: Duration = Duration::from_millis(300);

#[tokio::test]
async fn packets_replayed_or_injected_on_the_way_are_never_heard() {
    let key = DeviceKey::generate().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut listener = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let meddler = Meddler::between(listener.local_addr()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let addresses = vec![meddler.at.to_string()];
    let to = Dialed { name: "studio", addresses: &addresses, expect: Expect::Key(key.public()), alpn: ALPN };
    let (dialed, _arrived) = dialed_and_accepted(&dialer, &mut listener, to).await;

    // Nothing the listener sends reaches the dialer from now on.
    meddler.cuts_the_way_back();
    tokio::time::sleep(SETTLE).await;
    let path = dialed.path();
    let before = path.heard();

    // The listener's last packet played again, and packets with its header
    // and bytes of the meddler's own.
    for n in 0..PLAYED {
        meddler.plays(n % 2 == 0).await;
        tokio::time::sleep(EVERY).await;
    }
    tokio::time::sleep(SETTLE).await;
    assert_eq!(path.heard(), before, "packets the listener didn't send now were taken as heard from it");
}

/// A forwarder between a dialer and a listener that can stop passing the
/// listener's packets and play the dialer packets of its own instead.
struct Meddler {
    at: SocketAddr,
    front: Arc<UdpSocket>,
    /// Whether the listener's packets still reach the dialer.
    passing: Arc<std::sync::atomic::AtomicBool>,
    /// The listener's last packet, and the dialer's address.
    last: Arc<Mutex<(Vec<u8>, Option<SocketAddr>)>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Meddler {
    async fn between(listener: SocketAddr) -> Meddler {
        use std::sync::atomic::{AtomicBool, Ordering};
        let target = SocketAddr::from((Ipv4Addr::LOCALHOST, listener.port()));
        let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let back = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let passing = Arc::new(AtomicBool::new(true));
        let last: Arc<Mutex<(Vec<u8>, Option<SocketAddr>)>> = Arc::default();
        let at = front.local_addr().unwrap();
        let (f, b, l) = (front.clone(), back.clone(), last.clone());
        let up = tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok((n, from)) = f.recv_from(&mut buf).await {
                l.lock().unwrap().1 = Some(from);
                let _ = b.send_to(&buf[..n], target).await;
            }
        });
        let (f, b, l, p) = (front.clone(), back, last.clone(), passing.clone());
        let down = tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok((n, _)) = b.recv_from(&mut buf).await {
                if !p.load(Ordering::Relaxed) {
                    continue;
                }
                let to = {
                    let mut last = l.lock().unwrap();
                    last.0 = buf[..n].to_vec();
                    last.1
                };
                if let Some(to) = to {
                    let _ = f.send_to(&buf[..n], to).await;
                }
            }
        });
        Meddler { at, front, passing, last, tasks: vec![up, down] }
    }

    /// From now on nothing the listener sends reaches the dialer.
    fn cuts_the_way_back(&self) {
        self.passing.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Play the dialer the listener's last packet again (`replayed`), or
    /// one with its header and the rest bytes of the meddler's own.
    async fn plays(&self, replayed: bool) {
        let (mut packet, to) = self.last.lock().unwrap().clone();
        let to = to.expect("the dialer has sent");
        assert!(!packet.is_empty(), "the listener has sent");
        if !replayed {
            // A short header's first byte and the connection id after it.
            let header = packet.len().min(9);
            packet[header..].iter_mut().enumerate().for_each(|(i, byte)| *byte = (i as u8).wrapping_mul(31));
        }
        self.front.send_to(&packet, to).await.unwrap();
    }
}

impl Drop for Meddler {
    fn drop(&mut self) {
        self.tasks.iter().for_each(tokio::task::JoinHandle::abort);
    }
}
