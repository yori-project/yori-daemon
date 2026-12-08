//! A connection after an outage: over a
//! link 150 ms each way, bytes written into a partition past not answering
//! ([`outage_time`], or not answering longer), either way, are
//! lost with it, and must reach the other end soon after it heals and the
//! dialer hears it again ([`Hearing`]), not when the transport's
//! backed-off loss probe next fires; the dialer must hear it again within
//! a look of its [`Hearing`] and a round trip or two. Each test prints the
//! dialer's transport counts before and after healing. The forwarder here is
//! on loopback only, and bounded (4096 datagrams waiting each way).
//!
//! The tests run on the short timers ([`yori_proto::timers`]): not
//! answering, the keepalive and each look are read from the table, and
//! every outage and cut is placed by them. Those of a little output keep
//! the table and give their link the real keepalive ([`quiet_timers`]).

use crate::dialing::{Dialed, dialed_and_accepted};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Hearing, Listener, Path, REOPEN_BYTES, Timers, hearing_every, not_answering};
use yori_net::tls::Expect;

/// The link's delay, each way: S-051's.
const DELAY: Duration = Duration::from_millis(150);

/// This test's timers ([`yori_proto::timers`]): the short ones, which each
/// test asks for first ([`short`]).
fn timers() -> &'static yori_proto::timers::Table {
    yori_proto::timers::get()
}

/// Run this test on the short timers.
fn short() {
    yori_proto::timers::use_short();
}

/// The usual outage: until 5 s past not answering. What matters is how
/// far the transport's loss probe has backed off by the heal, which
/// counts in round trips (300 ms here), not in the table's timers: 5 s past
/// not answering, it has backed off enough that the output, lost with the
/// outage, would take seconds more after the heal without the reopening,
/// as it did with the 12 s outage these tests had before the table (just
/// 2 s past it, the output came within 2 s of the heal either way).
fn outage_time() -> Duration {
    timers().not_answering + Duration::from_secs(5)
}

/// The transport timers of both ends: the table's keepalive, and an idle
/// timeout far past every outage here (the real one).
fn link_timers() -> Timers {
    Timers { keepalive: timers().keepalive, idle_timeout: yori_proto::timers::Table::REAL.idle_timeout }
}

/// A link whose ends send a keepalive only every 5 s (the real one), on
/// the short table: no keepalive falls within 2 s of an outage healing
/// unless the outage is placed so, and what is asked of such a link is
/// that its output needs none ([`a_little_output`]).
fn quiet_timers() -> Timers {
    Timers { keepalive: yori_proto::timers::Table::REAL.keepalive, ..link_timers() }
}

/// `n` tenths of a keepalive: where a cut falls among the keepalives
/// (the real 5 s keepalive's 3 s is six tenths).
fn keepalive_tenths(n: u32) -> Duration {
    timers().keepalive * n / 10
}

/// A forwarder on loopback that delays each datagram [`DELAY`] each way (or
/// between two delays, [`Forwarder::jittery`]), in order, and drops everything
/// while cut: both ways, or one (`up` the dialer's way, `down` the other).
/// The dialer can be moved to another address, as the other end sees it
/// ([`Forwarder::moves`]), and the other end's next datagrams lost
/// ([`Forwarder::loses`]).
struct Forwarder {
    at: SocketAddr,
    up: Arc<AtomicBool>,
    down: Arc<AtomicBool>,
    moved: Arc<AtomicBool>,
    lose: Arc<AtomicUsize>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

type Due = (tokio::time::Instant, Vec<u8>);

/// The `n`th of a fixed sequence of delays from `low` to `high`, the same
/// every run (splitmix64).
fn delay(n: u64, (low, high): (Duration, Duration)) -> Duration {
    let mut z = n.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    let span = (high - low).as_micros() as u64 + 1;
    low + Duration::from_micros(z % span)
}

impl Forwarder {
    async fn to(listener: SocketAddr) -> Forwarder {
        Forwarder::jittery(listener, (DELAY, DELAY)).await
    }

