//! Forwards between two daemons in this process, a laptop's home dialing
//! the studio as an owner of it: a forward listens at both of the
//! laptop's loopback addresses and nowhere else, as every daemon's does;
//! the TCP connection it tries its port with as it opens ends as a client
//! with nothing to say ends one, never with a reset, whether or not its
//! server greets it, and reads little of a server that streams before it
//! resets it;
//! a forward stopped resets its TCP connections at both ends, so a cut
//! download never looks complete; a machine removed from the home ends its
//! forwards; a forward is never opened or stopped while the daemon hands
//! over, nor asked for over the network; and a key that is an owner of
//! the studio no more has its forward connection closed at once, every
//! TCP connection on it reset, its server's end too even where that
//! server reads nothing. Whether a forward's port listens is found as the
//! machine answers each TCP connection, however long that one lasts.

use super::*;
use crate::support::eventually;
use crate::support::hand_over::{hand_over, successor};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::AsyncReadExt as _;
use tokio::net::{TcpListener, TcpStream};
use yori_daemon::network::OnTheNetwork;
use yori_proto::Gives;
use yori_proto::forwards::{ForwardAsk, ForwardInfo, ForwardTold};

/// How long a program sends nothing more before what it sends is taken to
/// be held up all the way to its server: longer than the forward
/// connection's pauses to recover what it lost on the way.
const STALLED: Duration = Duration::from_secs(1);

/// How long a server streaming into the try a forward opens with may go
/// on: well under the 10 s a quiet server is given to close.
const STREAMED_AT_MOST: Duration = Duration::from_secs(3);

/// What the forwarded server answers every TCP connection with.
const PAGE: &[u8] = b"the studio's page";

/// A laptop's daemon, whose home dials the studio as `"studio"`, an owner
/// of it, and the studio's, listening on the network.
struct Home {
    _laptop: Arc<Daemon>,
    at_laptop: One,
    _studio: Arc<Daemon>,
    at_studio: One,
    _on: OnTheNetwork,
    _homes: (Scratch, Scratch),
}

async fn a_laptop_and_its_studio() -> Home {
    let homes = (Scratch::new(), Scratch::new());
    let (laptop, studio) = (daemon_in(&homes.0).await, daemon_in(&homes.1).await);
    let on = studio.listen_on_the_network();
    let (mut at_laptop, mut at_studio) = (One::owner(&laptop).await, One::owner(&studio).await);
    let laptop_key = key_of(&mut at_laptop).await;
    let trusted = at_studio.ask(|id| ClientMsg::TrustAdd { id, key: laptop_key, name: "laptop".into() }).await;
    assert!(matches!(trusted, ServerMsg::Trusted { .. }), "{trusted:?}");
    let (key, addresses) = (key_of(&mut at_studio).await, listening(&mut at_studio).await);
    let add =
        |id| ClientMsg::MachineAdd { id, key, name: "studio".into(), addresses, gives: Gives::Owner, let_in_by: None };
    let added = at_laptop.ask(add).await;
    assert!(matches!(added, ServerMsg::MachineAdded { .. }), "{added:?}");
    Home { _laptop: laptop, at_laptop, _studio: studio, at_studio, _on: on, _homes: homes }
}

async fn key_of(one: &mut One) -> [u8; 32] {
    match one.ask(|id| ClientMsg::Key { id, new: false }).await {
        ServerMsg::Key { key, .. } => key.key,
        other => panic!("{other:?}"),
    }
}

/// Where the daemon `one` is connected to listens on the network, once it
/// does.
async fn listening(one: &mut One) -> Vec<String> {
    let listening = eventually(WAIT, async || match one.ask(|id| ClientMsg::Net { id }).await {
        ServerMsg::Net { net, .. } if !net.listening.is_empty() => Ok(net.listening),
        other => Err(other),
    });
    listening.await.unwrap_or_else(|last| panic!("never listened: {last:?}"))
}

/// `Forward` of `port` on the studio, as asked on the laptop: its answer.
async fn forward(one: &mut One, port: u16) -> ServerMsg {
    one.ask(|id| ClientMsg::Forwarding(ForwardAsk::Forward { id, machine: "studio".into(), port, local: None })).await
}

/// As [`forward`], forwarded.
async fn forwarded(one: &mut One, port: u16) -> ForwardInfo {
    match forward(one, port).await {
        ServerMsg::Forwarding(ForwardTold::Forwarded { forward, .. }) => forward,
        other => panic!("{other:?}"),
    }
}

async fn stop(one: &mut One, port: u16) -> ServerMsg {
    one.ask(|id| ClientMsg::Forwarding(ForwardAsk::StopForward { id, machine: "studio".into(), port })).await
}

