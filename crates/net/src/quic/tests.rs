//! Tests of the transport: how dials fail, the listener's limits, how a
//! connection ends, and reopening after an outage.

use super::accepting::Arrival;
use super::answered::{BUSY_NOW, NO_ANSWER};
use super::connection::Ending;
use super::reopen::{PROBE_DATAGRAMS, PROBE_EVERY, WAITED};
use super::reopening::LOOKING;
use super::said::SAY_EVERY;
use super::*;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// What a dial with no connection was, by how each address failed:
/// only every address refused is "nothing listens there"; a reason
/// of an address's own always makes it an error to say.
#[test]
fn a_dial_is_what_its_addresses_were() {
    use How::{Busy, NotListening, Other, Silent};
    let all = |hows: &[How]| How::all(hows, "why".into());
    assert_eq!(all(&[NotListening]), DialError::NotListening("why".into()));
    assert_eq!(all(&[NotListening, NotListening]), DialError::NotListening("why".into()));
    assert_eq!(all(&[Silent]), DialError::NoAnswer("why".into()));
    assert_eq!(all(&[NotListening, Silent]), DialError::NoAnswer("why".into()), "one may only be out of reach");
    assert_eq!(all(&[Busy]), DialError::Busy("why".into()));
    assert_eq!(all(&[Silent, Busy, NotListening]), DialError::Busy("why".into()));
    assert_eq!(all(&[Other]), DialError::Unreachable("why".into()));
    assert_eq!(all(&[Other, Other]), DialError::Unreachable("why".into()));
    // One address with a reason of its own beside one where nothing
    // takes a connection: an error still, told apart (a restart).
    for partly in [&[Other, NotListening][..], &[Silent, Other], &[Busy, Other]] {
        assert_eq!(all(partly), DialError::Partly("why".into()), "{partly:?}");
    }
    assert_eq!(How::of(NO_ANSWER), Silent);
    assert_eq!(How::of(NOT_LISTENING), NotListening);
    assert_eq!(How::of(BUSY_NOW), Busy);
    assert_eq!(How::of("it doesn't speak this protocol"), Other);
    assert_eq!(How::of("no socket to dial from: denied"), Other);
}

/// A connection closed here just as its machine says nothing listens
/// there ends as whichever asked first, never as both.
#[test]
fn of_a_close_here_and_its_machine_saying_not_running_the_first_decides() {
    let ending = Ending::default();
    assert!(!ending.is_not_running());
    ending.closes_here();
    assert!(!ending.not_running(), "closed here first: not for its machine to end");
    assert!(!ending.is_not_running());
    let e = quinn::ConnectionError::LocallyClosed;
    assert_eq!(Ended::of(&e, ending.is_not_running()), Ended::Closed);

    let ending = Ending::default();
    assert!(ending.not_running(), "nothing closed it first");
    ending.closes_here();
    assert!(ending.is_not_running(), "a close here after it changes nothing");
    assert!(!ending.not_running(), "ended once");
    assert_eq!(Ended::of(&e, ending.is_not_running()), Ended::NotRunning);
    // Only what this end closed: a close the other end sent, or a
    // timeout, is what it was.
    assert_eq!(Ended::of(&quinn::ConnectionError::TimedOut, true), Ended::TimedOut);
}
use futures_util::FutureExt as _;

