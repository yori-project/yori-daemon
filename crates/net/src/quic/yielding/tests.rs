//! The yielding controller's decisions as pure logic: the delays it
//! measures and each move of its window; then through its quinn adapter
//! on paths simulated packet by packet ([`super::bottleneck`]), judged on
//! what a keystroke waits at the bottleneck and what a forward carries,
//! against a plain connection on the same path.

use super::bottleneck::{Path, Run, Sender, run};
use super::delays::{Delays, Telling};
use super::window::{Acks, Window};
use std::time::{Duration, Instant};

const MTU: u16 = 1200;
const PACKET: u64 = MTU as u64;
const TARGET: Duration = Duration::from_millis(5);
const BASE: Duration = Duration::from_millis(60);
/// What a measurement of few samples tells: a queue under a quarter of
/// the target, or over twice it.
const TELLING: Telling = Telling { room: Duration::from_micros(1250), far_over: Duration::from_millis(10) };

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn us(n: u64) -> Duration {
    Duration::from_micros(n)
}

#[test]
fn a_measurement_is_the_least_sample_from_its_start_over_the_base() {
    let start = Instant::now();
    let mut delays = Delays::new(start, TELLING);
    delays.sample(start, ms(60));
    delays.measure_from(start + ms(100));
    for n in 1..100 {
        delays.sample(start + ms(n), ms(62));
    }
    assert_eq!(delays.measured(start + ms(99), ms(60)), None, "nothing from its start yet");
    for n in 100..131 {
        delays.sample(start + ms(n), ms(70));
    }
    assert_eq!(delays.measured(start + ms(130), ms(60)), None, "31 samples over 30 ms: neither 32 nor a round trip");
    delays.sample(start + ms(131), ms(70));
    assert_eq!(delays.measured(start + ms(131), ms(60)), Some(ms(10)), "the 62 ms samples came before its start");
}

#[test]
fn a_few_samples_tell_room_or_a_queue_far_over_the_target_after_a_whole_round_trip() {
    for (rtt, queued) in [(ms(61), ms(1)), (ms(75), ms(15))] {
        let start = Instant::now();
        let mut delays = Delays::new(start, TELLING);
        delays.sample(start, ms(60));
        delays.measure_from(start + ms(1));
        for n in 1..=6 {
            delays.sample(start + ms(n * 10), rtt);
        }
        assert_eq!(delays.measured(start + ms(60), ms(60)), None, "{queued:?}: 6 samples over 50 ms");
        delays.sample(start + ms(70), rtt);
        assert_eq!(delays.measured(start + ms(70), ms(60)), Some(queued));
    }
}

#[test]
fn a_queue_near_the_target_is_told_by_many_samples_however_long_they_take() {
    let start = Instant::now();
    let mut delays = Delays::new(start, TELLING);
    delays.sample(start, ms(60));
    delays.measure_from(start + ms(1));
    for n in 1..=31 {
        delays.sample(start + ms(n * 10), ms(65));
    }
    assert_eq!(delays.measured(start + ms(310), ms(60)), None, "31 samples over five round trips");
    delays.sample(start + ms(320), ms(65));
    assert_eq!(delays.measured(start + ms(320), ms(60)), Some(ms(5)));
}

#[test]
fn a_longer_path_is_learned_after_two_slowdown_cycles_and_not_one() {
    let start = Instant::now();
    let mut delays = Delays::new(start, TELLING);
    delays.sample(start, ms(60));
    delays.new_cycle();
    delays.sample(start + ms(1000), ms(100));
    assert_eq!(delays.base(), Some(ms(60)), "the cycle before still counts");
    delays.new_cycle();
    delays.sample(start + ms(2000), ms(100));
    assert_eq!(delays.base(), Some(ms(100)));
}

/// An acknowledgement of a packet at `now`, its round trip `rtt`, which
/// the round trip is smoothed to as well.
fn ack(now: Instant, rtt: Duration, limited: bool) -> Acks {
    Acks { now, bytes: PACKET, rtt: Some(rtt), limited, smoothed: rtt }
}

/// Acknowledgements every millisecond after `from`, each of a round trip
/// of `rtt` and the window full, until the window acts on a measurement
/// (or turns from a slowdown): when it did.
fn measured(window: &mut Window, from: Instant, rtt: Duration) -> Instant {
    measured_as(window, from, rtt, true)
}