    /// Each datagram delayed between the two delays, the next never before
    /// the last (so nothing is reordered), to a listener on `[::]`.
    async fn jittery(listener: SocketAddr, delays: (Duration, Duration)) -> Forwarder {
        use tokio::net::UdpSocket;
        assert!(listener.ip().is_unspecified(), "on `[::]`, as a daemon listens");
        let target = SocketAddr::from((Ipv4Addr::LOCALHOST, listener.port()));
        let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        // Where the other end sees the dialer, then once it moves: on `[::]`, a new path.
        let backs = [
            Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap()),
            Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap()),
        ];
        let (moved, lose) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
        let at = front.local_addr().unwrap();
        let (cut_up, cut_down) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let client: Arc<Mutex<Option<SocketAddr>>> = Arc::default();
        let (up, mut ups) = tokio::sync::mpsc::channel::<Due>(4096);
        let (down, mut downs) = tokio::sync::mpsc::channel::<Due>(4096);
        let mut tasks = Vec::new();
        let (f, c, k) = (front.clone(), client.clone(), cut_up.clone());
        tasks.push(tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            let mut sent = 0;
            while let Ok((n, from)) = f.recv_from(&mut buf).await {
                *c.lock().unwrap() = Some(from);
                if !k.load(Ordering::Relaxed) {
                    let _ = up.try_send((tokio::time::Instant::now() + delay(2 * sent, delays), buf[..n].to_vec()));
                    sent += 1;
                }
            }
        }));
        let (b, k, m) = (backs.clone(), cut_up.clone(), moved.clone());
        tasks.push(tokio::spawn(async move {
            while let Some((due, bytes)) = ups.recv().await {
                tokio::time::sleep_until(due).await;
                if !k.load(Ordering::Relaxed) {
                    let _ = b[usize::from(m.load(Ordering::Relaxed))].send_to(&bytes, target).await;
                }
            }
        }));
        let sent = Arc::new(AtomicU64::new(0));
        for b in backs {
            let (k, down, sent, lose) = (cut_down.clone(), down.clone(), sent.clone(), lose.clone());
            tasks.push(tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                while let Ok((n, from)) = b.recv_from(&mut buf).await {
                    if from != target || k.load(Ordering::Relaxed) {
                        continue;
                    }
                    if lose.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)).is_ok() {
                        continue;
                    }
                    let nth = sent.fetch_add(1, Ordering::Relaxed);
                    let _ =
                        down.try_send((tokio::time::Instant::now() + delay(2 * nth + 1, delays), buf[..n].to_vec()));
                }
            }));
        }
        let (f, c, k) = (front, client, cut_down.clone());
        tasks.push(tokio::spawn(async move {
            while let Some((due, bytes)) = downs.recv().await {
                tokio::time::sleep_until(due).await;
                let to = *c.lock().unwrap();
                if !k.load(Ordering::Relaxed)
                    && let Some(to) = to
                {
                    let _ = f.send_to(&bytes, to).await;
                }
            }
        }));
        Forwarder { at, up: cut_up, down: cut_down, moved, lose, tasks }
    }

    /// From now on the other end sees the dialer at another address: its
    /// network changed.
    fn moves(&self) {
        self.moved.store(true, Ordering::Relaxed);
    }

    /// The other end's next `n` datagrams are lost.
    fn loses(&self, n: usize) {
        self.lose.store(n, Ordering::Relaxed);
    }

    /// Cut the ways `cut` names (or heal them: `false`).
    fn cut(&self, cut: Cut, on: bool) {
        if cut != Cut::Down {
            self.up.store(on, Ordering::Relaxed);
        }
        if cut != Cut::Up {
            self.down.store(on, Ordering::Relaxed);
        }
    }
}

/// Which ways an outage cuts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    Both,
    /// Only the dialer's way: what it sends is lost, what the other end
    /// sends arrives.
    Up,
    /// Only the other end's way.
    Down,
}

/// The dialer's transport counts, as said in the test's output. The
/// window includes what [`Path::send_again`] grants past it.
fn show(what: &str, path: &Path) {
    let s = path.stats();
    eprintln!(
        "{what}: window {} B, rtt {:?}, lost {} packets ({} B), congestion events {}, sent {} packets, \
         datagrams out {} in {}, stream frames out {}, pings out {}, max-data frames out {}",
        s.path.cwnd,
        s.path.rtt,
        s.path.lost_packets,
        s.path.lost_bytes,
        s.path.congestion_events,
        s.path.sent_packets,
        s.udp_tx.datagrams,
        s.udp_rx.datagrams,
        s.frame_tx.stream,
        s.frame_tx.ping,
        s.frame_tx.max_data,
    );
}

#[tokio::test]
async fn a_window_written_into_an_outage_of_a_new_connection_arrives_soon_after_it_heals() {
    short();
    // Cut just after connecting: the acknowledgements of its last packets
    // before the cut are lost, and come late, measuring a round trip of
    // the whole outage (which stretches the loss probe's timer further).
    outage(Way::Out, Duration::ZERO, 64 << 10, outage_time()).await;
}