#[test]
fn handshakes_past_their_limits_are_retried_then_refused() {
    let mut c = Counts::default();
    let direct = |ip: &str| Source::Direct(ip.parse().unwrap());
    let (a, b) = (direct("10.0.0.1"), direct("10.0.0.2"));
    // At most 4 from one address; past that one not proved is asked to
    // prove it (a spoofed one never does), and a proved one refused.
    for _ in 0..HANDSHAKES_PER_ADDRESS {
        assert_eq!(c.arrive(a, false), Arrival::Take);
    }
    assert_eq!(c.arrive(a, false), Arrival::Retry);
    assert_eq!(c.arrive(a, true), Arrival::FromThere);
    // Past 8 in all, an address not proved is asked to prove it.
    for _ in HANDSHAKES_PER_ADDRESS..RETRY_PAST {
        assert_eq!(c.arrive(b, false), Arrival::Take);
        c.by_address.insert(b, 0);
    }
    assert_eq!(c.handshakes, RETRY_PAST);
    assert_eq!(c.arrive(b, false), Arrival::Retry);
    assert_eq!(c.arrive(b, true), Arrival::Take);
    // At most 32 in all, proved or not.
    while c.handshakes < HANDSHAKES {
        assert_eq!(c.arrive(direct(&format!("10.1.0.{}", c.handshakes)), true), Arrival::Take);
    }
    assert_eq!(c.arrive(direct("10.2.0.1"), true), Arrival::Busy);
}

#[test]
fn a_kind_of_refusal_is_said_once_a_minute_with_a_count() {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let log = lines.clone();
    let said = Said::new(Arc::new(move |l| log.lock().unwrap().push(l)));
    for _ in 0..1000 {
        said.note("busy", || "busy".into());
    }
    said.note("from", || "from".into());
    assert_eq!(*lines.lock().unwrap(), ["busy", "from"]);
    // A minute on, the next says how many there were meanwhile.
    let mut last = said.last.lock().unwrap();
    let at = &mut last.get_mut("busy").unwrap().0;
    *at = at.and_then(|a| a.checked_sub(SAY_EVERY));
    drop(last);
    said.note("busy", || "busy".into());
    assert_eq!(lines.lock().unwrap()[2], "busy (1000 since this was last said)");
}

#[test]
fn a_mapped_ipv4_address_is_shown_as_ipv4() {
    let mapped: SocketAddr = "[::ffff:127.0.0.1]:4710".parse().unwrap();
    assert_eq!(canonical(mapped), "127.0.0.1:4710".parse::<SocketAddr>().unwrap());
    let v6: SocketAddr = "[::1]:4710".parse().unwrap();
    assert_eq!(canonical(v6), v6);
}

#[test]
fn a_reopening_grant_shrinks_by_what_is_acked_and_ends_in_time() {
    let now = Instant::now();
    let r = Reopen::new(now);
    assert_eq!((r.bytes(), r.left(now)), (0, 0));
    r.grant(REOPEN_BYTES, now + REOPEN_FOR);
    assert_eq!(r.bytes(), REOPEN_BYTES);
    r.acked(now, 1000);
    assert_eq!(r.left(now), REOPEN_BYTES - 1000);
    r.acked(now, REOPEN_BYTES);
    assert_eq!((r.bytes(), r.left(now)), (0, 0), "spent");
    r.grant(REOPEN_BYTES, now + REOPEN_FOR);
    assert_eq!(r.left(now + REOPEN_FOR), 0, "past its time");
    assert_eq!(r.bytes(), 0);
}