/// [`measured`], the window full or not as `limited` says.
fn measured_as(window: &mut Window, from: Instant, rtt: Duration, limited: bool) -> Instant {
    let measuring = window.measuring_from();
    for n in 1..=5_000 {
        let now = from + ms(n);
        window.acked(ack(now, rtt, limited));
        if window.measuring_from() != measuring {
            return now;
        }
    }
    panic!("nothing measured in 5 s");
}

/// A window probed from its first 10 packets to 40 500 bytes on a path
/// of [`BASE`]: when it was.
fn probed(start: Instant) -> (Window, Instant) {
    let mut window = Window::new(TARGET, start, MTU);
    window.acked(ack(start, BASE, true));
    let mut now = start;
    for bytes in [18_000, 27_000, 40_500] {
        now = measured(&mut window, now, BASE);
        assert_eq!(window.bytes(), bytes);
    }
    (window, now)
}

#[test]
fn probing_grows_half_the_window_each_measurement_while_it_is_full_and_the_queue_reads_empty() {
    let start = Instant::now();
    let (mut window, now) = probed(start);
    measured_as(&mut window, now, BASE, false);
    assert_eq!(window.bytes(), 40_500, "a window not full has shown nothing of the path");
}

#[test]
fn probing_ends_once_the_queue_reads_and_what_is_over_the_target_goes() {
    let (mut window, now) = probed(Instant::now());
    let now = measured(&mut window, now, ms(85));
    let cut = 40_500 - 40_500 * 20 / 85;
    assert_eq!(window.bytes(), cut, "a 25 ms queue: 20 ms of the 85 ms round trip go");
    measured(&mut window, now, us(62_500));
    assert_eq!(window.bytes(), cut + cut * 2_500 / 62_500 / 2, "steady: half the room to the target");
}

#[test]
fn steady_the_window_cuts_its_excess_over_the_target_and_grows_half_its_room_under_it() {
    let start = Instant::now();
    let mut window = Window::held_steady(TARGET, start, MTU, 100 * PACKET, BASE);
    let now = measured(&mut window, start, ms(75));
    assert_eq!(window.bytes(), 120_000 - 120_000 * 10 / 75);
    measured(&mut window, now, us(62_500));
    assert_eq!(window.bytes(), 104_000 + 104_000 * 2_500 / 62_500 / 2);
}

#[test]
fn a_small_steady_window_under_the_target_still_grows_by_its_share_of_a_packet() {
    let start = Instant::now();
    let mut window = Window::held_steady(TARGET, start, MTU, 10 * PACKET, BASE);
    measured(&mut window, start, us(62_500));
    // Half the proportional room on 12 000 B over 62.5 ms is only 240 B;
    // the packet-share floor (half of a 1 200 B packet at half the target)
    // keeps a small window from stalling under mild jitter.
    assert_eq!(window.bytes(), 12_000 + PACKET / 2);
}

#[test]
fn a_queue_that_reads_empty_returns_the_window_at_once_to_the_most_it_held() {
    let start = Instant::now();
    let mut window = Window::held_steady(TARGET, start, MTU, 100 * PACKET, BASE);
    let now = measured(&mut window, start, ms(65));
    let held = 120_000 - 120_000 * 5 / 65;
    let now = measured(&mut window, now, ms(95));
    assert_eq!(window.bytes(), 120_000 - 120_000 * 30 / 95);
    let emptied = measured(&mut window, now, BASE);
    let returned = measured(&mut window, emptied, BASE);
    assert_eq!(window.bytes(), held);
    assert!(returned - emptied <= ms(30), "a packet more for each acknowledged: {:?}", returned - emptied);
    assert_eq!(window.measuring_from(), returned + ms(105), "measured once the queue it builds is all there");
}

#[test]
fn two_empty_readings_with_nothing_held_bigger_probe_again() {
    let start = Instant::now();
    let mut window = Window::held_steady(TARGET, start, MTU, 100 * PACKET, BASE);
    let mut now = start;
    for bytes in [130_000, 130_000, 195_000] {
        now = measured(&mut window, now, BASE);
        assert_eq!(window.bytes(), bytes);
    }
}

#[test]
fn a_queue_a_cut_shrinks_is_the_connections_own() {
    let start = Instant::now();
    let mut window = Window::held_steady(TARGET, start, MTU, 100 * PACKET, BASE);
    let now = measured(&mut window, start, ms(100));
    assert_eq!(window.bytes(), 78_000);
    measured(&mut window, now, ms(70));
    assert_eq!(window.bytes(), 78_000 - 78_000 * 5 / 70, "cut again by what is over");
}