#[tokio::test]
async fn a_window_written_into_an_outage_arrives_soon_after_it_heals() {
    short();
    outage(Way::Out, keepalive_tenths(6), 64 << 10, outage_time()).await;
}

#[tokio::test]
async fn a_few_keys_written_into_an_outage_arrive_soon_after_it_heals() {
    short();
    // Less than a window: nothing waits to be sent, so what heals it is
    // something the other end must acknowledge.
    outage(Way::Out, keepalive_tenths(6), 100, outage_time()).await;
}

#[tokio::test]
async fn output_written_into_an_outage_reaches_the_dialer_soon_after_it_heals() {
    short();
    // The other way: the end that accepted (a daemon) writes, and it
    // doesn't poll for whether it hears the dialer.
    outage(Way::Back, keepalive_tenths(6), 64 << 10, outage_time()).await;
}

// The same, with the cut at other points of the accepting end's
// keepalives. Cut 1 or 2 s after the last
// exchange (of the real 5 s keepalive: two and four tenths of one), its
// keepalive goes into the outage 3 or 4 s after the cut, and what it sent
// had waited only 8 or 9 s for an acknowledgement when the dialer was
// heard again: counted from that, it wasn't an outage, and the output came
// about 2.9 s after healing, every time. Counted from its last
// acknowledgement (13 or 14 s before), it is.

#[tokio::test]
async fn output_written_into_an_outage_cut_a_second_after_the_last_exchange_reaches_the_dialer_soon() {
    short();
    outage(Way::Back, keepalive_tenths(2), 64 << 10, outage_time()).await;
}

#[tokio::test]
async fn output_written_into_an_outage_cut_two_seconds_after_the_last_exchange_reaches_the_dialer_soon() {
    short();
    outage(Way::Back, keepalive_tenths(4), 64 << 10, outage_time()).await;
}

#[tokio::test]
async fn output_written_into_an_outage_cut_four_and_a_half_seconds_after_the_last_exchange_reaches_the_dialer_soon() {
    short();
    outage(Way::Back, keepalive_tenths(9), 64 << 10, outage_time()).await;
}

#[tokio::test]
async fn output_written_into_an_outage_cut_just_after_a_key_reaches_the_dialer_soon() {
    short();
    // A key typed half a second before the cut: the accepting end's last packet
    // before it only acknowledges the key, and the dialer gets it, but its
    // acknowledgement of that goes into the outage with the next thing it
    // sends. So the first thing the accepting end hears after the heal, the
    // dialer's probe, acknowledges that packet and nothing sent into the
    // outage. Taken as the end of the silence, it left the acknowledgement that
    // found the output lost no silence to reopen after: the output came 4.2 s
    // after the heal, every time, as it did once in 40 runs of the test above
    // under a full `just check`, now about 1.2 s. (The cut nine tenths of
    // a keepalive after the last exchange, as 4.5 s was of the real one.)
    let (settle, lasting) = (keepalive_tenths(9), outage_time());
    assert!(settle > Duration::from_millis(500), "the key goes after the last exchange: {settle:?}");
    let key = Keys::Before(Duration::from_millis(500));
    outage_with(Way::Back, Cut::Both, settle, 64 << 10, lasting, key, (DELAY, DELAY)).await;
}

// One way only: the end cut off gets no acknowledgement, though it hears
// the other.

#[tokio::test]
async fn output_written_while_only_the_daemons_way_is_cut_reaches_the_dialer_soon_after_it_heals() {
    short();
    // The accepting end hears the dialer all along (a keepalive a second
    // and a probe at each look), and each packet it heard let ten
    // datagrams of its output past its window: all 64 KiB were in flight,
    // lost, well before the heal, with nothing left to send. After it, it
    // answered the dialer with acknowledgements alone, which nothing
    // acknowledges, so it found nothing lost until its own keepalive was
    // acknowledged: the output came 1.7 s after the dialer heard it
    // again, at outages of 8 and 9 s (a keepalive and 0.7 s). Now one datagram
    // goes past the window for each packet heard, and an end with nothing left
    // to send asks to be acknowledged: 0.4 s.
    outage_cut(Way::Back, Cut::Down, keepalive_tenths(6), 64 << 10, outage_time()).await;
}