#[tokio::test]
async fn the_first_acknowledgement_after_a_silence_with_what_was_sent_meanwhile_lost_reopens() {
    let start = Instant::now();
    let told = |r: &Reopen| r.heard_again.notified().now_or_never().is_some();
    let ms = Duration::from_millis;
    // The daemon's case that came back slowly: acknowledged last a second
    // before the cut, its keepalive 4 s into the outage, its output after
    // 10 s, and the dialer heard again 12 s after the cut. What it sent had
    // waited only 8 s; nothing had been acknowledged for 13 s.
    let r = Reopen::new(start);
    r.acknowledged(start);
    r.sent(start + ms(5_000), true);
    r.sent(start + ms(11_000), true);
    let back = start + ms(13_000);
    r.acknowledged(back);
    r.lost(back, true);
    assert_eq!(r.bytes(), REOPEN_BYTES);
    assert_eq!(r.acked_at(), back);
    assert!(told(&r));
    assert!(!told(&r), "told once");
    r.acknowledged(back + ms(300));
    r.lost(back + ms(300), true);
    assert!(!told(&r), "and not for what follows");
    // Not silent long enough.
    let r = Reopen::new(start);
    r.acknowledged(start + not_answering() - ms(1));
    r.lost(start + not_answering() - ms(1), true);
    assert_eq!((r.bytes(), told(&r)), (0, false), "not silent long enough");
    // Silent, but nothing found lost with it, or only a packet or two
    // close together: no outage.
    for persistent in [None, Some(false)] {
        let r = Reopen::new(start);
        r.acknowledged(start + 2 * not_answering());
        if let Some(persistent) = persistent {
            r.lost(start + 2 * not_answering(), persistent);
        }
        assert_eq!((r.bytes(), told(&r)), (0, false), "{persistent:?}");
    }
    // Or nothing lost, but something that waited through the outage
    // acknowledged at last (only the other end's way was cut).
    let r = Reopen::new(start);
    r.acknowledged(start);
    r.acknowledges(start + ms(4_000), ms(300));
    r.acknowledged(start + ms(13_000));
    assert_eq!((r.bytes(), told(&r)), (REOPEN_BYTES, true), "waited through it");
    // Lost, but found by something else than the acknowledgement that
    // ended the silence (a later one, after a packet sent).
    let r = Reopen::new(start);
    r.acknowledged(start + 2 * not_answering());
    r.sent(start + 2 * not_answering() + ms(10), false);
    r.lost(start + 2 * not_answering() + ms(50), true);
    assert_eq!((r.bytes(), told(&r)), (0, false), "another time");
}

#[tokio::test]
async fn output_written_into_an_outage_of_its_own_way_shortly_before_it_heals_is_let_go() {
    // Only the daemon's way cut: it
    // hears the dialer all along, so its keepalive never goes, and what
    // it sends meanwhile only acknowledges the dialer, until its output
    // 2 s before the heal; the dialer's first acknowledgement after it
    // is of what the daemon sent after the heal, and finds the output
    // and its loss probe lost, under three loss-probe times apart: no
    // persistent congestion. The output waited 2.6 s.
    let start = Instant::now();
    let told = |r: &Reopen| r.heard_again.notified().now_or_never().is_some();
    let ms = Duration::from_millis;
    let r = Reopen::new(start);
    r.acknowledged(start);
    for at in [5_150, 7_650, 10_150] {
        r.sent(start + ms(at), false);
    }
    r.sent(start + ms(11_000), true);
    r.sent(start + ms(11_730), true);
    r.sent(start + ms(13_150), true);
    r.acknowledges(start + ms(13_150), ms(305));
    let back = start + ms(13_600);
    r.acknowledged(back);
    assert_eq!((r.bytes(), told(&r)), (0, false), "nothing in it waited");
    r.lost(back, false);
    assert_eq!((r.bytes(), told(&r)), (REOPEN_BYTES, true));
    // An idle link's keepalive lost, after 10 s and a round trip with
    // no acknowledgement (only the other end's keepalive acknowledged
    // meanwhile), found lost when its loss probe is acknowledged: it
    // waited a loss probe and a round trip. No outage.
    let r = Reopen::new(start);
    r.acknowledged(start);
    r.sent(start + ms(5_300), false);
    r.sent(start + ms(10_300), true);
    r.sent(start + ms(11_000), true);
    r.acknowledges(start + ms(11_000), ms(300));
    r.acknowledged(start + ms(11_300));
    r.lost(start + ms(11_300), false);
    assert_eq!((r.bytes(), told(&r)), (0, false), "a keepalive lost");
    // What only acknowledged the other end waited for nothing, however
    // long ago it went.
    let r = Reopen::new(start);
    r.acknowledged(start);
    r.sent(start + ms(1_000), false);
    r.sent(start + ms(11_000), true);
    r.acknowledges(start + ms(11_000), ms(300));
    r.acknowledged(start + ms(11_300));
    r.lost(start + ms(11_300), false);
    assert_eq!((r.bytes(), told(&r)), (0, false), "acknowledgements only");
    // Waited long but not silent: an acknowledgement 9 s before.
    let r = Reopen::new(start);
    r.acknowledged(start + ms(4_000));
    r.sent(start + ms(5_000), true);
    r.acknowledged(start + ms(13_000));
    r.lost(start + ms(13_000), false);
    assert_eq!((r.bytes(), told(&r)), (0, false), "not silent long enough");
}