#[test]
fn a_queue_a_cut_does_not_shrink_is_another_flows_or_a_longer_paths_and_once_learned_the_window_returns() {
    let start = Instant::now();
    let mut window = Window::held_steady(TARGET, start, MTU, 100 * PACKET, BASE);
    let now = measured(&mut window, start, ms(65));
    let held = window.bytes() - window.bytes() * 5 / 65;
    let mut now = measured(&mut window, now, ms(100));
    assert_eq!(window.bytes(), 78_000);
    now = measured(&mut window, now, ms(100));
    assert_eq!(window.bytes(), 2 * PACKET, "slowed down to measure the base again");
    let learned = now + Duration::from_secs(2);
    while window.bytes() != held {
        now = measured(&mut window, now, ms(100));
        assert!(now < learned, "the longer path not learned in 2 s");
    }
}

#[test]
fn a_loss_halves_the_window_once_for_what_was_sent_before_it() {
    let start = Instant::now();
    let mut window = Window::held_steady(TARGET, start, MTU, 100 * PACKET, BASE);
    window.lost(start + ms(100), start + ms(50), false);
    assert_eq!(window.bytes(), 60_000);
    window.lost(start + ms(110), start + ms(60), false);
    assert_eq!(window.bytes(), 60_000, "sent before the first loss was answered");
    window.lost(start + ms(200), start + ms(150), false);
    assert_eq!(window.bytes(), 30_000);
    window.lost(start + ms(300), start + ms(250), true);
    assert_eq!(window.bytes(), 2 * PACKET, "persistent congestion");
}

#[test]
fn soon_after_probing_ends_a_slowdown_holds_the_least_window_two_round_trips_then_doubles_back() {
    let (mut window, now) = probed(Instant::now());
    let now = measured(&mut window, now, ms(85));
    let cut = window.bytes();
    let now = measured(&mut window, now, ms(65));
    assert_eq!(window.bytes(), cut, "not due yet, and the queue at the target");
    let slowed = measured(&mut window, now, ms(65));
    assert_eq!(window.bytes(), 2 * PACKET);
    let turned = measured(&mut window, slowed, ms(65));
    assert!(turned - slowed >= ms(130), "slowed for {:?}", turned - slowed);
    assert_eq!(window.bytes(), 2 * PACKET);
    measured(&mut window, turned, ms(65));
    assert_eq!(window.bytes(), cut - cut * 5 / 65, "back to what queued nothing");
}

/// What a keystroke waits at the 99th percentile on a path of a
/// millisecond and more at 20 Mbit/s: the target, and the tail a
/// measurement's lag lets the queue take past it.
const WAIT_MOST: Duration = Duration::from_millis(8);

/// A run on `path` under the yielding controller, printed.
fn yielding(name: &str, path: Path) -> Run {
    let run = run(path, Sender::Yielding(TARGET));
    println!("{name}: {run}");
    run
}

/// What a plain connection carries on `path`.
fn plain(path: Path) -> f64 {
    run(path, Sender::Ordinary).carried
}

#[test]
fn on_paths_of_a_millisecond_to_sixty_a_keystroke_waits_about_the_target_and_the_forward_carries_the_link() {
    for base in [ms(1), ms(2), ms(5), ms(60)] {
        let run = yielding(&format!("base {base:?}"), Path { base, ..Path::HOTEL });
        assert!(run.wait(99) <= WAIT_MOST, "base {base:?}: a keystroke waited {:?}", run.wait(99));
        assert!(run.carried >= 0.9, "base {base:?}: carried {:.3} of the link", run.carried);
    }
}

#[test]
fn on_a_slow_link_a_keystroke_waits_the_target_and_a_few_packets_at_most() {
    for mbit in [1, 2] {
        let bits_per_second = mbit * 1_000_000;
        let run = yielding(&format!("{mbit} Mbit/s"), Path { bits_per_second, ..Path::HOTEL });
        // The window moves by whole packets, each 9.6 ms at 1 Mbit/s.
        let packet = Duration::from_nanos(PACKET * 8 * 1_000_000_000 / bits_per_second);
        assert!(run.wait(99) <= TARGET + packet * 3, "{mbit} Mbit/s: a keystroke waited {:?}", run.wait(99));
        assert!(run.carried >= 0.9, "{mbit} Mbit/s: carried {:.3} of the link", run.carried);
    }
}