// A little output, all of it in flight when the outage began or soon
// after: nothing is left to send, so quinn never asks for the window and
// nothing the accepting end sends after the heal needs an acknowledgement. Its
// output waited for its next keepalive (5 s after the last packet it sent or
// heard) or its backed-off loss probe, whichever came first: 3.6 s after the
// dialer heard it again at each of these outages on this link, and 2.5 to 5.6 s
// on the real timers, whichever way was cut. The tests before these wrote 64
// KiB, some of it always left to send, into outages that ended as a keepalive
// was due. Each outage here is one at which the output is late without
// the accepting end's asking: 6 to 7.6 s past not answering, for a line
// and a screen and either cut (5.6 s past it, the loss probe fell at the
// heal more often than not). Late most runs, not all, so each test also
// asks that the accepting end did ask ([`Link::asked`]), which fails
// every time without it.

#[tokio::test]
async fn a_line_of_output_written_while_only_the_daemons_way_is_cut_reaches_the_dialer_soon_after_it_heals() {
    short();
    a_little_output(Cut::Down, 100, Duration::from_millis(6800)).await;
}

#[tokio::test]
async fn a_screen_of_output_written_while_only_the_daemons_way_is_cut_reaches_the_dialer_soon_after_it_heals() {
    short();
    a_little_output(Cut::Down, 1000, Duration::from_millis(6400)).await;
}

#[tokio::test]
async fn a_line_of_output_written_into_an_outage_off_the_keepalives_reaches_the_dialer_soon_after_it_heals() {
    short();
    a_little_output(Cut::Both, 100, Duration::from_millis(7200)).await;
}

#[tokio::test]
async fn a_screen_of_output_written_into_an_outage_off_the_keepalives_reaches_the_dialer_soon_after_it_heals() {
    short();
    a_little_output(Cut::Both, 1000, Duration::from_millis(6800)).await;
}

#[tokio::test]
async fn a_line_of_output_reaches_a_dialer_whose_address_changed_soon_after_the_outage_heals() {
    short();
    // The dialer's network changed before the outage: the accepting end
    // sees it at another address, and quinn makes the connection's path
    // anew there, its congestion controller with it (it keeps the old one
    // only for an IPv4 address whose port alone changed; a daemon
    // listening on `[::]` sees none of those). The new controller must
    // reach whoever sends the connection's probes as the first did: asked
    // of the first alone, a line of output came 3.6 s after the dialer
    // heard the accepting end again, for the rest of the connection's life.
    let link = Link { moves: true, asked: 1, ..Link::of(quiet_timers()) };
    a_little_output_over(link, Cut::Down, 100, Duration::from_millis(6800)).await;
}

#[tokio::test]
async fn output_whose_first_datagram_after_the_heal_is_lost_reaches_the_dialer_soon_all_the_same() {
    short();
    // What goes past the window for a probe is two datagrams, so the
    // first one lost at the heal costs nothing. (With one, the dialer
    // heard nothing until its next look, and a batch of ten emptied the
    // output into the outage. On this
    // table a look is half a second, so this passes with one too: it
    // shows a lossy heal is within the same bounds, and the two datagrams
    // are the controller's own test.)
    let link = Link { loses: 1, ..Link::of(link_timers()) };
    let (way, settle) = (Way::Back, keepalive_tenths(6));
    outage_on(link, way, Cut::Down, settle, 64 << 10, outage_time(), Keys::None, (DELAY, DELAY)).await;
}

/// `queued` bytes of output written into an outage that cuts `cut` and
/// heals `past` after not answering, on a link with a keepalive every 5 s
/// ([`quiet_timers`]), cut six tenths of one after its last exchange (as
/// the real timers' 3 s): the accepting end's next keepalive and loss
/// probe are both seconds past the heal.
async fn a_little_output(cut: Cut, queued: usize, past: Duration) {
    a_little_output_over(Link { asked: 1, ..Link::of(quiet_timers()) }, cut, queued, past).await;
}

/// [`a_little_output`], over the link `link`.
async fn a_little_output_over(link: Link, cut: Cut, queued: usize, past: Duration) {
    let (settle, lasting) = (link.timers.keepalive * 6 / 10, timers().not_answering + past);
    outage_on(link, Way::Back, cut, settle, queued, lasting, Keys::None, (DELAY, DELAY)).await;
}