#[tokio::test]
async fn an_acknowledgement_of_only_what_needed_none_leaves_the_silence_to_the_next() {
    // The daemon's case that came back 3 s late: its last packet before the
    // cut only acknowledged a key from the dialer, which got it but whose
    // acknowledgement of it went into the outage. After the heal the
    // dialer's probe acknowledges that packet and nothing sent into the
    // outage, so quinn finds nothing lost with it; the acknowledgement of
    // what the daemon sent next finds its output lost.
    let start = Instant::now();
    let told = |r: &Reopen| r.heard_again.notified().now_or_never().is_some();
    let ms = Duration::from_millis;
    let r = Reopen::new(start);
    r.acknowledged(start);
    r.sent(start + ms(3_200), false);
    r.sent(start + ms(3_600), true);
    r.sent(start + ms(13_600), true);
    let probe = start + ms(16_250);
    r.acknowledged(probe);
    assert_eq!((r.bytes(), told(&r)), (0, false), "nothing it acknowledged waited, and nothing lost");
    assert_eq!(r.acked_at(), start, "still silent");
    r.sent(probe, true);
    r.acknowledges(probe, ms(300));
    let back = probe + ms(300);
    r.acknowledged(back);
    r.lost(back, true);
    assert_eq!((r.bytes(), told(&r)), (REOPEN_BYTES, true));
    assert_eq!(r.acked_at(), back);
    // A loss found with it reopens at once, and ends the silence.
    let r = Reopen::new(start);
    r.acknowledged(start);
    r.sent(start + ms(3_600), true);
    r.acknowledged(probe);
    r.lost(probe, true);
    assert_eq!((r.bytes(), told(&r), r.acked_at()), (REOPEN_BYTES, true, probe));
    r.acknowledges(probe, ms(300));
    r.acknowledged(back);
    r.lost(back, true);
    assert!(!told(&r), "told once");
    // An idle link: what only acknowledged, acknowledged in passing
    // after 10 s, then the keepalive within a round trip. No outage.
    let r = Reopen::new(start);
    r.acknowledged(start);
    r.sent(start + ms(5_300), false);
    r.acknowledged(start + ms(10_300));
    r.sent(start + ms(10_300), true);
    r.acknowledges(start + ms(10_300), ms(300));
    r.acknowledged(start + ms(10_600));
    assert_eq!((r.bytes(), told(&r)), (0, false), "an idle link");
    assert_eq!(r.acked_at(), start + ms(10_600));
}

#[test]
fn what_needs_an_acknowledgement_is_sent_after_the_window_is_asked_for() {
    use quinn::congestion::ControllerFactory as _;
    let mut c = Arc::new(Reopens::default()).build(Instant::now(), 1200);
    let reopening = c.clone_box().into_any().downcast::<Reopening>().unwrap_or_else(|_| panic!("not a Reopening"));
    let waiting = || *reopening.reopen.waiting_since.lock().unwrap();
    // Asked for its counts, then a packet that only acknowledges: quinn
    // takes the time of a send before it asks for the window.
    c.window();
    let now = Instant::now();
    c.on_sent(now, 40, 1);
    assert_eq!(waiting(), None, "only an acknowledgement");
    // The time taken, then the window asked for: what goes needs an
    // acknowledgement, and the first such packet is remembered.
    let now = Instant::now();
    c.window();
    c.on_sent(now, 1200, 2);
    assert_eq!(waiting(), Some(now));
    let later = Instant::now();
    c.window();
    c.on_sent(later, 1200, 3);
    assert_eq!(waiting(), Some(now), "the first");
    // Until the next acknowledgement.
    c.on_end_acks(Instant::now(), 0, false, Some(3));
    assert_eq!(waiting(), None);
}

