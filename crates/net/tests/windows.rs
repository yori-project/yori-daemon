//! What a connection lets its other end send that it hasn't read: each
//! stream's receive window and the connection's. The accepting end of any
//! connection holds a stream's window, as its dialing end does on the
//! client protocol, whatever it carries, though its stream window is set
//! before its handshake names that; a forward connection's machine end
//! widens it once it lets the forwards in. Asking either end for an
//! acknowledgement after an outage leaves the windows as they are.

use crate::dialing::{Dialed, dialed_and_accepted};
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, ALPN_FORWARD_1, Connection, Dialer, Listener, STREAM_WINDOW, Timers, forward};

const WAIT: Duration = Duration::from_secs(10);

/// How long a write may wait before the stream counts as stalled on its
/// window: writes within it go into quinn's buffers at once.
const STALLED: Duration = Duration::from_millis(500);

/// What a write at a time offers.
const CHUNK: usize = 64 << 10;

#[tokio::test]
async fn a_forward_connection_asked_for_an_acknowledgement_keeps_its_windows() {
    let (device, machine, _listener) = dialed_and_accepted_on(ALPN_FORWARD_1).await;
    machine.let_forwards_in();
    // As its controller asks after an outage.
    machine.path().probe();
    // What the machine gave before is used up first: a window shrunk to
    // the client protocol's would show only in what it gives after.
    let used = u64::from(forward::CONNECTION_WINDOW - forward::STREAM_WINDOW / 2);
    sent_and_read(&device, &machine, used).await;
    assert_eq!(held_unread(&device, &machine).await, u64::from(forward::STREAM_WINDOW));
}

#[tokio::test]
async fn a_connection_s_accepting_end_holds_a_stream_s_window_unread_until_it_lets_forwards_in() {
    let (dialing, accepting, _listener) = dialed_and_accepted_on(ALPN).await;
    assert_eq!(held_unread(&dialing, &accepting).await, u64::from(STREAM_WINDOW), "the client protocol");
    let (dialing, accepting, _listener) = dialed_and_accepted_on(ALPN).await;
    // The probe's `MAX_DATA` is a byte more, held back from the credit
    // given once something is read.
    accepting.path().probe();
    let probed = held_unread(&dialing, &accepting).await;
    assert_eq!(probed, u64::from(STREAM_WINDOW) + 1, "asked for an acknowledgement");
    let (device, machine, _listener) = dialed_and_accepted_on(ALPN_FORWARD_1).await;
    assert_eq!(held_unread(&device, &machine).await, u64::from(STREAM_WINDOW), "a forward connection not let in");
    machine.let_forwards_in();
    assert_eq!(held_unread(&device, &machine).await, u64::from(forward::STREAM_WINDOW), "let in");
}

/// A connection on `alpn` to a listener of its own: the dialer's end, the
/// listener's, and the listener, which the connection lives on.
async fn dialed_and_accepted_on(alpn: &[u8]) -> (Connection, Connection, Listener) {
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut listener = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).offering_legacy();
    let addresses = vec![listener.local_addr().to_string()];
    let to = Dialed { name: "studio", addresses: &addresses, expect: yori_net::tls::Expect::Key(key.public()), alpn };
    let (dialing, accepting) = dialed_and_accepted(&dialer, &mut listener, to).await;
    (dialing, accepting, listener)
}

/// `bytes` sent by `dialing` on a stream of its own, all read by
/// `accepting`.
async fn sent_and_read(dialing: &Connection, accepting: &Connection, bytes: u64) {
    let (mut send, _recv) = dialing.open_stream().await.unwrap();
    let sending = async {
        let chunk = vec![0; CHUNK];
        for _ in 0..bytes / CHUNK as u64 {
            send.write_all(&chunk).await.unwrap();
        }
        send.shutdown().await.unwrap();
    };
    let reading = async {
        let (_back, mut read) = accepting.accept_stream(WAIT).await.unwrap();
        let mut sink = Vec::new();
        read.read_to_end(&mut sink).await.unwrap();
        sink.len() as u64
    };
    let ((), read) = tokio::time::timeout(4 * WAIT, async { tokio::join!(sending, reading) }).await.expect("sent");
    assert_eq!(read, bytes);
}

/// What `dialing` may write on a stream of its own that `accepting` takes
/// but never reads: the window it is given.
async fn held_unread(dialing: &Connection, accepting: &Connection) -> u64 {
    let (mut send, _recv) = dialing.open_stream().await.unwrap();
    send.write_all(b"?").await.unwrap();
    let _taken = accepting.accept_stream(WAIT).await.unwrap();
    let chunk = vec![0; CHUNK];
    let mut written = 1;
    while let Ok(wrote) = tokio::time::timeout(STALLED, send.write(&chunk)).await {
        written += wrote.unwrap() as u64;
    }
    written
}