#[tokio::test]
async fn output_written_while_only_the_daemons_way_of_a_jittery_link_is_cut_reaches_the_dialer_soon_after_it_heals() {
    short();
    // A link whose delay varies, 100 to 400 ms each way, as a loaded
    // machine's does (it failed so under a
    // full `just check`), and a key every fifth of a keepalive from the dialer all through
    // the cut, so the accepting end hears it all along and sends no
    // keepalive into the outage. What it loses is its output, written
    // 2.5 s before the heal, and what went past its window after it, less
    // than three loss-probe times apart: the variation makes quinn's loss
    // probe wait over 1 s, so it finds no persistent congestion. What shows
    // the outage is that the output waited: 2.5 s and a round trip or two,
    // past the 2 s or three round trips (each under 0.8 s here) that show
    // one. Before, it went at the window's pace after the losses, 5.5 s
    // after the heal. 128 KiB: what the reopening lets past the window at
    // once. The heal half a second later than the usual outage's, as
    // before the table.
    let jitter = (Duration::from_millis(100), Duration::from_millis(400));
    let lasting = outage_time() + Duration::from_millis(500);
    let settle = keepalive_tenths(6);
    outage_with(Way::Back, Cut::Down, settle, 128 << 10, lasting, Keys::ThroughTheCut, jitter).await;
}

#[tokio::test]
async fn keys_written_while_only_the_dialers_way_is_cut_reach_the_other_end_soon_after_it_heals() {
    short();
    dialers_way_cut(64 << 10, outage_time()).await;
}

#[tokio::test]
async fn a_line_of_keys_typed_while_only_the_dialers_way_is_cut_reaches_the_other_end_soon_after_it_heals() {
    short();
    dialers_way_cut(100, outage_time()).await;
}

#[tokio::test]
async fn a_line_of_keys_typed_into_a_longer_cut_of_the_dialers_way_reaches_the_other_end_soon_after_it_heals() {
    short();
    // Off the dialer's looks and the other end's keepalives.
    dialers_way_cut(100, outage_time() + Duration::from_millis(1300)).await;
}

#[tokio::test]
async fn output_written_into_a_longer_outage_reaches_the_dialer_soon_after_it_heals() {
    short();
    // Not answering longer than the usual outage, well within the idle
    // timeout.
    let lasting = outage_time() + timers().not_answering;
    assert!(lasting < link_timers().idle_timeout * 3 / 4, "{:?}", link_timers());
    outage(Way::Back, keepalive_tenths(6), 64 << 10, lasting).await;
}

#[tokio::test]
async fn an_idle_link_is_always_heard_and_never_heard_again() {
    short();
    // Nothing but keepalives, each way: each end's last acknowledgement is
    // never much older than a keepalive, so neither counts as silent, and
    // neither is told it hears the other again (which would wake a client).
    // Watched past not answering and one more look.
    let t = timers();
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("[::]:0").unwrap();
    let mut l = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let forwarder = Forwarder::to(l.local_addr()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let addrs = vec![forwarder.at.to_string()];
    let (dialed, arrived) = dialed_and_accepted(
        &dialer,
        &mut l,
        Dialed { name: "studio", addresses: &addrs, expect: Expect::Key(key.public()), alpn: ALPN },
    )
    .await;
    let (mut out, _in) = dialed.open_stream().await.unwrap();
    out.write_all(b"before").await.unwrap();
    let (_back, mut got) = arrived.accept_stream(Duration::from_secs(10)).await.unwrap();
    got.read_exact(&mut [0u8; 6]).await.unwrap();
    let mut ends = [Hearing::new(dialed.path()), Hearing::new(arrived.path())];
    // What each end has sent to be acknowledged for its own sake, as a
    // probe is ([`Path::probe`]): none goes on a link that works. (On
    // this table an idle end is acknowledged every 2.3 s or so, under not
    // answering, so the accepting end's own asking is never near: that it
    // asks for nothing on a link idle past not answering is the
    // controller's test, `an_idle_link_asks_for_no_probe`.)
    let probes = |ends: &[Hearing; 2]| ends.each_ref().map(|end| end.path().stats().frame_tx.max_data);
    let probed = probes(&ends);
    let started = Instant::now();
    let mut most = Duration::ZERO;
    while started.elapsed() < t.not_answering + t.hearing_every {
        tokio::time::sleep(t.hearing_every).await;
        for end in &mut ends {
            most = most.max(end.silent_for());
            let told = tokio::time::timeout(Duration::from_millis(1), end.heard_again()).await;
            assert!(told.is_err(), "heard again on an idle link");
            // Nor let past its window: a grant adds REOPEN_BYTES to the
            // window the counts show (a packet let past it on its own, while
            // nothing is acknowledged for not answering, shows as no limit
            // at all).
            let window = end.path().stats().path.cwnd;
            assert!(!(REOPEN_BYTES..u64::MAX).contains(&window), "granted {window} B on an idle link");
        }
    }
    eprintln!("silent for at most {most:?}");
    assert_eq!(probes(&ends), probed, "a probe on an idle link");
    // A keepalive and a round trip or two, never near not answering.
    assert!(most < t.keepalive + Duration::from_secs(2), "silent for {most:?} on a link that works");
}

/// Which end writes into the outage.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// The dialer (a client's keys).
    Out,
    /// The end that accepted (a daemon's output).
    Back,
}