#[test]
fn an_idle_link_s_keepalive_acknowledged_after_two_keepalives_is_no_outage() {
    // Each end's keepalive is put off by what it hears and what it
    // sends, so on an idle link one end may get no acknowledgement for
    // two keepalives, and hear the other all along: what it sent in
    // between was an acknowledgement of the other's keepalive, then its
    // own keepalive, acknowledged at once. 10 s and a round trip
    // without an acknowledgement, but nothing lost: not an outage.
    let start = Instant::now();
    let r = Reopen::new(start);
    let told = |r: &Reopen| r.heard_again.notified().now_or_never().is_some();
    let keepalive = Timers::default().keepalive;
    let ms = Duration::from_millis;
    for round in 0..3u32 {
        let at = start + round * 2 * keepalive;
        r.acknowledges(at, ms(300));
        r.acknowledged(at + ms(1));
        r.sent(at + keepalive + ms(300), false);
        r.sent(at + 2 * keepalive, true);
        r.acknowledges(at + 2 * keepalive, ms(300));
        r.acknowledged(at + 2 * keepalive + ms(330));
        assert_eq!((r.bytes(), told(&r)), (0, false), "round {round}");
    }
}

#[test]
fn a_slow_idle_link_s_keepalive_acknowledged_after_two_keepalives_is_no_outage_either() {
    // A round trip of 2.5 s: the same phase of the keepalives leaves
    // 12.5 s between acknowledgements, each keepalive acknowledged 2.5 s
    // after it went, past a fixed 2 s but within three round trips.
    let start = Instant::now();
    let r = Reopen::new(start);
    let told = |r: &Reopen| r.heard_again.notified().now_or_never().is_some();
    let keepalive = Timers::default().keepalive;
    let (ms, rtt) = (Duration::from_millis, Duration::from_millis(2500));
    for round in 0..3u32 {
        let at = start + round * (2 * keepalive + rtt);
        r.acknowledges(at, rtt);
        r.acknowledged(at + rtt);
        r.sent(at + rtt + keepalive, false);
        r.sent(at + rtt + 2 * keepalive, true);
        r.acknowledges(at + rtt + 2 * keepalive, rtt);
        r.acknowledged(at + rtt + 2 * keepalive + rtt);
        assert_eq!((r.bytes(), told(&r)), (0, false), "round {round}");
    }
    // What waited past three round trips still shows an outage.
    r.acknowledges(start + ms(60_000), rtt);
    r.acknowledged(start + ms(60_000) + 3 * rtt);
    assert_eq!((r.bytes(), told(&r)), (REOPEN_BYTES, true));
}

#[test]
fn past_a_silence_one_packet_at_a_time_goes_past_the_window() {
    let start = Instant::now();
    let r = Reopen::new(start);
    let silent = start + not_answering();
    assert!(!r.may_probe(silent - Duration::from_millis(1)), "not silent long enough");
    // Silent since it began: the next packet may go past the window,
    // then no other for PROBE_EVERY.
    assert!(r.may_probe(silent));
    assert!(!r.may_probe(silent + PROBE_EVERY - Duration::from_millis(1)));
    assert!(r.may_probe(silent + PROBE_EVERY));
    // An acknowledgement of nothing that needed one: still silent.
    r.acknowledged(silent + 2 * PROBE_EVERY);
    assert!(r.may_probe(silent + 3 * PROBE_EVERY), "still silent");
    // Heard: none until it is silent again.
    let heard = silent + 3 * PROBE_EVERY;
    r.acknowledges(heard - Duration::from_millis(300), Duration::from_millis(300));
    r.acknowledged(heard);
    assert!(!r.may_probe(heard + PROBE_EVERY));
    assert!(r.may_probe(heard + not_answering()));
}

