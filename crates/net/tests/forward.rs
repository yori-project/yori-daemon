//! The forward connection over loopback: a dialer's stream reaches a port
//! on the machine's loopback, `127.0.0.1` or `::1`, and carries a TCP
//! connection both ways, each half-close as it came; a port nothing
//! listens on is refused at once, so the dialer's TCP connection is reset;
//! a reset at either end resets the other; the machine takes more than
//! one stream only once it lets the forwards in; a forward connection
//! goes through a relay as any connection does; and its congestion
//! control yields at both ends, where a terminal's connection's never does,
//! each end of either asking the other for each packet acknowledged at once.

use crate::dialing::{Dialed, dialed_and_accepted};
use crate::relay_support::TestRelayExt as _;
use crate::relayed::{go_to, through};
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use yori_net::DeviceKey;
use yori_net::quic::forward::{NotOpened, Refusal, carry};
use yori_net::quic::{ALPN, ALPN_FORWARD_1, Alpn, Connection, Dialer, Listener, Timers};
use yori_net::tls::Expect;
use yori_test_relay::TestRelay;

const WAIT: Duration = Duration::from_secs(10);

/// A machine's forward connection and its device's: the device's end
/// first, then the machine's, its forwards let in, and the machine's
/// listener, which its connection lives on while it is kept.
async fn forward_connection() -> (Connection, Connection, Listener) {
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut listener = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let addresses = vec![listener.local_addr().to_string()];
    let to = Dialed { name: "studio", addresses: &addresses, expect: Expect::Key(key.public()), alpn: ALPN_FORWARD_1 };
    let (device, machine) = dialed_and_accepted(&dialer, &mut listener, to).await;
    assert_eq!(machine.alpn(), Alpn::Forward(yori_proto::major::Major::One));
    machine.let_forwards_in();
    (device, machine, listener)
}

/// The machine's end: each stream taken to its port and carried.
fn serve(machine: Connection) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Ok(opening) = machine.accept_forward().await {
            tokio::spawn(async move {
                if let Ok((tcp, stream)) = opening.connect().await {
                    let _ = carry(tcp, stream).await;
                }
            });
        }
    })
}

/// A TCP connection of a program on the device, carried to `port` on the
/// machine: the program's end.
async fn program_reaching(device: &Connection, port: u16) -> TcpStream {
    let here = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let program = TcpStream::connect(here.local_addr().unwrap()).await.unwrap();
    let (tcp, _) = here.accept().await.unwrap();
    let stream = device.open_forward(port).await.unwrap();
    tokio::spawn(carry(tcp, stream));
    program
}

/// A server on `at` that reads a request to its end and answers it
/// upper-cased, then closes.
async fn shouting_server(at: SocketAddr) -> u16 {
    let server = TcpListener::bind(at).await.unwrap();
    let port = server.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = server.accept().await {
            tokio::spawn(async move {
                let mut asked = Vec::new();
                tcp.read_to_end(&mut asked).await.unwrap();
                tcp.write_all(&asked.to_ascii_uppercase()).await.unwrap();
            });
        }
    });
    port
}

/// `program` asks `request`, half-closes, and reads the answer to its end.
async fn asks(mut program: TcpStream, request: &[u8]) -> Vec<u8> {
    program.write_all(request).await.unwrap();
    program.shutdown().await.unwrap();
    let mut answer = Vec::new();
    tokio::time::timeout(WAIT, program.read_to_end(&mut answer)).await.expect("no answer").unwrap();
    answer
}

#[tokio::test]
async fn a_tcp_connection_reaches_a_server_on_either_loopback_address_with_each_half_close_carried() {
    let (device, machine, _listener) = forward_connection().await;
    let _serving = serve(machine);
    let v4 = shouting_server("127.0.0.1:0".parse().unwrap()).await;
    let answer = asks(program_reaching(&device, v4).await, b"hello").await;
    assert_eq!(answer, b"HELLO");
    // A server on `::1` alone.
    let v6 = shouting_server("[::1]:0".parse().unwrap()).await;
    let big = vec![b'a'; 3 << 20];
    let answer = asks(program_reaching(&device, v6).await, &big).await;
    assert!(answer.len() == big.len() && answer.iter().all(|b| *b == b'A'), "carried whole");
}