/// Connect through a forwarder, wait `settle`, cut it, and once the dialer
/// hears nothing for [`not_answering`] write `queued` bytes `way`; heal it
/// `lasting` after the cut. They must arrive within 2 s of the dialer
/// hearing it again, which must be within a look and a round trip or two
/// of the heal (each look while it isn't answering sends a probe).
async fn outage(way: Way, settle: Duration, queued: usize, lasting: Duration) {
    outage_cut(way, Cut::Both, settle, queued, lasting).await;
}

/// [`outage`], cutting the ways `cut` names: the dialer must hear nothing,
/// so the other end's way is among them.
async fn outage_cut(way: Way, cut: Cut, settle: Duration, queued: usize, lasting: Duration) {
    outage_with(way, cut, settle, queued, lasting, Keys::None, (DELAY, DELAY)).await;
}

/// What the dialer types while the other end writes ([`Way::Back`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Keys {
    None,
    /// A key every fifth of a keepalive (a second of the real one) from the
    /// cut until it heals.
    ThroughTheCut,
    /// One key, this long before the cut.
    Before(Duration),
}

/// [`outage_cut`], each datagram delayed between the two `delays`, the
/// dialer typing `keys`.
async fn outage_with(
    way: Way,
    cut: Cut,
    settle: Duration,
    queued: usize,
    lasting: Duration,
    keys: Keys,
    delays: (Duration, Duration),
) {
    outage_on(Link::of(link_timers()), way, cut, settle, queued, lasting, keys, delays).await;
}

/// What an outage's link is like, beyond what is cut and its delays.
#[derive(Clone, Copy, Debug)]
struct Link {
    /// The transport timers of both ends.
    timers: Timers,
    /// The dialer's address changes, as the other end sees it, before the
    /// cut ([`Forwarder::moves`]), and an exchange each way goes over the new
    /// one.
    moves: bool,
    /// How many of the other end's first datagrams after the heal are
    /// lost ([`Forwarder::loses`]).
    loses: usize,
    /// The accepting end must have asked to be acknowledged: at least
    /// this many probes of its own went between the cut and its output
    /// arriving ([`Path::probe`]'s `MAX_DATA`, which it sends for nothing
    /// else here: none at all without the asking, 5 to 15 with it).
    /// Without the asking the output is late about nine runs in ten (of
    /// some hundred measured), not every run: now and then the dialer's
    /// first packets after the heal acknowledge something the accepting
    /// end sent that needed no acknowledgement, and quinn finds the output
    /// lost by that, or takes it for progress and sends its loss probe at
    /// once.
    asked: u64,
}

impl Link {
    fn of(timers: Timers) -> Link {
        Link { timers, moves: false, loses: 0, asked: 0 }
    }
}

