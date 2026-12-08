//! The network shim against plain UDP on loopback: what a
//! link passes, delays, loses, cuts and bounds. Every test sends a fixed,
//! small number of datagrams, paced by the link's own counts, so nothing
//! floods and the kernel's buffers never drop anything the link didn't. How
//! it shows in a run of machines is the daemon's end's test
//! (`crates/daemon-scenarios/tests/net.rs`).

use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;
use yori_scenario::{Counts, FLOWS, LINKS, LOWEST_PORT, Link, MAX_DELAY, Net, QUEUE_BYTES, QUEUE_DATAGRAMS};

/// How long any one wait here may take.
const WAIT: Duration = Duration::from_secs(10);

async fn socket() -> UdpSocket {
    UdpSocket::bind("127.0.0.1:0").await.unwrap()
}

/// A server that sends every datagram back to whoever sent it.
async fn echo() -> (SocketAddr, JoinHandle<()>) {
    let s = socket().await;
    let at = s.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let mut buf = vec![0u8; 64 << 10];
        while let Ok((n, from)) = s.recv_from(&mut buf).await {
            let _ = s.send_to(&buf[..n], from).await;
        }
    });
    (at, task)
}

/// The next datagram `s` receives, within [`WAIT`].
async fn next(s: &UdpSocket) -> Vec<u8> {
    let mut buf = vec![0u8; 64 << 10];
    let (n, _) = tokio::time::timeout(WAIT, s.recv_from(&mut buf)).await.expect("a datagram in time").unwrap();
    buf.truncate(n);
    buf
}