/// What a request was refused with.
fn refused(answer: &ServerMsg) -> &str {
    match answer {
        ServerMsg::Error { message, .. } => message,
        other => panic!("not refused: {other:?}"),
    }
}

/// A server on the studio's loopback that answers each TCP connection
/// with [`PAGE`], then closes it: its port.
async fn a_web_server() -> u16 {
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = server.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = server.accept().await {
            tokio::spawn(async move { tcp.write_all(PAGE).await });
        }
    });
    port
}

/// A server on the studio's loopback that takes connections and does
/// nothing with them, until the test does.
async fn a_server_taking_connections() -> (TcpListener, u16) {
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = server.local_addr().unwrap().port();
    (server, port)
}

/// `Forward` of `server`'s port, past the TCP connection the forward
/// tried it with as it opened: the next `server` takes is a program's.
async fn forwarded_past_its_try(one: &mut One, server: &TcpListener, port: u16) -> ForwardInfo {
    let forward = forwarded(one, port).await;
    let (_tried, _) = timeout(WAIT, server.accept()).await.unwrap().unwrap();
    forward
}

/// A program on the laptop opening the forward at `local` on `ip`.
async fn program_at(ip: std::net::IpAddr, local: u16) -> TcpStream {
    TcpStream::connect(SocketAddr::new(ip, local)).await.unwrap()
}

/// What `tcp` reads until its end, or how it ended.
async fn read_to_end(tcp: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut got = Vec::new();
    timeout(WAIT, tcp.read_to_end(&mut got)).await.expect("never ended")?;
    Ok(got)
}

/// `tcp` was reset by its other end, though nothing reads it here: its
/// socket says so.
async fn is_reset(tcp: &TcpStream) -> bool {
    let reset = eventually(WAIT, async || match tcp.take_error() {
        Ok(Some(e)) if e.kind() == std::io::ErrorKind::ConnectionReset => Ok(()),
        seen => Err(format!("{seen:?}")),
    });
    reset.await.is_ok()
}

/// Until what `sent` counts has grown and then stopped growing for
/// [`STALLED`]: everything on its way is full.
async fn until_stalled(sent: &AtomicU64) {
    loop {
        let before = sent.load(Ordering::Relaxed);
        tokio::time::sleep(STALLED).await;
        if before > 0 && sent.load(Ordering::Relaxed) == before {
            return;
        }
    }
}

#[tokio::test]
async fn a_forward_listens_at_both_loopback_addresses_here_and_reaches_the_machines_port() {
    let mut home = a_laptop_and_its_studio().await;
    let port = a_web_server().await;
    let forward = forwarded(&mut home.at_laptop, port).await;
    for ip in [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()] {
        let mut program = program_at(ip, forward.local).await;
        assert_eq!(read_to_end(&mut program).await.unwrap(), PAGE, "at {ip}");
    }
}

/// The TCP connection a forward tries the machine's port with, as its
/// server sees it: `greeting` written as it is taken (as a mail or SSH
/// server greets), then read until it ends, or how it ended.
async fn the_try_as_its_server_sees_it(greeting: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut home = a_laptop_and_its_studio().await;
    let (server, port) = a_server_taking_connections().await;
    let (_forward, tried) = tokio::join!(forwarded(&mut home.at_laptop, port), timeout(WAIT, server.accept()));
    let (mut tried, _) = tried.unwrap().unwrap();
    tried.write_all(greeting).await?;
    read_to_end(&mut tried).await
}

#[tokio::test]
async fn the_try_a_forward_opens_with_ends_as_a_client_with_nothing_to_say_never_with_a_reset() {
    let seen = the_try_as_its_server_sees_it(b"").await;
    assert_eq!(seen.map_err(|e| e.kind()), Ok(Vec::new()), "ended, having sent nothing");
}

#[tokio::test]
async fn the_try_a_forward_opens_hears_its_servers_greeting_out_and_ends_without_a_reset() {
    let seen = the_try_as_its_server_sees_it(b"220 studio ready\r\n").await;
    assert_eq!(seen.map_err(|e| e.kind()), Ok(Vec::new()), "ended, having sent nothing");
}

#[tokio::test]
async fn the_try_a_forward_opens_to_a_server_that_streams_as_it_is_taken_reads_little_and_resets_it_soon() {
    let mut home = a_laptop_and_its_studio().await;
    let (server, port) = a_server_taking_connections().await;
    let (_forward, tried) = tokio::join!(forwarded(&mut home.at_laptop, port), timeout(WAIT, server.accept()));
    let (mut tried, _) = tried.unwrap().unwrap();
    // As a camera's or a log's port streams: written until it is reset.
    let streaming = async {
        let chunk = vec![0; 64 << 10];
        while tried.write_all(&chunk).await.is_ok() {}
    };
    timeout(STREAMED_AT_MOST, streaming).await.expect("the try read the stream on and on");
}