/// [`outage_with`], over the link `link`.
#[allow(clippy::too_many_arguments)]
async fn outage_on(
    link: Link,
    way: Way,
    cut: Cut,
    settle: Duration,
    queued: usize,
    lasting: Duration,
    keys: Keys,
    delays: (Duration, Duration),
) {
    assert!(keys == Keys::None || way == Way::Back, "keys go only beside output");
    let t = timers();
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("[::]:0").unwrap();
    let mut l = Listener::on(socket, &key, link.timers, Arc::new(|_| {}), None).unwrap();
    let forwarder = Forwarder::jittery(l.local_addr(), delays).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), link.timers);
    let addrs = vec![forwarder.at.to_string()];
    let (dialed, arrived) = dialed_and_accepted(
        &dialer,
        &mut l,
        Dialed { name: "studio", addresses: &addrs, expect: Expect::Key(key.public()), alpn: ALPN },
    )
    .await;
    let path = dialed.path();
    let (mut out, mut out_reader) = dialed.open_stream().await.unwrap();
    out.write_all(b"before").await.unwrap();
    let (mut back, mut got) = arrived.accept_stream(Duration::from_secs(10)).await.unwrap();
    let mut buf = [0u8; 6];
    got.read_exact(&mut buf).await.unwrap();
    back.write_all(b"before").await.unwrap();
    out_reader.read_exact(&mut buf).await.unwrap();
    if link.moves {
        // The accepting end sees the dialer's next packet come from
        // another address and takes that for its path, with a transport
        // state made anew; a key and its echo go over it.
        let remote = arrived.path().remote();
        forwarder.moves();
        out.write_all(b"moved!").await.unwrap();
        got.read_exact(&mut buf).await.unwrap();
        back.write_all(b"moved!").await.unwrap();
        out_reader.read_exact(&mut buf).await.unwrap();
        assert_ne!(arrived.path().remote(), remote, "the dialer's address didn't change");
    }
    match keys {
        Keys::Before(early) => {
            tokio::time::sleep(settle - early).await;
            out.write_all(b"k").await.unwrap();
            tokio::time::sleep(early).await;
        }
        _ => tokio::time::sleep(settle).await,
    }
    let (mut send, mut recv, keyboard) = match way {
        Way::Out => (out, got, None),
        // Without keys through the cut, as before: the dialer's stream
        // ends here, and nothing reads the other end's.
        Way::Back => (back, out_reader, (keys == Keys::ThroughTheCut).then_some((out, got))),
    };
    let reader = tokio::spawn(async move {
        let mut seen = 0;
        let mut buf = vec![0u8; 65536];
        while seen < queued {
            match recv.read(&mut buf).await.unwrap() {
                0 => break,
                n => seen += n,
            }
        }
        Instant::now()
    });

    // Asked as a client asks: every look, just as the silence reaches not
    // answering, and as soon as it is heard again.
    let mut hearing = Hearing::new(dialed.path());
    let (said, mut state) = tokio::sync::watch::channel((false, None::<Instant>));
    let _hear = tokio::spawn(async move {
        let mut next = Duration::ZERO;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(next) => {}
                _ = hearing.heard_again() => {}
            }
            let silent = hearing.silent_for();
            let not_answering = silent >= not_answering();
            said.send_modify(|(was, heard)| {
                if *was && !not_answering {
                    *heard = Some(Instant::now());
                }
                *was = not_answering;
            });
            next = if not_answering { hearing_every() } else { hearing_every().min(self::not_answering() - silent) };
        }
    });

    let accepted = arrived.path();
    let probes = accepted.stats().frame_tx.max_data;
    forwarder.cut(cut, true);
    let cut_at = Instant::now();
    let typing = keyboard.map(|(mut out, got)| {
        tokio::spawn(async move {
            let _got = got;
            let mut every = tokio::time::interval(keepalive_tenths(2));
            loop {
                every.tick().await;
                out.write_all(b"k").await.unwrap();
            }
        })
    });
    tokio::time::timeout(Duration::from_secs(15), state.wait_for(|(was, _)| *was)).await.unwrap().unwrap();
    let not_answering = cut_at.elapsed();
    send.write_all(&vec![b'x'; queued]).await.unwrap();
    tokio::time::sleep_until((cut_at + lasting).into()).await;
    show("before healing", &path);
    forwarder.loses(link.loses);
    forwarder.cut(cut, false);
    let healed = Instant::now();
    if let Some(typing) = typing {
        typing.abort();
    }
    let done = tokio::time::timeout(Duration::from_secs(30), reader).await;
    show("once it arrived", &path);
    let probed = accepted.stats().frame_tx.max_data - probes;
    eprintln!("the accepting end sent {probed} max-data frames since the cut");
    let done = done.ok().map(|r| r.unwrap().duration_since(healed));
    let _ = tokio::time::timeout(Duration::from_secs(15), state.wait_for(|(_, heard)| heard.is_some())).await;
    let heard = state.borrow().1.map(|t| t.duration_since(healed));
    eprintln!(
        "{way:?}, {cut:?} cut, {lasting:?} outage: not answering {not_answering:?} after the cut; arrived {done:?} after \
         healing; heard again {heard:?} after healing"
    );
    let (Some(done), Some(heard)) = (done, heard) else { panic!("arrived {done:?}, heard again {heard:?}") };
    // Heard again within a look (when the probe goes), its round trip, and
    // the first acknowledgement's: a look and twice 300 ms (at most), and a
    // margin.
    assert!(heard < t.hearing_every + 4 * delays.1 + Duration::from_millis(900), "heard again {heard:?} after healing");
    assert!(done < heard + Duration::from_secs(2), "arrived {done:?} after healing, heard again after {heard:?}");
    assert!(probed >= link.asked, "the accepting end sent {probed} probes, not {}", link.asked);
    // Said within a look of the silence reaching not answering, never
    // before it: the silence is counted from the last acknowledgement (up
    // to a keepalive before the cut).
    assert!(not_answering + t.keepalive.max(link.timers.keepalive) >= t.not_answering, "{not_answering:?}");
    assert!(not_answering < t.not_answering + t.hearing_every + Duration::from_millis(500), "{not_answering:?}");
}