/// Send `bytes` from `s` to `to` and wait until the link has taken it
/// from `from` (its `arrived` count reaches `n`).
async fn send_paced(link: &Link, from: &str, s: &UdpSocket, to: SocketAddr, bytes: &[u8], n: u64) -> Counts {
    s.send_to(bytes, to).await.unwrap();
    link.until(from, WAIT, |c| c.arrived >= n).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clean_link_carries_datagrams_both_ways_through_its_fronts() {
    let net = Net::new(1);
    let link = net.link("laptop", "studio").unwrap();
    let (server, _echo) = echo().await;
    link.listens_at("studio", server).unwrap();
    let front = link.address_of("studio").unwrap();
    // On loopback, at a port the OS picked, never a low one.
    for end in ["laptop", "studio"] {
        let at = link.address_of(end).unwrap();
        assert!(at.ip().is_loopback() && at.port() >= LOWEST_PORT, "{end}'s front is at {at}");
    }
    assert_ne!(front, server, "the laptop is given the shim's address for studio, not studio's own");

    let laptop = socket().await;
    laptop.send_to(b"hello", front).await.unwrap();
    assert_eq!(next(&laptop).await, b"hello");
    let sent = link.until("laptop", WAIT, |c| c.delivered == 1).await.unwrap();
    let back = link.until("studio", WAIT, |c| c.delivered == 1).await.unwrap();
    assert_eq!(sent, Counts { arrived: 1, delivered: 1, ..Counts::default() });
    assert_eq!(back, Counts { arrived: 1, delivered: 1, ..Counts::default() });
    // Asked for again, in either order, it is the same link.
    assert_eq!(net.link("studio", "laptop").unwrap().address_of("studio").unwrap(), front);
    assert_eq!(net.links().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn latency_delays_each_way_and_jitter_never_reorders() {
    let net = Net::new(2);
    let link = net.link("a", "b").unwrap();
    let (server, _echo) = echo().await;
    link.listens_at("b", server).unwrap();
    let front = link.address_of("b").unwrap();
    link.latency(Duration::from_millis(150)).unwrap().jitter(Duration::from_millis(60)).unwrap();

    let a = socket().await;
    let mut sent = Vec::new();
    for i in 0u32..20 {
        sent.push(Instant::now());
        send_paced(&link, "a", &a, front, &i.to_be_bytes(), u64::from(i) + 1).await;
    }
    for (i, at) in sent.iter().enumerate() {
        let got = next(&a).await;
        let took = at.elapsed();
        assert_eq!(got, (i as u32).to_be_bytes(), "datagram {i} came out of order");
        // There and back: at least the latency each way.
        assert!(took >= Duration::from_millis(300), "datagram {i} came back after {took:?}");
    }
    let c = link.until("a", WAIT, Counts::settled).await.unwrap();
    assert_eq!((c.arrived, c.delivered, c.dropped()), (20, 20, 0), "{c}");

    // One at a time, one way to a plain socket, so each is sent only once
    // the one before arrived (further apart than the jitter): each is
    // delayed by the latency and up to the jitter more, and the jitter
    // makes the delays differ, while they still come in order.
    let sink = socket().await;
    link.listens_at("b", sink.local_addr().unwrap()).unwrap();
    let mut delays = Vec::new();
    for i in 0u32..20 {
        let sent = Instant::now();
        a.send_to(&(100 + i).to_be_bytes(), front).await.unwrap();
        let got = next(&sink).await;
        delays.push(sent.elapsed());
        assert_eq!(got, (100 + i).to_be_bytes(), "datagram {i} came out of order");
    }
    // At least the latency, always; no upper bound, which would time the
    // machine rather than the link (how much a busy one adds is anyone's
    // guess). The shim never adds more than the jitter: it adds the jitter
    // times a number in [0, 1), which its unit tests check.
    let (least, most) = (delays.iter().min().unwrap(), delays.iter().max().unwrap());
    assert!(*least >= Duration::from_millis(150), "{delays:?}");
    assert!(*most - *least >= Duration::from_millis(15), "the jitter didn't vary the delays: {delays:?}");
}

/// Which of 200 numbered datagrams a 30% loss lets through, for `seed`.
async fn survivors(seed: u64) -> (Vec<u32>, Counts) {
    let net = Net::new(seed);
    let link = net.link("a", "b").unwrap();
    let b = socket().await;
    link.listens_at("b", b.local_addr().unwrap()).unwrap();
    let front = link.address_of("b").unwrap();
    link.loss(30.0).unwrap();
    let a = socket().await;
    for i in 0u32..200 {
        send_paced(&link, "a", &a, front, &i.to_be_bytes(), u64::from(i) + 1).await;
    }
    let c = link.until("a", WAIT, Counts::settled).await.unwrap();
    let mut got = Vec::new();
    for _ in 0..c.delivered {
        got.push(u32::from_be_bytes(next(&b).await.try_into().unwrap()));
    }
    (got, c)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loss_at_a_seed_drops_the_same_datagrams_every_time() {
    let (first, c) = survivors(42).await;
    let (again, _) = survivors(42).await;
    let (other, _) = survivors(43).await;
    assert_eq!(first, again, "the same seed lost different datagrams");
    assert_ne!(first, other, "another seed lost the same datagrams");
    assert_eq!(c.arrived, 200);
    assert_eq!(c.lost + c.delivered, 200, "{c}");
    // About 30%: far outside this would be a broken generator.
    assert!((30..=90).contains(&c.lost), "{c}");
    assert!(first.windows(2).all(|w| w[0] < w[1]), "what got through came in order: {first:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_partition_drops_everything_until_it_heals() {
    let net = Net::new(3);
    let link = net.link("a", "b").unwrap();
    let (server, _echo) = echo().await;
    link.listens_at("b", server).unwrap();
    let front = link.address_of("b").unwrap();
    let a = socket().await;

    // Both ways: nothing gets through.
    link.partition().unwrap();
    for i in 1..=10 {
        send_paced(&link, "a", &a, front, b"cut", i).await;
    }
    assert_eq!(link.counts("a").unwrap(), Counts { arrived: 10, cut: 10, ..Counts::default() });
    link.heal().unwrap();
    a.send_to(b"after", front).await.unwrap();
    // The first thing back is what was sent after it healed.
    assert_eq!(next(&a).await, b"after");

    // One way: what b sends is dropped, what it is sent arrives.
    link.partition_from("b").unwrap();
    send_paced(&link, "a", &a, front, b"one-way", 12).await;
    link.until("b", WAIT, |c| c.cut == 1).await.unwrap();
    assert_eq!(link.counts("a").unwrap().cut, 10, "a's way stayed open");
    link.heal().unwrap();
    a.send_to(b"healed", front).await.unwrap();
    assert_eq!(next(&a).await, b"healed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_partition_loses_what_was_still_on_the_way() {
    let net = Net::new(4);
    let link = net.link("a", "b").unwrap();
    let b = socket().await;
    link.listens_at("b", b.local_addr().unwrap()).unwrap();
    let front = link.address_of("b").unwrap();
    // Far longer than sending five takes on a busy machine, so all five
    // are still queued when the link is cut (and well within WAIT).
    link.latency(Duration::from_secs(5)).unwrap();
    let a = socket().await;
    for i in 1..=5 {
        send_paced(&link, "a", &a, front, b"in-flight", i).await;
    }
    // Cut while those five are still queued: each is dropped as it falls due.
    link.partition().unwrap();
    link.until("a", WAIT, |c| c.cut == 5).await.unwrap();
    link.heal().unwrap().clear().unwrap();
    a.send_to(b"marker", front).await.unwrap();
    assert_eq!(next(&b).await, b"marker", "only what was sent after the heal arrived");
    let c = link.until("a", WAIT, |c| c.delivered == 1).await.unwrap();
    assert_eq!((c.arrived, c.cut, c.delivered), (6, 5, 1), "{c}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queue_holds_at_most_1024_datagrams_or_4_mib_and_drops_the_rest() {
    let net = Net::new(5);
    let b = socket().await;
    let a = socket().await;

    // By count: 1024 one-byte datagrams wait out a long latency; the
    // next six are dropped, as a full router queue drops.
    let link = net.link("a", "b").unwrap();
    link.listens_at("b", b.local_addr().unwrap()).unwrap();
    let front = link.address_of("b").unwrap();
    link.latency(MAX_DELAY).unwrap();
    let extra = 6;
    for i in 1..=(QUEUE_DATAGRAMS as u64 + extra) {
        send_paced(&link, "a", &a, front, b"x", i).await;
    }
    let c = link.counts("a").unwrap();
    assert_eq!((c.arrived, c.overflowed, c.delivered), (QUEUE_DATAGRAMS as u64 + extra, extra, 0), "{c}");

    // By bytes: 8,000-byte datagrams, as many as fit in 4 MiB, and one more
    // (the Mac sends no UDP datagram over 9,216 bytes by default).
    let link = net.link("c", "d").unwrap();
    link.listens_at("d", b.local_addr().unwrap()).unwrap();
    let front = link.address_of("d").unwrap();
    link.latency(MAX_DELAY).unwrap();
    let big = vec![7u8; 8_000];
    let fit = (QUEUE_BYTES / big.len()) as u64;
    for i in 1..=fit + 1 {
        send_paced(&link, "c", &a, front, &big, i).await;
    }
    let c = link.counts("c").unwrap();
    assert_eq!((c.arrived, c.overflowed), (fit + 1, 1), "{c}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_sender_has_its_own_flow_and_the_oldest_goes_past_the_bound() {
    let net = Net::new(6);
    let link = net.link("a", "b").unwrap();
    let (server, _echo) = echo().await;
    link.listens_at("b", server).unwrap();
    let front = link.address_of("b").unwrap();

    // One more sender than a front has flows: each is answered, and only
    // its own answer comes back to it.
    let mut senders = Vec::new();
    for i in 0..=FLOWS {
        let s = socket().await;
        let word = format!("from-{i}");
        s.send_to(word.as_bytes(), front).await.unwrap();
        assert_eq!(next(&s).await, word.as_bytes());
        senders.push(s);
    }
    assert_eq!(link.flows_to("b").unwrap(), FLOWS);
    assert_eq!(link.flows_evicted(), 1, "the first sender's flow made room for the last");
    // The first sender, back again, gets a new flow (and another goes).
    senders[0].send_to(b"again", front).await.unwrap();
    assert_eq!(next(&senders[0]).await, b"again");
    assert_eq!(link.flows_evicted(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_end_may_listen_at_the_networks_own_sockets_so_nothing_loops() {
    let net = Net::new(10);
    let link = net.link("a", "b").unwrap();
    let other = net.link("c", "d").unwrap();
    // A front of its own, the other end's, or another link's: each would
    // send a datagram round and round.
    for own in [link.address_of("b").unwrap(), link.address_of("a").unwrap(), other.address_of("d").unwrap()] {
        let e = link.listens_at("b", own).unwrap_err().to_string();
        assert!(e.contains("would loop"), "{own}: {e}");
    }
    // A flow's socket too: the echo server sees it as the sender.
    let echo_at = {
        let s = socket().await;
        let at = s.local_addr().unwrap();
        (s, at)
    };
    link.listens_at("b", echo_at.1).unwrap();
    let a = socket().await;
    a.send_to(b"hi", link.address_of("b").unwrap()).await.unwrap();
    let mut buf = [0u8; 16];
    let (_, flow) = tokio::time::timeout(WAIT, echo_at.0.recv_from(&mut buf)).await.unwrap().unwrap();
    assert!(other.listens_at("d", flow).unwrap_err().to_string().contains("would loop"), "{flow}");
    // Nothing went round: one datagram, delivered once.
    let c = link.until("a", WAIT, |c| c.delivered == 1).await.unwrap();
    assert_eq!(c, Counts { arrived: 1, delivered: 1, ..Counts::default() });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_end_itself_answers_through_its_flows() {
    let net = Net::new(11);
    let link = net.link("a", "b").unwrap();
    let b = socket().await;
    link.listens_at("b", b.local_addr().unwrap()).unwrap();
    let a = socket().await;
    a.send_to(b"hi", link.address_of("b").unwrap()).await.unwrap();
    let mut buf = [0u8; 16];
    let (_, flow) = tokio::time::timeout(WAIT, b.recv_from(&mut buf)).await.unwrap().unwrap();
    // A stray on loopback writes to the flow: refused, never passed back.
    let stray = socket().await;
    stray.send_to(b"stray", flow).await.unwrap();
    link.until("b", WAIT, |c| c.refused == 1).await.unwrap();
    // The end itself answers: that is what comes back, and first.
    b.send_to(b"answer", flow).await.unwrap();
    assert_eq!(next(&a).await, b"answer");
    // Counted just after it was sent, so maybe after it arrived: waited for.
    let c = link.until("b", WAIT, |c| c.delivered == 1).await.unwrap();
    assert_eq!(c, Counts { arrived: 2, delivered: 1, refused: 1, ..Counts::default() });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_timed_partition_puts_back_a_one_way_cut_it_found() {
    let net = Net::new(12);
    let link = net.link("a", "b").unwrap();
    let (server, _echo) = echo().await;
    link.listens_at("b", server).unwrap();
    let front = link.address_of("b").unwrap();
    let a = socket().await;
    link.partition_from("b").unwrap();
    link.partitions_for(Duration::from_millis(20)).await.unwrap();
    // a's way is open again; b's is still cut, as it was before.
    send_paced(&link, "a", &a, front, b"after", 1).await;
    link.until("a", WAIT, |c| c.delivered == 1).await.unwrap();
    link.until("b", WAIT, |c| c.cut == 1).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_that_listens_nowhere_is_unreachable() {
    let net = Net::new(7);
    let link = net.link("a", "b").unwrap();
    let a = socket().await;
    a.send_to(b"anyone?", link.address_of("b").unwrap()).await.unwrap();
    let c = link.until("a", WAIT, |c| c.arrived == 1).await.unwrap();
    assert_eq!(c, Counts { arrived: 1, unreachable: 1, ..Counts::default() });
}

/// Whether the OS has told `s`, a socket connected to where it sends,
/// "port unreachable" since it was last asked.
#[cfg(target_os = "linux")]
fn refused(s: &UdpSocket) -> bool {
    s.take_error().unwrap().is_some_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
}

/// An end that is up with nothing bound
/// where it is said to listen answers "port unreachable", and the link
/// passes that on as a router would: its front for that end refuses too,
/// at the same address, until the end listens again.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_whose_port_refuses_makes_its_front_refuse_until_it_listens_again() {
    let net = Net::new(8);
    let link = net.link("laptop", "studio").unwrap();
    let front = link.address_of("studio").unwrap();
    // Studio's port: bound, so nobody else has it, and connected to
    // itself, so it takes nothing from anyone else.
    let port = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let studio = port.local_addr().unwrap();
    port.connect(studio).unwrap();
    link.listens_at("studio", studio).unwrap();

    // The laptop hears nothing of its first datagram (the link took it,
    // as a router does), and "port unreachable" for one sent after.
    let laptop = socket().await;
    laptop.connect(front).await.unwrap();
    laptop.send(b"anyone?").await.unwrap();
    link.until("laptop", WAIT, |c| c.delivered == 1).await.unwrap();
    let until = Instant::now() + WAIT;
    loop {
        laptop.send(b"anyone?").await.unwrap_or_default();
        tokio::time::sleep(Duration::from_millis(20)).await;
        if refused(&laptop) {
            break;
        }
        assert!(Instant::now() < until, "the front never refused: {}", link.counts("laptop").unwrap());
    }
    // Refused by the OS, so the link never sees them.
    let before = link.counts("laptop").unwrap().arrived;
    laptop.send(b"still?").await.unwrap_or_default();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(refused(&laptop));
    assert_eq!(link.counts("laptop").unwrap().arrived, before);

    // Studio listens again, at its port: so does its front, where it was.
    drop(port);
    let server = std::net::UdpSocket::bind(studio).unwrap();
    server.set_nonblocking(true).unwrap();
    let server = UdpSocket::from_std(server).unwrap();
    let _echo = tokio::spawn(async move {
        let mut buf = vec![0u8; 64 << 10];
        while let Ok((n, from)) = server.recv_from(&mut buf).await {
            // Not what the link sends to learn that it listens.
            if n > 1 {
                let _ = server.send_to(&buf[..n], from).await;
            }
        }
    });
    let until = Instant::now() + WAIT;
    let mut buf = [0u8; 16];
    loop {
        laptop.send(b"hello").await.unwrap_or_default();
        if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(50), laptop.recv(&mut buf)).await {
            assert_eq!(&buf[..n], b"hello");
            break;
        }
        assert!(Instant::now() < until, "the front never listened again: {}", link.counts("laptop").unwrap());
    }
    assert_eq!(link.address_of("studio").unwrap(), front);
}

/// A loopback port that refuses, kept so for as long as it is held (a
/// socket connected to itself takes datagrams from nobody else).
#[cfg(target_os = "linux")]
fn refusing_port() -> (std::net::UdpSocket, SocketAddr) {
    let port = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let at = port.local_addr().unwrap();
    port.connect(at).unwrap();
    (port, at)
}

/// Send from `s` (connected to a front) every 10 ms until the OS tells it
/// "port unreachable", within [`WAIT`]: how long that took.
#[cfg(target_os = "linux")]
async fn until_refused(s: &UdpSocket, link: &Link) -> Duration {
    let started = Instant::now();
    loop {
        s.send(b"anyone?").await.unwrap_or_default();
        tokio::time::sleep(Duration::from_millis(10)).await;
        if refused(s) {
            return started.elapsed();
        }
        assert!(started.elapsed() < WAIT, "the front never refused: {}", link.counts("laptop").unwrap());
    }
}

/// Whether `s` is told "port unreachable" for anything it sends, every
/// 10 ms, for `d`.
#[cfg(target_os = "linux")]
async fn refused_within(s: &UdpSocket, d: Duration) -> bool {
    let until = Instant::now() + d;
    let _ = s.take_error();
    while Instant::now() < until {
        s.send(b"anyone?").await.unwrap_or_default();
        tokio::time::sleep(Duration::from_millis(10)).await;
        if refused(s) {
            return true;
        }
    }
    false
}

/// A link from laptop to a studio whose port refuses, and a laptop socket
/// connected to studio's front.
#[cfg(target_os = "linux")]
async fn a_link_to_a_port_that_refuses(seed: u64) -> (Net, Link, std::net::UdpSocket, SocketAddr, UdpSocket) {
    let net = Net::new(seed);
    let link = net.link("laptop", "studio").unwrap();
    let (port, studio) = refusing_port();
    link.listens_at("studio", studio).unwrap();
    let laptop = socket().await;
    laptop.connect(link.address_of("studio").unwrap()).await.unwrap();
    (net, link, port, studio, laptop)
}

/// A refusal is the end's answer, and travels the link as its datagrams
/// do: a partition says nothing, whatever the end said before it, and
/// what is sent into it is counted as cut; healed, the end is asked
/// again and its answer passed on again.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_front_that_refuses_says_nothing_while_the_link_is_cut() {
    let (_net, link, _port, _studio, laptop) = a_link_to_a_port_that_refuses(21).await;
    until_refused(&laptop, &link).await;
    for cut_one_way in [false, true] {
        match cut_one_way {
            false => link.partition().unwrap(),
            // Only what studio sends is cut: its answer never comes back.
            true => link.partition_from("studio").unwrap(),
        };
        let before = link.counts("laptop").unwrap().arrived;
        assert!(!refused_within(&laptop, Duration::from_millis(300)).await, "refused through a cut ({cut_one_way})");
        assert!(link.counts("laptop").unwrap().arrived > before, "the link took what was sent into the cut");
        link.heal().unwrap();
        until_refused(&laptop, &link).await;
    }
}

/// A sender whose own path died hears nothing from a front that refuses
/// everyone else.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sender_whose_path_died_hears_nothing_from_a_front_that_refuses() {
    let (_net, link, _port, _studio, laptop) = a_link_to_a_port_that_refuses(22).await;
    until_refused(&laptop, &link).await;
    link.cuts_the_path_of(laptop.local_addr().unwrap()).unwrap();
    assert!(!refused_within(&laptop, Duration::from_millis(300)).await, "refused on a dead path");
    // Another sender, on a path that lives, is still refused.
    let other = socket().await;
    other.connect(link.address_of("studio").unwrap()).await.unwrap();
    until_refused(&other, &link).await;
    assert!(!refused_within(&laptop, Duration::from_millis(100)).await, "refused on a dead path");
}

/// The first refusal takes the link's round trip: the datagram's way
/// there and the answer's way back.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_takes_the_links_round_trip() {
    let (_net, link, _port, _studio, laptop) = a_link_to_a_port_that_refuses(23).await;
    let each_way = Duration::from_millis(150);
    link.latency(each_way).unwrap();
    let took = until_refused(&laptop, &link).await;
    assert!(took >= each_way * 2, "refused after {took:?}, before a round trip of {:?}", each_way * 2);
}

/// What an end sent before it stopped listening still arrives, ahead of
/// its refusal: a daemon's last words (its close) aren't lost because its
/// port refused right after.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_an_end_sent_before_it_stopped_listening_still_arrives() {
    let net = Net::new(24);
    let link = net.link("laptop", "studio").unwrap();
    let studio = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let at = studio.local_addr().unwrap();
    link.listens_at("studio", at).unwrap();
    link.latency(Duration::from_millis(200)).unwrap();
    let laptop = socket().await;
    laptop.connect(link.address_of("studio").unwrap()).await.unwrap();
    // Studio answers the first datagram, and stops listening at once (its
    // port refuses): its answer is 200 ms from the laptop when the
    // laptop's next datagram, 50 ms behind the first, is refused there.
    let _studio = tokio::task::spawn_blocking(move || {
        let mut buf = [0u8; 16];
        let (_, flow) = studio.recv_from(&mut buf).unwrap();
        studio.send_to(b"bye", flow).unwrap();
        studio.connect(at).unwrap();
        studio
    });
    laptop.send(b"hello").await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    // The laptop keeps sending: refused in the end, but "bye" first.
    let started = Instant::now();
    let mut got_bye = false;
    loop {
        laptop.send(b"anyone?").await.unwrap_or_default();
        let mut buf = [0u8; 16];
        match tokio::time::timeout(Duration::from_millis(10), laptop.recv(&mut buf)).await {
            Ok(Ok(n)) => {
                assert_eq!(&buf[..n], b"bye");
                got_bye = true;
            }
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => break,
            _ => {}
        }
        assert!(started.elapsed() < WAIT, "never refused: {}", link.counts("laptop").unwrap());
    }
    assert!(got_bye, "refused before what studio had sent arrived: {}", link.counts("studio").unwrap());
}

/// A refusal on its way back when the end listens again is about a
/// daemon that has gone: the front never refuses for it.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_that_arrives_once_the_end_listens_again_refuses_nothing() {
    let (_net, link, port, studio, laptop) = a_link_to_a_port_that_refuses(25).await;
    link.latency(Duration::from_millis(150)).unwrap();
    laptop.send(b"anyone?").await.unwrap();
    // Studio has refused it once it is delivered; its refusal is 150 ms away.
    link.until("laptop", WAIT, |c| c.delivered == 1).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    drop(port);
    let server = std::net::UdpSocket::bind(studio).unwrap();
    server.set_nonblocking(true).unwrap();
    let server = UdpSocket::from_std(server).unwrap();
    let _echo = tokio::spawn(async move {
        let mut buf = vec![0u8; 64 << 10];
        while let Ok((n, from)) = server.recv_from(&mut buf).await {
            let _ = server.send_to(&buf[..n], from).await;
        }
    });
    assert!(!refused_within(&laptop, Duration::from_millis(600)).await, "refused though studio listens");
    let mut buf = [0u8; 16];
    let n = tokio::time::timeout(WAIT, laptop.recv(&mut buf)).await.expect("an echo").unwrap();
    assert_eq!(&buf[..n], b"anyone?");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_loopback_is_ever_reached_and_every_condition_is_bounded() {
    let net = Net::new(8);
    let link = net.link("a", "b").unwrap();
    for bad in ["0.0.0.0:4710", "192.168.1.4:4710", "100.64.0.2:4710", "[::]:4710", "10.0.0.1:9"] {
        assert!(link.listens_at("b", bad.parse().unwrap()).is_err(), "{bad} was taken");
    }
    assert!(link.listens_at("nobody", "127.0.0.1:40000".parse().unwrap()).is_err());

    assert!(link.latency(MAX_DELAY + Duration::from_millis(1)).is_err());
    link.latency(MAX_DELAY - Duration::from_secs(1)).unwrap();
    assert!(link.jitter(Duration::from_secs(2)).is_err(), "latency and jitter together are bounded");
    // So large they overflow: refused, never a panic (which would leave its
    // locks poisoned for the network's own teardown).
    link.jitter(Duration::from_millis(5)).unwrap();
    assert!(link.latency(Duration::MAX).is_err());
    assert!(link.jitter(Duration::MAX).is_err());
    for bad in [-1.0, 100.5, f64::NAN] {
        assert!(link.loss(bad).is_err(), "{bad}% loss was taken");
    }
    assert!(link.partitions_for(yori_scenario::MAX_PARTITION + Duration::from_secs(1)).await.is_err());
    assert!(net.link("a", "a").is_err(), "a link to itself");

    // A run has at most LINKS links.
    for i in 1..LINKS {
        net.link("hub", &format!("m{i}")).unwrap();
    }
    assert_eq!(net.links().len(), LINKS);
    assert!(net.link("hub", "one-too-many").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_network_taken_down_closes_its_sockets() {
    let net = Net::new(9);
    let link = net.link("a", "b").unwrap();
    let fronts = [link.address_of("a").unwrap(), link.address_of("b").unwrap()];
    drop(link);
    drop(net);
    // Each front's port is free again once its task has gone: wait for
    // that, bounded, without sleeping.
    for at in fronts {
        let freed = tokio::time::timeout(WAIT, async {
            loop {
                if std::net::UdpSocket::bind(at).is_ok() {
                    return;
                }
                tokio::task::yield_now().await;
            }
        });
        assert!(freed.await.is_ok(), "{at} was still bound");
    }
}
