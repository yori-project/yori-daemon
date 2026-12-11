//! A forward beside a terminal (gate M8f, Q4 and Q5): a keystroke's echo
//! with a forward downloading as fast as the path allows, against the
//! same echo over the same path idle, and how fast the forward goes;
//! over a shaped link, direct and through a relay.
//!
//! Every test here takes minutes, so all are ignored by plain runs. The
//! ones that judge run in `just slow-tests`; the `measure_` ones are the
//! measurements the controller's target was chosen from, run by hand:
//! they print, and judge nothing. A lone forward's throughput is one of
//! those: a busy machine's scheduling reads to the controller as a
//! queue, which it yields to as it should, so what it carries here
//! depends on the machine; gate M8f's floor for it (Q5) is judged on a
//! simulated bottleneck, in the controller's own tests.
//!
//! The test process runs both ends, the link and the relay, on a machine
//! that may be busy, and a busy machine adds to every round trip. So the
//! promise is judged on what the link counts itself: how long a keystroke
//! waits in its queue behind the forward, exact however late the test's
//! threads run. The echo's own round trip, which a busy machine adds to,
//! is held to a looser bound, with room for that.

use crate::across::{Across, Control, Route};
use crate::keystrokes::{KEYSTROKE_EVERY, Keystrokes, percentile};
use crate::shaped_link::{Counts, Shape};
use std::time::Duration;
use yori_net::quic::YIELDING_TARGET;

/// How long typing is timed with the path idle.
const IDLE: Duration = Duration::from_secs(10);

/// How long typing is timed with a forward downloading beside it, from
/// the forward's start: its slow start counts.
const BESIDE: Duration = Duration::from_secs(20);

/// What a forward is given to send: more than the link carries while it
/// is timed, so it never runs dry.
const FORWARDED: u64 = 128 << 20;

/// What typing was like for a while.
struct Typed {
    /// Each echo's round trip.
    echoes: Vec<Duration>,
    /// What a keystroke typed then met in the link's queue toward the
    /// machine, looked at as often as keys are typed: the link's own
    /// count, exact however busy the machine running the test is.
    queued: Vec<Duration>,
}

/// One measurement: typing idle, then beside a forward.
struct Measured {
    idle: Typed,
    beside: Typed,
    /// What the forward carried while typing was timed beside it.
    forwarded: u64,
    toward: Counts,
}

/// Type in a terminal across a link shaped as `shape`, reached by
/// `route`, first with the path idle, then beside a forward under
/// `control`.
async fn measured(route: Route, shape: Shape, control: Control) -> Measured {
    let across = Across::connect(route, shape, control).await;
    let (keystrokes, _echoing) = across.typing().await;
    typed_for(&across, &keystrokes, Duration::from_secs(1)).await;
    let idle = typed_for(&across, &keystrokes, IDLE).await;
    let forward = across.forwarding(FORWARDED).await;
    let beside = typed_for(&across, &keystrokes, BESIDE).await;
    let forwarded = forward.received();
    Measured { idle, beside, forwarded, toward: across.link.counts().0 }
}

/// Typing for `span`: the echoes that came meanwhile, and what the link's
/// queue toward the machine held, looked at once a keystroke.
async fn typed_for(across: &Across, keystrokes: &Keystrokes, span: Duration) -> Typed {
    keystrokes.echoes();
    let end = tokio::time::Instant::now() + span;
    let mut queued = Vec::new();
    let mut every = tokio::time::interval(KEYSTROKE_EVERY);
    while tokio::time::Instant::now() < end {
        every.tick().await;
        queued.push(across.link.queued().0);
    }
    Typed { echoes: keystrokes.echoes(), queued }
}

/// One line of a measurement's table.
fn line(name: &str, measured: &Measured) -> String {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let (idle, beside) = (&measured.idle.echoes, &measured.beside.echoes);
    let rate = measured.forwarded as f64 * 8.0 / BESIDE.as_secs_f64() / 1e6;
    format!(
        "{name:<34} echo idle p50 {:6.1} p99 {:6.1} | beside p50 {:6.1} p99 {:6.1} (+{:6.1}) | \
         queue p50 {:6.1} p99 {:6.1} | forward {rate:5.2} Mbit/s | {} keys | {:?}",
        ms(percentile(idle, 50)),
        ms(percentile(idle, 99)),
        ms(percentile(beside, 50)),
        ms(percentile(beside, 99)),
        ms(percentile(beside, 99).saturating_sub(percentile(idle, 99))),
        ms(percentile(&measured.beside.queued, 50)),
        ms(percentile(&measured.beside.queued, 99)),
        beside.len(),
        measured.toward,
    )
}

