//! A relay that stops answering a dialer's place: a NAT in front of the
//! dialer forgets its mapping, so what the place's socket sends reaches the
//! relay from a source the relay drops, and the relay's answers miss the
//! mapping. The machine sees nothing change; only the relay's silence says it.
//! The place takes its connection over from a fresh socket, and the session
//! on it goes on, every number typed arriving once and in order.

use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{WAIT, on_loopback, until};
use crate::relayed::{accept, go_to, listener, through};
use crate::typing::Typing;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use std::io::IoSliceMut;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Timers};
use yori_test_relay::TestRelay;

#[tokio::test]
async fn a_place_whose_mapping_a_nat_forgets_takes_its_relay_over_from_a_fresh_socket_losing_nothing() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let relay_udp = relay.udp_addr();
    let (mut listener, key, _) = listener(Timers::default());
    go_to(&listener, relay.at()).await;
    let sockets: Arc<Mutex<Vec<Arc<Forgotten>>>> = Arc::default();
    let making = sockets.clone();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).telling(on_loopback()).placing(
        Arc::new(move |ip| {
            let socket = std::net::UdpSocket::bind((ip, 0))?;
            let udp =
                quinn::default_runtime().ok_or_else(|| std::io::Error::other("no runtime"))?.wrap_udp_socket(socket)?;
            let socket = Arc::new(Forgotten { udp, relay: relay_udp, forgotten: AtomicBool::new(false) });
            making.lock().unwrap().push(socket.clone());
            Ok(socket as Arc<dyn AsyncUdpSocket>)
        }),
    );
    let dialed = dialer.dial_through("studio", &[], &through(relay.at(), &key), ALPN).await.unwrap();
    let (mut send, recv_back) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let arrived = accept(&mut listener).await;
    let (mut send_back, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
    recv.read_exact(&mut [0u8; 5]).await.unwrap();
    let echoing = tokio::spawn(async move { tokio::io::copy(&mut recv, &mut send_back).await });
    let typing = Typing::start(send, recv_back);
    typing.reads_past(typing.written() + 5).await;

    let first = sockets.lock().unwrap()[0].clone();
    first.forgotten.store(true, Ordering::Relaxed);
    until("the place takes its relay over from a fresh socket", || sockets.lock().unwrap().len() > 1).await;
    typing.reads_past(typing.written() + 5).await;
    assert!(dialed.ended().is_none(), "the session ended: {:?}", dialed.ended());
    assert!(!echoing.is_finished());
}

/// A place's socket behind a NAT that may forget its mapping: once it has,
/// nothing it sends reaches the relay and nothing the relay sends reaches
/// it.
#[derive(Debug)]
struct Forgotten {
    udp: Arc<dyn AsyncUdpSocket>,
    relay: SocketAddr,
    forgotten: AtomicBool,
}

impl AsyncUdpSocket for Forgotten {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.udp.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> std::io::Result<()> {
        if self.forgotten.load(Ordering::Relaxed) && transmit.destination == self.relay {
            return Ok(());
        }
        self.udp.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<std::io::Result<usize>> {
        loop {
            let heard = std::task::ready!(self.udp.poll_recv(cx, bufs, meta))?;
            if !self.forgotten.load(Ordering::Relaxed) {
                return Poll::Ready(Ok(heard));
            }
            // What the relay sent misses the mapping; the rest comes on.
            let mut kept = 0;
            for at in 0..heard {
                if meta[at].addr == self.relay {
                    continue;
                }
                if kept != at {
                    let (front, back) = bufs.split_at_mut(at);
                    front[kept][..meta[at].len].copy_from_slice(&back[0][..meta[at].len]);
                    meta[kept] = meta[at];
                }
                kept += 1;
            }
            if kept > 0 {
                return Poll::Ready(Ok(kept));
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.udp.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.udp.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.udp.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.udp.may_fragment()
    }
}