#[tokio::test]
async fn stopping_a_forward_resets_its_tcp_connections_at_both_ends() {
    let mut home = a_laptop_and_its_studio().await;
    let (server, port) = a_server_taking_connections().await;
    let forward = forwarded_past_its_try(&mut home.at_laptop, &server, port).await;
    let mut program = program_at(Ipv4Addr::LOCALHOST.into(), forward.local).await;
    program.write_all(b"GET /big HTTP/1.1\r\n\r\n").await.unwrap();
    let (mut at_server, _) = timeout(WAIT, server.accept()).await.unwrap().unwrap();
    at_server.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 1000000\r\n\r\npart").await.unwrap();
    let mut got = [0; 4];
    timeout(WAIT, at_server.read_exact(&mut got)).await.unwrap().unwrap();

    assert!(matches!(stop(&mut home.at_laptop, port).await, ServerMsg::Done { .. }));
    let read = read_to_end(&mut program).await.map_err(|e| e.kind());
    assert_eq!(read, Err(std::io::ErrorKind::ConnectionReset), "the program's end: a download cut, not finished");
    assert!(is_reset(&at_server).await, "the server's end");
}

#[tokio::test]
async fn a_machine_removed_from_this_home_ends_its_forwards() {
    let mut home = a_laptop_and_its_studio().await;
    let port = a_web_server().await;
    let forward = forwarded(&mut home.at_laptop, port).await;
    let removed = home.at_laptop.ask(|id| ClientMsg::MachineRemove { id, who: "studio".into() }).await;
    assert!(matches!(removed, ServerMsg::Done { .. }), "{removed:?}");
    let listed = home.at_laptop.ask(|id| ClientMsg::Forwarding(ForwardAsk::Forwards { id })).await;
    assert!(matches!(&listed, ServerMsg::Forwarding(ForwardTold::Forwards { forwards, .. }) if forwards.is_empty()));
    let at = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), forward.local);
    let refused = TcpStream::connect(at).await.map_err(|e| e.kind());
    assert_eq!(refused.err(), Some(std::io::ErrorKind::ConnectionRefused), "it listens here no more");
}

#[tokio::test]
async fn renaming_a_machine_tells_watchers_its_forwards_with_the_new_name() {
    let mut home = a_laptop_and_its_studio().await;
    let port = a_web_server().await;
    let mut watcher =
        One::let_in_listing(&home._laptop, LetIn::Granted(Grant::Machine), 1 << 20, &[capability::FORWARD]).await;
    let _forward = forwarded(&mut home.at_laptop, port).await;
    watcher
        .until_on(0, |msg| {
            matches!(
                msg,
                ServerMsg::Forwarding(ForwardTold::Changed { forwards })
                    if forwards.iter().any(|f| f.machine == "studio" && f.port == port)
            )
        })
        .await;
    let renamed =
        home.at_laptop.ask(|id| ClientMsg::MachineName { id, who: "studio".into(), name: "desk".into() }).await;
    assert!(matches!(renamed, ServerMsg::Done { .. }), "{renamed:?}");
    let renamed_news = timeout(Duration::from_secs(3), async {
        watcher
            .until_on(0, |msg| {
                matches!(
                    msg,
                    ServerMsg::Forwarding(ForwardTold::Changed { forwards })
                        if forwards.iter().any(|f| f.machine == "desk" && f.port == port)
                )
            })
            .await
    });
    renamed_news.await.expect("watchers were not told the renamed machine's forward");
}

#[tokio::test]
async fn a_forward_is_neither_opened_nor_stopped_while_the_daemon_hands_over() {
    let home = Scratch::new();
    let laptop = daemon_in(&home).await;
    let mut late = One::owner(&laptop).await;
    let handed = hand_over(&laptop, successor("bbbbbbbbbbbb"), false).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    let restarting = "the daemon is restarting; try again in a moment";
    assert_eq!(refused(&forward(&mut late, 3000).await), restarting);
    assert_eq!(refused(&stop(&mut late, 3000).await), restarting);
}

