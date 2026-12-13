//! A forward beside a terminal (gate M8f, Q4 and Q5): a keystroke's echo
//! with a forward sending as fast as the path allows, uploading the way
//! the keystrokes go or downloading the way their echoes come back,
//! against the same echo over the same path idle, and how fast the
//! forward goes; over a shaped link, direct and through a relay.
//!
//! Every test here takes minutes, so all are ignored by plain runs. The
//! ones that judge run in `just slow-tests`; the `measure_` ones are the
//! measurements the controller's target was chosen from, run by hand:
//! they print, and judge nothing.
//!
//! The test process runs both ends, the link and the relay, on a machine
//! that may be busy, and a busy machine adds to every round trip. So the
//! promise is judged on what is counted, not timed: how long a keystroke
//! waits in the link's queue behind the forward, exact however late the
//! test's threads run, and through a relay what waits on the device's own
//! connection to the relay as well. The echo's own round trip, which a
//! busy machine adds to, is held to a looser bound, with room for that.
//! A busy machine's scheduling reads to the controller as a queue, which
//! it yields to as it should, so what a forward carries here depends on
//! the machine: it is held to a floor that a forward crawling fails,
//! and gate M8f's 90% (Q5) is judged on a simulated bottleneck, in the
//! controller's own tests.

use crate::across::{Across, Control, Direction, Route};
use crate::bulk::Bulk;
use crate::keystrokes::{KEYSTROKE_EVERY, Keystrokes, percentile};
use crate::shaped_link::{Counts, Shape};
use std::time::Duration;

/// How long typing is timed with the path idle.
const IDLE: Duration = Duration::from_secs(10);

/// How long typing is timed with a forward sending beside it, from the
/// forward's start: its slow start counts.
const BESIDE: Duration = Duration::from_secs(20);

/// What a forward is given to send: more than the link carries while it
/// is timed, so it never runs dry.
const FORWARDED: u64 = 128 << 20;

/// What typing was like for a while.
struct Typed {
    /// Each echo's round trip.
    echoes: Vec<Duration>,
    /// What a keystroke typed then met in the link's queue the forward
    /// sends into (toward the machine for an upload, toward the device,
    /// where its echo comes back, for a download), looked at as often as
    /// keys are typed: the link's own count, exact however busy the
    /// machine running the test is.
    queued: Vec<Duration>,
    /// Through a relay, the room left on the device's connection to the
    /// relay for what waits to go, looked at with each of `queued`.
    rooms: Vec<usize>,
}

/// One measurement: typing idle, then beside a forward.
struct Measured {
    shape: Shape,
    direction: Direction,
    idle: Typed,
    beside: Typed,
    /// What the forward carried while typing was timed beside it.
    forwarded: u64,
    /// What it had carried by each second of that, from its start.
    carried: Vec<u64>,
    toward: Counts,
}

impl Measured {
    /// What a keystroke typed beside the forward waited on the device's
    /// connection to the relay, as the bytes ahead of it take to cross
    /// the link: the room with nothing waiting (the most seen) less the
    /// room then. Empty direct.
    fn waited_toward_relay(&self) -> Vec<Duration> {
        let empty = self.idle.rooms.iter().chain(&self.beside.rooms).max().copied().unwrap_or(0);
        let crossing = |bytes: usize| Duration::from_secs_f64(bytes as f64 * 8.0 / self.shape.rate as f64);
        self.beside.rooms.iter().map(|&room| crossing(empty - room)).collect()
    }

    /// The forward's rate while typing was timed beside it, in bits a
    /// second.
    fn rate(&self) -> f64 {
        self.forwarded as f64 * 8.0 / BESIDE.as_secs_f64()
    }

    /// The forward's least rate over [`SPAN`] while typing was timed
    /// beside it, in bits a second.
    fn least_rate(&self) -> f64 {
        let span = SPAN.as_secs() as usize;
        let least = self.carried.windows(span + 1).map(|w| w[span] - w[0]).min().unwrap_or(0);
        least as f64 * 8.0 / SPAN.as_secs_f64()
    }
}

/// What a forward on `control` sending the way `direction` says is
/// measured beside.
#[derive(Clone, Copy)]
struct Forwarding {
    control: Control,
    direction: Direction,
}

/// Type in a terminal across a link shaped as `shape`, reached by
/// `route`, first with the path idle, then beside a forward.
async fn measured(route: Route, shape: Shape, forwarding: Forwarding) -> Measured {
    let Forwarding { control, direction } = forwarding;
    let across = Across::connect(route, shape, control).await;
    let (keystrokes, _echoing) = across.typing().await;
    typed_for(&across, &keystrokes, direction, Duration::from_secs(1)).await;
    let idle = typed_for(&across, &keystrokes, direction, IDLE).await;
    let forward = across.forwarding(FORWARDED, direction).await;
    let (beside, carried) = tokio::join!(typed_for(&across, &keystrokes, direction, BESIDE), each_second(&forward));
    let forwarded = forward.received();
    let counts = across.link.counts();
    let toward = if direction == Direction::Upload { counts.0 } else { counts.1 };
    Measured { shape, direction, idle, beside, forwarded, carried, toward }
}