#[tokio::test]
async fn a_port_nothing_listens_on_is_refused_at_once_and_the_programs_connection_reset() {
    let (device, machine, _listener) = forward_connection().await;
    let _serving = serve(machine);
    let nobody = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = nobody.local_addr().unwrap().port();
    drop(nobody);
    let mut stream = device.open_forward(port).await.unwrap();
    let answered = tokio::time::timeout(WAIT, stream.answered()).await.expect("no answer");
    assert_eq!(answered, Err(NotOpened::Refused(Refusal::NotListening)));
    // A program's TCP connection, its bytes already going as the machine
    // refuses: the refusal is what carrying it says, and the program's
    // connection is reset.
    let here = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut program = TcpStream::connect(here.local_addr().unwrap()).await.unwrap();
    program.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let (tcp, _) = here.accept().await.unwrap();
    let carried = carry(tcp, device.open_forward(port).await.unwrap());
    let carried = tokio::time::timeout(WAIT, carried).await.expect("not refused at once");
    assert_eq!(carried, Err(NotOpened::Refused(Refusal::NotListening)));
    let mut got = [0; 1];
    let read = tokio::time::timeout(WAIT, program.read(&mut got)).await.expect("not reset at once");
    assert_eq!(read.map_err(|e| e.kind()), Err(std::io::ErrorKind::ConnectionReset));
}

#[tokio::test]
async fn a_server_that_resets_its_connection_resets_the_programs() {
    let (device, machine, _listener) = forward_connection().await;
    let _serving = serve(machine);
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let mut program = program_reaching(&device, port).await;
    program.write_all(b"x").await.unwrap();
    let (tcp, _) = tokio::time::timeout(WAIT, server.accept()).await.unwrap().unwrap();
    tcp.set_zero_linger().unwrap();
    drop(tcp);
    let mut got = [0; 1];
    let read = tokio::time::timeout(WAIT, program.read(&mut got)).await.expect("the reset never came");
    assert_eq!(read.map_err(|e| e.kind()), Err(std::io::ErrorKind::ConnectionReset));
}