#[test]
fn a_probe_asked_for_lets_two_datagrams_past_the_window() {
    use quinn::congestion::ControllerFactory as _;
    let mut c = Arc::new(Reopens::default()).build(Instant::now(), 1200);
    let reopening = c.clone_box().into_any().downcast::<Reopening>().unwrap_or_else(|_| panic!("not a Reopening"));
    let window = c.window();
    assert!(window < u64::MAX, "{window}");
    // As `Path::probe` asks: quinn asks for the window twice for each
    // datagram it makes (whether it fits, then its pacing), and the
    // next two go past it; the one after them doesn't, though quinn
    // makes up to ten before it says what it sent.
    reopening.reopen.probe.store(true, Ordering::Relaxed);
    for datagram in 0..PROBE_DATAGRAMS {
        assert_eq!((c.window(), c.window()), (u64::MAX, u64::MAX), "datagram {datagram}");
    }
    assert_eq!(c.window(), window, "the next, in the same batch");
    c.on_sent(Instant::now(), 2400, 2);
    assert_eq!(c.window(), window);
    // A probe asked for is kept until quinn makes such a datagram:
    // neither a packet that only acknowledges nor a look at the
    // counts spends it.
    reopening.reopen.probe.store(true, Ordering::Relaxed);
    c.on_sent(Instant::now(), 40, 2);
    LOOKING.set(true);
    assert_eq!(c.window(), window, "a look");
    LOOKING.set(false);
    assert_eq!(c.window(), u64::MAX);
    // One small packet was all there was to send: the next batch is
    // not past the window for it.
    assert_eq!(c.window(), u64::MAX, "its pacing");
    c.on_sent(Instant::now(), 40, 3);
    assert_eq!(c.window(), window);
}

/// Whether a controller asked its watcher for a probe
/// ([`Reopen::only_acknowledged`]), taking the asking.
fn asked_for_a_probe(asks: &Asks) -> bool {
    use futures_util::FutureExt as _;
    asks.notified().now_or_never().is_some()
}

#[tokio::test]
async fn an_end_cut_off_that_only_acknowledges_asks_for_a_probe() {
    // A daemon whose way is cut: it hears its client all along, wrote
    // a little output into the outage (all of it in flight, nothing
    // left to send), and answers each packet it hears with an
    // acknowledgement alone.
    let (start, ms) = (Instant::now(), Duration::from_millis);
    let asks = Asks::default();
    let r = Reopen::asking(start, Some(asks.clone()));
    let wrote = start + not_answering();
    r.sent(wrote, true);
    // Its output hasn't waited long yet: quinn's own loss probe is
    // not backed off either.
    assert!(!r.only_acknowledged(wrote + WAITED - ms(1)));
    assert!(!asked_for_a_probe(&asks));
    // It has: each acknowledgement it sends asks for one probe, at
    // most every PROBE_EVERY.
    let waited = wrote + WAITED;
    assert!(r.only_acknowledged(waited));
    assert!(asked_for_a_probe(&asks));
    assert!(!r.only_acknowledged(waited + PROBE_EVERY - ms(1)));
    assert!(!asked_for_a_probe(&asks));
    assert!(r.only_acknowledged(waited + PROBE_EVERY));
    assert!(asked_for_a_probe(&asks));
    // The probe is acknowledged, and what was written found lost:
    // heard again, and nothing more is asked for.
    let heard = waited + PROBE_EVERY + ms(300);
    r.acknowledges(heard - ms(300), ms(300));
    r.acknowledged(heard);
    assert!(!r.only_acknowledged(heard + PROBE_EVERY));
    assert!(!asked_for_a_probe(&asks));
    // A dialer's controller has nobody to ask (it is polled): the
    // same outage asks for nothing, and puts off no probe of its own.
    // Its way looks cut to each look, which probes, from when what it
    // typed has waited long until something is acknowledged.
    let r = Reopen::new(start);
    r.sent(wrote, true);
    assert!(!r.cut_off(waited - ms(1)), "not waited long");
    assert!(r.cut_off(waited));
    assert!(!r.only_acknowledged(waited));
    assert!(r.may_probe(waited), "not put off");
    r.acknowledges(heard - ms(300), ms(300));
    r.acknowledged(heard);
    assert!(!r.cut_off(heard + PROBE_EVERY), "acknowledged");
    // Nor does it look cut while it has sent nothing that must be
    // acknowledged, however long nothing is (once its own keepalive
    // has gone into an outage, that is such a packet).
    let r = Reopen::new(start);
    r.sent(wrote, false);
    assert!(!r.cut_off(wrote + 10 * not_answering()));
}