/// What `forward` has carried by each second of [`BESIDE`], from now.
async fn each_second(forward: &Bulk) -> Vec<u64> {
    let mut every = tokio::time::interval(Duration::from_secs(1));
    let mut carried = Vec::new();
    for _ in 0..=BESIDE.as_secs() {
        every.tick().await;
        carried.push(forward.received());
    }
    carried
}

/// Typing for `span`: the echoes that came meanwhile, and what waited
/// ahead of a keystroke or its echo in the queue a forward sending the
/// way `direction` says fills, looked at once a keystroke.
async fn typed_for(across: &Across, keystrokes: &Keystrokes, direction: Direction, span: Duration) -> Typed {
    keystrokes.echoes();
    let end = tokio::time::Instant::now() + span;
    let (mut queued, mut rooms) = (Vec::new(), Vec::new());
    let mut every = tokio::time::interval(KEYSTROKE_EVERY);
    while tokio::time::Instant::now() < end {
        every.tick().await;
        let (toward, back) = across.link.queued();
        queued.push(if direction == Direction::Upload { toward } else { back });
        rooms.extend(across.room_toward_relay().await);
    }
    Typed { echoes: keystrokes.echoes(), queued, rooms }
}

/// One line of a measurement's table.
fn line(name: &str, measured: &Measured) -> String {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let (idle, beside) = (&measured.idle.echoes, &measured.beside.echoes);
    let toward_relay = measured.waited_toward_relay();
    let relay = match toward_relay.is_empty() {
        true => String::new(),
        false => format!(
            " | to relay p50 {:6.1} p99 {:6.1}",
            ms(percentile(&toward_relay, 50)),
            ms(percentile(&toward_relay, 99))
        ),
    };
    format!(
        "{name:<34} {:?} echo idle p50 {:6.1} p99 {:6.1} | beside p50 {:6.1} p99 {:6.1} (+{:6.1}) | \
         queue p50 {:6.1} p99 {:6.1}{relay} | forward {:5.2} Mbit/s, {:5.2} the least {SPAN:?} | {} keys | {:?}",
        measured.direction,
        ms(percentile(idle, 50)),
        ms(percentile(idle, 99)),
        ms(percentile(beside, 50)),
        ms(percentile(beside, 99)),
        ms(percentile(beside, 99).saturating_sub(percentile(idle, 99))),
        ms(percentile(&measured.beside.queued, 50)),
        ms(percentile(&measured.beside.queued, 99)),
        measured.rate() / 1e6,
        measured.least_rate() / 1e6,
        beside.len(),
        measured.toward,
    )
}

/// Measure each of `runs`, printing each as it is done.
async fn measure(runs: &[(&str, Route, Shape, Control)], direction: Direction) {
    for &(name, route, shape, control) in runs {
        let measured = measured(route, shape, Forwarding { control, direction }).await;
        println!("{}", line(name, &measured));
    }
}