#[test]
fn a_lone_forward_carries_nine_tenths_of_what_a_plain_connection_does() {
    let paths = [
        ("hotel", Path::HOTEL),
        ("acknowledged every second packet", Path { acked_every: 2, ..Path::HOTEL }),
        ("noise of 1 ms", Path { noise: ms(1), ..Path::HOTEL }),
        ("100 Mbit/s", Path { bits_per_second: 100_000_000, ..Path::HOTEL }),
    ];
    for (name, path) in paths {
        let (run, plain) = (yielding(name, path), plain(path));
        assert!(run.carried >= plain * 0.9, "{name}: carried {:.3}, a plain connection {plain:.3}", run.carried);
    }
}

#[test]
fn on_a_long_path_a_forward_carries_the_link_once_it_has_found_it() {
    let path = Path { base: ms(200), ..Path::HOTEL };
    let (run, plain) = (yielding("base 200ms", path), plain(path));
    assert!(run.carried >= plain * 0.8, "carried {:.3}, a plain connection {plain:.3}", run.carried);
    let found = &run.each_second[10..30];
    let carried = found.iter().sum::<f64>() / found.len() as f64;
    assert!(carried >= 0.95, "carried {carried:.3} of the link from 10 s on");
    assert!(run.wait(95) <= WAIT_MOST, "a keystroke waited {:?} at the 95th percentile", run.wait(95));
}

#[test]
fn with_one_packet_in_a_hundred_lost_a_forward_carries_most_of_what_a_plain_connection_does() {
    let path = Path { lost_per_million: 10_000, ..Path::HOTEL };
    let (run, plain) = (yielding("1% loss", path), plain(path));
    assert!(run.carried >= plain * 0.75, "carried {:.3}, a plain connection {plain:.3}", run.carried);
}

#[test]
fn once_the_path_grows_longer_a_forward_carries_the_link_again_within_two_seconds() {
    let path = Path { route_change: Some((Duration::from_secs(10), ms(100))), ..Path::HOTEL };
    let run = yielding("60 ms, then 100 ms from 10 s", path);
    let again = &run.each_second[12..17];
    let carried = again.iter().sum::<f64>() / again.len() as f64;
    assert!(carried >= 0.9, "carried {carried:.3} of the link from 12 to 17 s: {again:.2?}");
    assert!(run.wait(99) <= WAIT_MOST, "a keystroke waited {:?}", run.wait(99));
}

#[test]
fn a_forward_yields_to_a_plain_connection_and_carries_the_link_again_within_a_second_of_it_ending() {
    let path = Path { competing: Some((Duration::from_secs(10), Duration::from_secs(20))), ..Path::HOTEL };
    let run = yielding("beside a plain connection from 10 to 20 s", path);
    let beside = &run.each_second[12..20];
    assert!(beside.iter().all(|&second| second <= 0.05), "each second beside it: {beside:.2?}");
    assert!(run.each_second[21] >= 0.9, "the second after it ended: {:.2}", run.each_second[21]);
}

#[test]
fn on_a_path_whose_round_trips_vary_by_milliseconds_a_forward_is_never_held_near_its_least_window() {
    let run = yielding("noise 4ms", Path { noise: ms(4), ..Path::HOTEL });
    let started = &run.each_second[2..30];
    let least = started.iter().copied().fold(1.0, f64::min);
    assert!(least >= 0.2, "a second carried {least:.3} of the link, from 2 s on: {started:.2?}");
}

#[test]
#[ignore = "a measurement, printed: run by hand"]
fn measure_every_path() {
    let h = Path::HOTEL;
    for base in [us(500), ms(1), ms(2), ms(5), ms(10), ms(60), ms(200)] {
        yielding(&format!("base {base:?}"), Path { base, ..h });
    }
    for mbit in [1, 2, 5, 100] {
        yielding(&format!("{mbit} Mbit/s"), Path { bits_per_second: mbit * 1_000_000, ..h });
    }
    for noise in [ms(1), ms(2), ms(4)] {
        yielding(&format!("noise {noise:?}"), Path { noise, ..h });
    }
    yielding("1% loss", Path { lost_per_million: 10_000, ..h });
    yielding("acknowledged every second packet", Path { acked_every: 2, ..h });
    yielding("60 ms, then 20 ms from 10 s", Path { route_change: Some((Duration::from_secs(10), ms(20))), ..h });
    for (name, path) in
        [("hotel", h), ("base 200ms", Path { base: ms(200), ..h }), ("1% loss", Path { lost_per_million: 10_000, ..h })]
    {
        let run = run(path, Sender::Ordinary);
        println!("a plain connection, {name}: {run}");
    }
}