/// Connect through a forwarder, wait six tenths of a keepalive (3 s of the real
/// one), cut only the dialer's way, write `queued` bytes of keys from it
/// not answering later (by then nothing it sent has been acknowledged for
/// that long), and heal it `lasting` after the cut. The dialer is asked
/// whether it hears the other end as a client asks, at every look. It
/// hears the other end's keepalives all along, so no look says not
/// answering; but nothing it sent is acknowledged, and what it typed
/// waits, so each look sends a probe ([`Hearing::silent_for`]), and the
/// first one after the heal is acknowledged: the keys must arrive within a
/// look, the probe's round trip and their own way of the heal, and a
/// margin, and the dialer must have probed. Before the looks probed for
/// this, the first thing the dialer sent after the heal was its own loss
/// probe, backed off by what it sent into the outage: the keys came 2 to
/// 4 s after the heal on the short timers, 64 KiB or a line of them, and
/// a line 5.3 to 5.8 s after it on the real ones. With the accepting end's own
/// asking alone they came 1 to 2 s after it here, within this bound some runs,
/// so what fails every time without the looks' probes is that the dialer sent
/// none.
async fn dialers_way_cut(queued: usize, lasting: Duration) {
    let (cut, t) = (Cut::Up, timers());
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("[::]:0").unwrap();
    let mut l = Listener::on(socket, &key, link_timers(), Arc::new(|_| {}), None).unwrap();
    let forwarder = Forwarder::to(l.local_addr()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), link_timers());
    let addrs = vec![forwarder.at.to_string()];
    let (dialed, arrived) = dialed_and_accepted(
        &dialer,
        &mut l,
        Dialed { name: "studio", addresses: &addrs, expect: Expect::Key(key.public()), alpn: ALPN },
    )
    .await;
    let path = dialed.path();
    let (mut out, mut out_reader) = dialed.open_stream().await.unwrap();
    out.write_all(b"before").await.unwrap();
    let (mut back, mut got) = arrived.accept_stream(Duration::from_secs(10)).await.unwrap();
    let mut buf = [0u8; 6];
    got.read_exact(&mut buf).await.unwrap();
    back.write_all(b"before").await.unwrap();
    out_reader.read_exact(&mut buf).await.unwrap();
    tokio::time::sleep(keepalive_tenths(6)).await;
    let reader = tokio::spawn(async move {
        let mut seen = 0;
        let mut buf = vec![0u8; 65536];
        while seen < queued {
            match got.read(&mut buf).await.unwrap() {
                0 => break,
                n => seen += n,
            }
        }
        Instant::now()
    });
    // Asked as a client asks: every look, and as soon as it is heard
    // again. Whether any look said not answering.
    let mut hearing = Hearing::new(dialed.path());
    let said = Arc::new(AtomicBool::new(false));
    let hear = tokio::spawn({
        let said = said.clone();
        async move {
            let mut next = Duration::ZERO;
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(next) => {}
                    _ = hearing.heard_again() => {}
                }
                let silent = hearing.silent_for();
                if silent >= not_answering() {
                    said.store(true, Ordering::Relaxed);
                }
                next = hearing_every().min(not_answering().saturating_sub(silent)).max(Duration::from_millis(1));
            }
        }
    });
    let probes = path.stats().frame_tx.max_data;
    forwarder.cut(cut, true);
    let started = Instant::now();
    tokio::time::sleep_until((started + t.not_answering).into()).await;
    out.write_all(&vec![b'x'; queued]).await.unwrap();
    tokio::time::sleep_until((started + lasting).into()).await;
    show("before healing", &path);
    forwarder.cut(cut, false);
    let healed = Instant::now();
    let done = tokio::time::timeout(Duration::from_secs(30), reader).await;
    show("once it arrived", &path);
    hear.abort();
    let probed = path.stats().frame_tx.max_data - probes;
    let done = done.ok().map(|r| r.unwrap().duration_since(healed));
    eprintln!(
        "Out with only {cut:?} cut for {lasting:?}, {queued} B: arrived {done:?} after healing; the dialer sent \
         {probed} max-data frames since the cut"
    );
    let Some(done) = done else { panic!("never arrived") };
    assert!(!said.load(Ordering::Relaxed), "not answering, though it heard the other end all along");
    assert!(done < t.hearing_every + 4 * DELAY + Duration::from_millis(900), "arrived {done:?} after healing");
    assert!(probed > 0, "the dialer never probed");
}