const CLEAN: Shape = Shape::HOTEL;
const LOSSY: Shape = Shape::HOTEL.lossy();

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement, printed: run by hand"]
async fn measure_the_baseline_a_forward_with_the_usual_congestion_control() {
    let runs = &[
        ("usual, direct, clean", Route::Direct, CLEAN, Control::Usual),
        ("usual, direct, 1% loss", Route::Direct, LOSSY, Control::Usual),
        ("usual, relayed, clean", Route::Relayed, CLEAN, Control::Usual),
        ("usual, relayed, 1% loss", Route::Relayed, LOSSY, Control::Usual),
    ];
    measure(runs, Direction::Upload).await;
    measure(runs, Direction::Download).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement, printed: run by hand"]
async fn measure_the_forward_connection_each_way() {
    let runs = &[
        ("forward, direct, clean", Route::Direct, CLEAN, Control::Forward),
        ("forward, relayed, clean", Route::Relayed, CLEAN, Control::Forward),
        ("forward, direct, 1 ms", Route::Direct, CLEAN.with_round_trip(Duration::from_millis(1)), Control::Forward),
        ("forward, direct, 2 ms", Route::Direct, CLEAN.with_round_trip(Duration::from_millis(2)), Control::Forward),
    ];
    measure(runs, Direction::Upload).await;
    measure(runs, Direction::Download).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement, printed: run by hand"]
async fn measure_each_target_direct_on_the_clean_link() {
    for target in [2, 3, 5, 8, 12].map(Duration::from_millis) {
        let name = format!("yielding at {target:?}, direct, clean");
        let forwarding = Forwarding { control: Control::Yielding(target), direction: Direction::Upload };
        let measured = measured(Route::Direct, CLEAN, forwarding).await;
        println!("{}", line(&name, &measured));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement, printed: run by hand"]
async fn measure_a_lone_forward_against_the_usual_congestion_control() {
    let usual = lone_forward(Control::Usual).await;
    let yielding = lone_forward(Control::Forward).await;
    let share = yielding as f64 / usual as f64 * 100.0;
    println!("a lone forward, direct, clean: {yielding} bytes yielding, {usual} usual: {share:.0}%");
}

/// The most a keystroke waits behind a forward at the 99th percentile,
/// in the link's queue and, through a relay, on the device's connection
/// to the relay. Measured 9.6 to 13.1 ms in the link's queue, clean
/// (2 ms at the most with 1% loss), and 2.5 ms at the most toward the
/// relay, at round trips of 1 to 60 ms, debug builds on a machine at load
/// 5 to 18 on 12 CPUs; 199 ms behind a forward under the usual congestion
/// control (gate M8f, Open during build row 1). Twice the most measured,
/// for a busier machine, whose late threads send in bursts the queue
/// holds for a moment.
const QUEUED_MOST: Duration = Duration::from_millis(25);

/// The most a forward adds to an echo's 99th percentile round trip, as
/// the test's clock sees it: [`QUEUED_MOST`], and the most a busy machine
/// was seen to add beyond the queue to the round trips of a test process
/// carrying a forward as well as the typing (45 ms through a relay, at
/// load 20 to 37). Measured +0 to +15 ms direct and +4 to +27 ms through
/// a relay; +178 and +363 ms under the usual congestion control.
const ECHO_RISES_MOST: Duration = Duration::from_millis(70);

/// The least a forward carries beside typing on the clean link, as a
/// share of the link: a quarter. It carried 84% to 90% direct and 53%
/// through a relay (whose process the busy machine runs too); a forward
/// crawling carries under 1% (0.13 Mbit/s once, when its
/// acknowledgements came late; 0.18 Mbit/s held at two packets).
const CARRIES_LEAST: f64 = 0.25;

/// How long the least a forward carries is judged over: a stall of a busy
/// machine's scheduling is shorter, a forward crawling longer.
const SPAN: Duration = Duration::from_secs(5);

/// The least a forward carries over any [`SPAN`] beside typing on the
/// clean link, from its start, as a share of the link: a fifth. Its
/// least was 9.5 to 13.4 Mbit/s direct and through a relay that carried
/// the link, debug builds at load 2 to 3 on 12 CPUs; a relayed forward
/// that crawled carried 0.3 to 3 Mbit/s for that long, or longer (gate
/// M8f, Open during build rows 1 and 9).
const CARRIES_LEAST_OVER_SPAN: f64 = 0.2;

/// The least a forward carries beside typing with 1% of datagrams lost,
/// in bits a second: loss holds any controller to a fraction of the link,
/// and a forward yields more to it than the usual congestion control
/// does (1.34 Mbit/s direct and 0.50 through a relay, against its 2.1 and
/// 1.6). Over what a forward crawling carries, and half the least
/// measured.
const CARRIES_LEAST_LOSSY: f64 = 0.25e6;

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "slow: run by `just slow-tests`"]
async fn a_forward_beside_a_terminal_hardly_delays_its_keystrokes_direct() {
    hardly_delays(Route::Direct, CLEAN, Floor::CLEAN).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "slow: run by `just slow-tests`"]
async fn a_forward_beside_a_terminal_hardly_delays_its_keystrokes_through_a_relay() {
    hardly_delays(Route::Relayed, CLEAN, Floor::CLEAN).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "slow: run by `just slow-tests`"]
async fn a_forward_beside_a_terminal_hardly_delays_its_keystrokes_with_loss_direct() {
    hardly_delays(Route::Direct, LOSSY, Floor::LOSSY).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "slow: run by `just slow-tests`"]
async fn a_forward_beside_a_terminal_hardly_delays_its_keystrokes_with_loss_through_a_relay() {
    hardly_delays(Route::Relayed, LOSSY, Floor::LOSSY).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "slow: run by `just slow-tests`"]
async fn a_forward_beside_a_terminal_hardly_delays_its_keystrokes_on_short_round_trips() {
    for round_trip in [1, 2, 5].map(Duration::from_millis) {
        hardly_delays(Route::Direct, CLEAN.with_round_trip(round_trip), Floor::CLEAN).await;
    }
}

/// The least a forward is to carry beside typing, in bits a second.
#[derive(Clone, Copy)]
struct Floor {
    /// While typing is timed beside it.
    whole: f64,
    /// Over any [`SPAN`] of that, where judged.
    span: Option<f64>,
}

impl Floor {
    const CLEAN: Floor =
        Floor { whole: CLEAN.rate as f64 * CARRIES_LEAST, span: Some(CLEAN.rate as f64 * CARRIES_LEAST_OVER_SPAN) };
    /// Loss holds a forward to a fraction of the link unevenly: judged on
    /// the whole only.
    const LOSSY: Floor = Floor { whole: CARRIES_LEAST_LOSSY, span: None };
}

/// Type beside the forward connection reached by `route` on a link shaped
/// as `shape`, uploading and then downloading, and judge each against
/// [`QUEUED_MOST`] and [`ECHO_RISES_MOST`], the forward carrying at least
/// `least`.
async fn hardly_delays(route: Route, shape: Shape, least: Floor) {
    for direction in [Direction::Upload, Direction::Download] {
        hardly_delays_one_way(route, shape, least, direction).await;
    }
}

async fn hardly_delays_one_way(route: Route, shape: Shape, least: Floor, direction: Direction) {
    let measured = measured(route, shape, Forwarding { control: Control::Forward, direction }).await;
    let name = format!("{route:?}, {:?}, {}/M lost", shape.round_trip, shape.lost_per_million);
    println!("{}", line(&name, &measured));
    let queued = percentile(&measured.beside.queued, 99);
    assert!(queued <= QUEUED_MOST, "a keystroke waited {queued:?} in the link's queue, at the 99th percentile");
    let toward_relay = measured.waited_toward_relay();
    assert_eq!(toward_relay.is_empty(), route == Route::Direct, "the device's connection to the relay was looked at");
    if route == Route::Relayed {
        let waited = percentile(&toward_relay, 99);
        assert!(waited <= QUEUED_MOST, "a keystroke waited {waited:?} to go to the relay, at the 99th percentile");
    }
    let rise = percentile(&measured.beside.echoes, 99).saturating_sub(percentile(&measured.idle.echoes, 99));
    assert!(rise <= ECHO_RISES_MOST, "the forward added {rise:?} to the echo's 99th percentile");
    let rate = measured.rate();
    assert!(rate >= least.whole, "the forward carried {:.2} Mbit/s, under {:.2}", rate / 1e6, least.whole / 1e6);
    if let Some(floor) = least.span {
        let rate = measured.least_rate();
        assert!(rate >= floor, "the forward carried {:.2} Mbit/s over {SPAN:?}, under {:.2}", rate / 1e6, floor / 1e6);
    }
}

/// A slow link, a phone's in a poor spot: 2 Mbit/s, where a burst a
/// fast link takes in a few milliseconds waits for a large part of a
/// second.
const SLOW: Shape = Shape { rate: 2_000_000, ..CLEAN };

/// How long a forward runs before the link is cut: long enough to be
/// sending at the link's rate.
const BEFORE_THE_OUTAGE: Duration = Duration::from_secs(5);

/// How long the link is cut: a Wi-Fi drop past `not_answering` (10 s), so
/// each end takes it for an outage.
const OUTAGE: Duration = Duration::from_secs(15);

/// How long typing is timed as the link heals, from when it is back: the
/// forward is to go on within it, not wait as long again as the outage
/// for quinn's backed-off loss probe.
const HEALING: Duration = Duration::from_secs(3);

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "slow: run by `just slow-tests`"]
async fn a_forward_downloading_through_an_outage_never_bursts_ahead_of_the_keystrokes_as_the_link_heals() {
    let across = Across::connect(Route::Direct, SLOW, Control::Forward).await;
    let (keystrokes, _echoing) = across.typing().await;
    let forward = across.forwarding(FORWARDED, Direction::Download).await;
    tokio::time::sleep(BEFORE_THE_OUTAGE).await;
    across.link.cut();
    tokio::time::sleep(OUTAGE).await;
    let before = forward.received();
    across.link.heal();
    let healing = typed_for(&across, &keystrokes, Direction::Download, HEALING).await;
    let queued = percentile(&healing.queued, 99);
    let carried = forward.received() - before;
    println!(
        "as the link healed: a keystroke waited {queued:?} at the 99th percentile; the forward carried {carried} B"
    );
    assert!(
        queued <= QUEUED_MOST,
        "a keystroke waited {queued:?} in the link's queue as it healed, at the 99th percentile"
    );
    assert!(carried > 0, "the forward carried nothing in the {HEALING:?} after the link was back");
}

/// How long a lone forward's throughput is timed, from its start.
const LONE: Duration = Duration::from_secs(20);

/// What a forward under `control`, alone on the clean link, carries in
/// [`LONE`].
async fn lone_forward(control: Control) -> u64 {
    let across = Across::connect(Route::Direct, CLEAN, control).await;
    let forward = across.forwarding(FORWARDED, Direction::Upload).await;
    tokio::time::sleep(LONE).await;
    forward.received()
}