#[tokio::test]
async fn a_tcp_connection_whose_server_neither_reads_nor_writes_ends_with_its_forward_connection() {
    let (device, machine, _listener) = forward_connection().await;
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let mut program = program_reaching(&device, port).await;
    let opening = tokio::time::timeout(WAIT, machine.accept_forward()).await.unwrap().unwrap();
    let (tcp, stream) = opening.connect().await.unwrap();
    let machines_end = tokio::spawn(carry(tcp, stream));
    // The server takes the connection and reads nothing: what the program
    // sends fills every window and buffer on the way, until the machine's
    // end waits to write to the server, and nothing comes the other way.
    let (_stalled, _) = tokio::time::timeout(WAIT, server.accept()).await.unwrap().unwrap();
    tokio::spawn(async move {
        let chunk = vec![0; 1 << 20];
        while program.write_all(&chunk).await.is_ok() {}
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Closed at the machine, as its daemon closes one whose key is an
    // owner no more.
    machine.close();
    let ended = tokio::time::timeout(WAIT, machines_end).await;
    assert!(ended.is_ok(), "the machine's end still carries a TCP connection on a forward connection that ended");
}

#[tokio::test]
async fn a_tcp_connection_given_up_midway_is_reset_at_both_ends_never_finished() {
    let (device, machine, _listener) = forward_connection().await;
    let _serving = serve(machine);
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let here = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut program = TcpStream::connect(here.local_addr().unwrap()).await.unwrap();
    let (tcp, _) = here.accept().await.unwrap();
    let carrying = tokio::spawn(carry(tcp, device.open_forward(port).await.unwrap()));
    program.write_all(b"x").await.unwrap();
    let (mut at_server, _) = tokio::time::timeout(WAIT, server.accept()).await.unwrap().unwrap();
    let mut got = [0; 1];
    at_server.read_exact(&mut got).await.unwrap();
    // The device gives it up (its forward stopped): a download cut short
    // must never look complete, at either end.
    carrying.abort();
    let read = tokio::time::timeout(WAIT, program.read(&mut got)).await.expect("the program was told nothing");
    assert_eq!(read.map_err(|e| e.kind()), Err(std::io::ErrorKind::ConnectionReset), "the program's end");
    let read = tokio::time::timeout(WAIT, at_server.read(&mut got)).await.expect("the server was told nothing");
    assert_eq!(read.map_err(|e| e.kind()), Err(std::io::ErrorKind::ConnectionReset), "the server's end");
}

#[tokio::test]
async fn many_tcp_connections_go_at_once_only_once_the_machine_lets_the_forwards_in() {
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut listener = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let addresses = vec![listener.local_addr().to_string()];
    let to = Dialed { name: "studio", addresses: &addresses, expect: Expect::Key(key.public()), alpn: ALPN_FORWARD_1 };
    let (device, machine) = dialed_and_accepted(&dialer, &mut listener, to).await;
    let port = shouting_server("127.0.0.1:0".parse().unwrap()).await;
    let _first = device.open_forward(port).await.unwrap();
    let second = tokio::time::timeout(Duration::from_millis(500), device.open_forward(port)).await;
    assert!(second.is_err(), "a second stream before the machine let the forwards in");
    machine.let_forwards_in();
    let _serving = serve(machine);
    let programs = (0..8).map(|_| program_reaching(&device, port));
    let answers = futures_util::future::join_all(programs.map(|p| async { asks(p.await, b"many").await })).await;
    assert!(answers.iter().all(|a| a == b"MANY"));
}

#[tokio::test]
async fn a_forward_connection_goes_through_a_relay() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = crate::relayed::listener(Timers::default());
    go_to(&l, relay.at()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let device = dialer.dial_through("studio", &[], &through(relay.at(), &studio), ALPN_FORWARD_1).await.unwrap();
    let machine = crate::relayed::accept(&mut l).await;
    assert_eq!(machine.alpn(), Alpn::Forward(yori_proto::major::Major::One));
    machine.let_forwards_in();
    let _serving = serve(machine);
    let port = shouting_server("127.0.0.1:0".parse().unwrap()).await;
    let answer = asks(program_reaching(&device, port).await, b"relayed").await;
    assert_eq!(answer, b"RELAYED");
}

/// A download's sender is the machine's end, whose controller is chosen
/// only once its handshake names the protocol; an upload's is the
/// device's. A terminal's connection to the same listener keeps the usual
/// one.
#[tokio::test]
async fn both_ends_of_a_forward_connection_yield_and_a_terminals_connection_never_does() {
    let ((device, machine), (typing, echoing), _listener) = forward_and_terminal().await;
    assert!(device.yields(), "the device's end, which sends an upload");
    assert!(machine.yields(), "the machine's end, which sends a download");
    assert!(!typing.yields() && !echoing.yields(), "a terminal's connection yields at neither end");
}

/// Each end of every connection asks the other to acknowledge each packet
/// at once (QUIC's acknowledgement frequency extension), which a forward
/// connection's controller needs, and a listener can't ask of forward
/// connections alone.
#[tokio::test]
async fn every_connection_asks_at_both_ends_for_each_packet_acknowledged_at_once() {
    let ((device, machine), (typing, echoing), _listener) = forward_and_terminal().await;
    for (end, connection) in [("device", &device), ("machine", &machine), ("typing", &typing), ("echoing", &echoing)] {
        let asked = connection.path().stats().frame_rx.ack_frequency;
        assert!(asked > 0, "the {end}'s end was asked to acknowledge each packet at once");
    }
}

/// A forward connection and a terminal's to one machine's listener, the
/// device's end of each first, each having carried a byte each way.
async fn forward_and_terminal() -> ((Connection, Connection), (Connection, Connection), Listener) {
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut listener = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let addresses = vec![listener.local_addr().to_string()];
    let dialed = |alpn| Dialed { name: "studio", addresses: &addresses, expect: Expect::Key(key.public()), alpn };
    let forward = dialed_and_accepted(&dialer, &mut listener, dialed(ALPN_FORWARD_1)).await;
    a_byte_each_way(&forward.0, &forward.1).await;
    let terminal = dialed_and_accepted(&dialer, &mut listener, dialed(ALPN)).await;
    a_byte_each_way(&terminal.0, &terminal.1).await;
    (forward, terminal, listener)
}

/// A byte each way on a stream the dialing end opens: each end has sent
/// something and had it acknowledged.
async fn a_byte_each_way(dialing: &Connection, accepting: &Connection) {
    let (mut send, mut recv) = dialing.open_stream().await.unwrap();
    send.write_all(b"?").await.unwrap();
    let (mut back, mut read) = accepting.accept_stream(WAIT).await.unwrap();
    let mut byte = [0; 1];
    read.read_exact(&mut byte).await.unwrap();
    back.write_all(b"!").await.unwrap();
    recv.read_exact(&mut byte).await.unwrap();
}