/// Measure each of `runs`, printing each as it is done.
async fn measure(runs: &[(&str, Route, Shape, Control)]) {
    for &(name, route, shape, control) in runs {
        let measured = measured(route, shape, control).await;
        println!("{}", line(name, &measured));
    }
}

const CLEAN: Shape = Shape::HOTEL;
const LOSSY: Shape = Shape::HOTEL.lossy();

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement, printed: run by hand"]
async fn measure_the_baseline_a_forward_with_the_usual_congestion_control() {
    measure(&[
        ("usual, direct, clean", Route::Direct, CLEAN, Control::Usual),
        ("usual, direct, 1% loss", Route::Direct, LOSSY, Control::Usual),
        ("usual, relayed, clean", Route::Relayed, CLEAN, Control::Usual),
        ("usual, relayed, 1% loss", Route::Relayed, LOSSY, Control::Usual),
    ])
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement, printed: run by hand"]
async fn measure_each_target_direct_on_the_clean_link() {
    for target in [2, 3, 5, 8, 12].map(Duration::from_millis) {
        let name = format!("yielding at {target:?}, direct, clean");
        let measured = measured(Route::Direct, CLEAN, Control::Yielding(target)).await;
        println!("{}", line(&name, &measured));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement, printed: run by hand"]
async fn measure_the_forward_connections_controller() {
    let yielding = Control::Yielding(YIELDING_TARGET);
    measure(&[
        ("yielding, direct, clean", Route::Direct, CLEAN, yielding),
        ("yielding, direct, 1% loss", Route::Direct, LOSSY, yielding),
        ("yielding, relayed, clean", Route::Relayed, CLEAN, yielding),
        ("yielding, relayed, 1% loss", Route::Relayed, LOSSY, yielding),
    ])
    .await;
}

/// The most a keystroke waits in the link's queue behind a forward, at
/// the 99th percentile. Measured 10 to 32 ms on a machine at load 20 to
/// 30 on 12 CPUs, against 199 ms behind a forward under the usual
/// congestion control (gate M8f, Open during build row 1).
const QUEUED_MOST: Duration = Duration::from_millis(40);

/// The most a forward adds to an echo's 99th percentile round trip, as
/// the test's clock sees it: [`QUEUED_MOST`], and room for what a busy
/// machine adds to the round trips of a test process carrying a forward
/// as well as the typing (measured 0 to 29 ms direct and 21 to 54 ms
/// through a relay, against 178 and 363 ms under the usual congestion
/// control).
const ECHO_RISES_MOST: Duration = Duration::from_millis(100);

/// How long a lone forward's throughput is timed, from its start.
const LONE: Duration = Duration::from_secs(20);

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "slow: run by `just slow-tests`"]
async fn a_forward_beside_a_terminal_hardly_delays_its_keystrokes_direct() {
    hardly_delays(Route::Direct).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "slow: run by `just slow-tests`"]
async fn a_forward_beside_a_terminal_hardly_delays_its_keystrokes_through_a_relay() {
    hardly_delays(Route::Relayed).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement, printed: run by hand"]
async fn measure_a_lone_forward_against_the_usual_congestion_control() {
    let usual = lone_forward(Control::Usual).await;
    let yielding = lone_forward(Control::Yielding(YIELDING_TARGET)).await;
    let share = yielding as f64 / usual as f64 * 100.0;
    println!("a lone forward, direct, clean: {yielding} bytes yielding, {usual} usual: {share:.0}%");
}

/// Type beside a yielding forward reached by `route` on the clean link,
/// and judge it against [`QUEUED_MOST`] and [`ECHO_RISES_MOST`].
async fn hardly_delays(route: Route) {
    let measured = measured(route, CLEAN, Control::Yielding(YIELDING_TARGET)).await;
    println!("{}", line(&format!("yielding, {route:?}, clean"), &measured));
    let queued = percentile(&measured.beside.queued, 99);
    assert!(queued <= QUEUED_MOST, "a keystroke waited {queued:?} behind the forward, at the 99th percentile");
    let rise = percentile(&measured.beside.echoes, 99).saturating_sub(percentile(&measured.idle.echoes, 99));
    assert!(rise <= ECHO_RISES_MOST, "the forward added {rise:?} to the echo's 99th percentile");
    assert!(measured.forwarded > 0, "the forward carried nothing");
}

/// What a forward under `control`, alone on the clean link, carries in
/// [`LONE`].
async fn lone_forward(control: Control) -> u64 {
    let across = Across::connect(Route::Direct, CLEAN, control).await;
    let forward = across.forwarding(FORWARDED).await;
    tokio::time::sleep(LONE).await;
    forward.received()
}