#[tokio::test]
async fn a_forward_asked_for_over_the_network_is_refused() {
    let home = Scratch::new();
    let laptop = daemon_in(&home).await;
    let mut owner = One::owner(&laptop).await;
    let phone = DeviceKey::generate().unwrap();
    let trusted = owner.ask(|id| ClientMsg::TrustAdd { id, key: *phone.public().as_bytes(), name: "phone".into() });
    assert!(matches!(trusted.await, ServerMsg::Trusted { .. }));
    let admitted = LetIn::Admitted(laptop.admit(&phone.public()).unwrap());
    let mut far = One::let_in(&laptop, admitted, 1 << 20).await;
    assert_eq!(far.welcome.role, Role::Owner, "an owner, over the network");
    let refusal = forward(&mut far, 3000).await;
    assert!(refused(&refusal).contains("never over the network"), "{refusal:?}");
}

#[tokio::test]
async fn a_key_that_is_an_owner_no_more_has_its_forward_connection_closed_and_every_tcp_connection_reset() {
    let mut home = a_laptop_and_its_studio().await;
    let (server, port) = a_server_taking_connections().await;
    let forward = forwarded_past_its_try(&mut home.at_laptop, &server, port).await;
    let mut program = program_at(Ipv4Addr::LOCALHOST.into(), forward.local).await;
    // The server reads nothing: what the program sends fills every window
    // on the way, until the studio's end waits to write to the server.
    let (at_server, _) = timeout(WAIT, server.accept()).await.unwrap().unwrap();
    let sent = Arc::new(AtomicU64::new(0));
    let sending = tokio::spawn({
        let sent = sent.clone();
        async move {
            let chunk = vec![0; 64 << 10];
            while program.write_all(&chunk).await.is_ok() {
                sent.fetch_add(chunk.len() as u64, Ordering::Relaxed);
            }
        }
    });
    timeout(WAIT, until_stalled(&sent)).await.expect("the program never stopped sending");

    let untrust = |id| ClientMsg::Untrust { id, who: "laptop".into(), session: None, check: false };
    assert!(matches!(home.at_studio.ask(untrust).await, ServerMsg::Untrusted { .. }));
    assert!(is_reset(&at_server).await, "the server's end, though it reads nothing");
    timeout(WAIT, sending).await.expect("the program's end was never reset").unwrap();
    // The laptop's next TCP connection is refused by the studio at once.
    let mut next = program_at(Ipv4Addr::LOCALHOST.into(), forward.local).await;
    assert_eq!(read_to_end(&mut next).await.map_err(|e| e.kind()), Err(std::io::ErrorKind::ConnectionReset));
}

#[tokio::test]
async fn a_forward_listens_as_its_machine_last_answered_however_long_each_tcp_connection_lasts() {
    let mut home = a_laptop_and_its_studio().await;
    let (server, port) = a_server_taking_connections().await;
    let forward = forwarded_past_its_try(&mut home.at_laptop, &server, port).await;
    let here = Ipv4Addr::LOCALHOST.into();
    // A connection that lasts, as a websocket's or a keep-alive's does.
    let mut lasting = program_at(here, forward.local).await;
    let (at_server, _) = timeout(WAIT, server.accept()).await.unwrap().unwrap();
    // The server goes: the next connection is refused.
    drop(server);
    let mut refused = program_at(here, forward.local).await;
    assert_eq!(read_to_end(&mut refused).await.map_err(|e| e.kind()), Err(std::io::ErrorKind::ConnectionReset));
    assert!(listens_within(&mut home.at_laptop, port, false, WAIT).await, "refused");
    // The lasting one ends after that refusal: its answer came before.
    drop(at_server);
    lasting.shutdown().await.unwrap();
    read_to_end(&mut lasting).await.unwrap();
    assert!(!listens_within(&mut home.at_laptop, port, true, STALLED).await, "said listening as an older one ended");
    // The server is back, and takes a connection that lasts: it listens
    // from the machine's answer on, not from that connection's end.
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.unwrap();
    let _lasting = program_at(here, forward.local).await;
    let _at_server = timeout(WAIT, server.accept()).await.unwrap().unwrap();
    assert!(listens_within(&mut home.at_laptop, port, true, WAIT).await, "not listening while it carries one");
}

/// Whether the forward of `port` on the studio says, within `within`,
/// that its port listens as `now` says.
async fn listens_within(one: &mut One, port: u16, now: bool, within: Duration) -> bool {
    let said =
        eventually(within, async || match one.ask(|id| ClientMsg::Forwarding(ForwardAsk::Forwards { id })).await {
            ServerMsg::Forwarding(ForwardTold::Forwards { forwards, .. })
                if forwards.iter().any(|f| f.port == port && f.listening == now) =>
            {
                Ok(())
            }
            other => Err(other),
        });
    said.await.is_ok()
}