#[tokio::test]
async fn a_loss_probe_in_an_outage_asks_for_one_probe_at_most() {
    use quinn::congestion::ControllerFactory as _;
    // quinn sends its loss probes without asking for the window, so
    // they look like packets that only acknowledge, and it sends two
    // at once: in an outage they ask for one small packet more, not
    // one each (and a loss probe is backed off, so that is one every
    // few seconds). The connection began not answering ago, so
    // nothing has been acknowledged for that long all through.
    let asks = Asks::default();
    let began = Instant::now().checked_sub(not_answering()).expect("up longer than not answering");
    let mut c = Arc::new(Reopens { asks: Some(asks.clone()), ..Reopens::default() }).build(began, 1200);
    let reopening = c.clone_box().into_any().downcast::<Reopening>().unwrap_or_else(|_| panic!("not a Reopening"));
    let r = &reopening.reopen;
    // Its output: the time taken, then the window asked for.
    let wrote = Instant::now();
    c.window();
    c.on_sent(wrote, 1200, 1);
    assert_eq!(*r.waiting_since.lock().unwrap(), Some(wrote));
    // A loss probe before the output has waited long asks for nothing:
    // quinn's own timer isn't backed off yet.
    c.on_sent(wrote + WAITED - Duration::from_millis(1), 40, 2);
    assert!(!asked_for_a_probe(&asks), "not waited long");
    // Once it has, the two loss probes ask for one.
    let fired = wrote + WAITED;
    c.on_sent(fired, 40, 3);
    assert!(asked_for_a_probe(&asks), "one");
    c.on_sent(fired, 30, 4);
    assert!(!asked_for_a_probe(&asks), "and no other");
}

#[tokio::test]
async fn a_connection_s_next_controller_asks_the_same_watcher() {
    use quinn::congestion::ControllerFactory as _;
    // quinn builds a connection a new controller when the other end's
    // address changes, from the factory its transport was made with:
    // one for each connection accepted, so the new one asks whoever
    // watches that connection, as the first did.
    let asks = Asks::default();
    let factory = Arc::new(Reopens { asks: Some(asks.clone()), ..Reopens::default() });
    let began = Instant::now().checked_sub(not_answering()).expect("up longer than not answering");
    for path in 0..2 {
        let mut c = factory.clone().build(began, 1200);
        let wrote = Instant::now();
        c.window();
        c.on_sent(wrote, 1200, 1);
        c.on_sent(wrote + WAITED, 40, 2);
        assert!(asked_for_a_probe(&asks), "path {path}");
    }
    // A dialer's has none to ask.
    let mut c = Arc::new(Reopens::default()).build(began, 1200);
    let wrote = Instant::now();
    c.window();
    c.on_sent(wrote, 1200, 1);
    c.on_sent(wrote + WAITED, 40, 2);
    assert!(!asked_for_a_probe(&asks));
}

#[tokio::test]
async fn an_idle_link_asks_for_no_probe() {
    // As the idle links above: an end that goes 10 s and a round trip
    // between acknowledgements of its own keepalives, answering the
    // other's with acknowledgements alone meanwhile. Nothing it sent
    // waits long, so none of those asks for a probe: not while
    // nothing of its own waits, nor in the round trip its keepalive
    // takes.
    let (start, ms) = (Instant::now(), Duration::from_millis);
    let asks = Asks::default();
    let r = Reopen::asking(start, Some(asks.clone()));
    let keepalive = Timers::default().keepalive;
    for round in 1..=4 {
        let at = start + round * 2 * keepalive;
        assert!(!r.only_acknowledged(at - keepalive + ms(300)), "round {round}");
        r.sent(at - keepalive + ms(300), false);
        r.sent(at, true);
        assert!(!r.only_acknowledged(at + ms(100)), "round {round}, its keepalive not yet acknowledged");
        assert!(!r.cut_off(at) && !r.cut_off(at + ms(100)), "round {round}: a look would probe");
        r.sent(at + ms(100), false);
        r.acknowledges(at, ms(300));
        r.acknowledged(at + ms(330));
    }
    assert!(!asked_for_a_probe(&asks));
}

#[test]
fn every_connection_has_a_controller_that_reopens() {
    use quinn::congestion::ControllerFactory as _;
    let c = Arc::new(Reopens::default()).build(Instant::now(), 1200);
    let window = c.window();
    let Ok(reopening) = c.clone_box().into_any().downcast::<Reopening>() else { panic!("not a Reopening") };
    reopening.reopen.grant(REOPEN_BYTES, Instant::now() + REOPEN_FOR);
    assert_eq!(c.window(), window + REOPEN_BYTES, "a clone shares the grant, as `congestion_state` gives one");
}

/// A controller whose window says it is this one.
#[derive(Clone)]
struct Marked;

impl quinn::congestion::Controller for Marked {
    fn on_congestion_event(&mut self, _: Instant, _: Instant, _: bool, _: u64) {}
    fn on_mtu_update(&mut self, _: u16) {}
    fn window(&self) -> u64 {
        12_345
    }
    fn clone_box(&self) -> Box<dyn quinn::congestion::Controller> {
        Box::new(self.clone())
    }
    fn initial_window(&self) -> u64 {
        12_345
    }
    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
        self
    }
}

impl quinn::congestion::ControllerFactory for Marked {
    fn build(self: Arc<Self>, _: Instant, _: u16) -> Box<dyn quinn::congestion::Controller> {
        Box::new(Marked)
    }
}

#[test]
fn an_accepted_connection_s_controller_follows_the_one_chosen_once_its_handshake_names_it() {
    use quinn::congestion::ControllerFactory as _;
    // quinn builds an accepted connection's controller before its
    // handshake names the protocol: CUBIC until another is chosen, and the
    // chosen one from its next event, and for every path after.
    let factory = Arc::new(Reopens::default());
    let mut c = factory.clone().build(Instant::now(), 1200);
    assert_ne!(c.window(), 12_345, "CUBIC before anything is chosen");
    factory.inner.choose(Arc::new(Marked));
    c.on_sent(Instant::now(), 1200, 1);
    assert_eq!(c.window(), 12_345, "the chosen one once it is");
    assert_eq!(factory.clone().build(Instant::now(), 1200).window(), 12_345, "a new path's");
}

#[test]
fn a_forward_connection_s_controller_is_granted_nothing_past_its_window() {
    use quinn::congestion::ControllerFactory as _;
    // A forward connection's controller yields: once the other end is
    // heard again after an outage, nothing it carries may burst into the
    // path's bottleneck ahead of the terminals' keys, which go again then
    // too (gate M8f, Q4). Neither the dialing end's nor the accepting
    // end's, once its handshake names the protocol; quinn's CUBIC is.
    let accepted = Arc::new(Reopens::default());
    accepted.inner.choose(super::forward::congestion());
    let ends = [
        ("dialing", Arc::new(Reopens::forward()), 0),
        ("accepting", accepted, 0),
        ("CUBIC", Arc::new(Reopens::default()), REOPEN_BYTES),
    ];
    for (end, factory, granted) in ends {
        let mut c = factory.build(Instant::now(), 1200);
        let reopening = c.clone_box().into_any().downcast::<Reopening>().unwrap_or_else(|_| panic!("not a Reopening"));
        c.on_sent(Instant::now(), 1200, 1);
        let window = c.window();
        reopening.reopen.grant(REOPEN_BYTES, Instant::now() + REOPEN_FOR);
        assert_eq!(c.window(), window + granted, "{end}");
    }
}
