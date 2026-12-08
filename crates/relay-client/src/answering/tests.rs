//! Noticing a relay that stopped answering, against a deterministic
//! model of a connection to it: control frames ride a stream that sends a
//! lost one again after a probe timeout, doubling, as QUIC and TCP do;
//! packets ride datagrams that are simply lost. The relay answers each
//! `Ping`, and the far end echoes each packet typed. Time is the model's
//! own, so ten minutes take no time at all.

use super::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use yori_proto::timers::Table;
use yori_relay_protocol::frame::PING_EVERY;

/// How often a key is typed while typing.
const TYPED_EVERY: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Frame {
    Ping,
    Pong,
    Packet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Happens {
    Typed,
    PingTick,
    Arrives(Way, Frame),
    SentAgain(Way, Frame, u32),
}

#[derive(Clone, Copy, Debug)]
enum Loss {
    None,
    /// Every tenth datagram each way, from the start.
    EveryTenth,
    /// Everything both ways from this time on: a relay dropping the
    /// machine's new source port, its answers missing the old mapping.
    CutFrom(Instant),
}

struct Model {
    now: Instant,
    answering: Answering,
    queue: BinaryHeap<Reverse<(Instant, u64, Happens)>>,
    seq: u64,
    sent: [u64; 2],
    loss: Loss,
    round_trip: Duration,
    /// When the holder was told the relay isn't answering.
    words: Vec<Instant>,
    /// When the first packet typed that never got its echo went.
    first_unanswered_typed: Option<Instant>,
}

impl Model {
    fn new(loss: Loss, round_trip: Duration, typing: bool, start: Instant) -> Model {
        let mut model = Model {
            now: start,
            answering: Answering::new(&Table::REAL),
            queue: BinaryHeap::new(),
            seq: 0,
            sent: [0; 2],
            loss,
            round_trip,
            words: Vec::new(),
            first_unanswered_typed: None,
        };
        model.at(start + PING_EVERY, Happens::PingTick);
        if typing {
            model.at(start + TYPED_EVERY, Happens::Typed);
        }
        model
    }

    fn at(&mut self, when: Instant, happens: Happens) {
        self.seq += 1;
        self.queue.push(Reverse((when, self.seq, happens)));
    }

    fn lost(&mut self, way: Way) -> bool {
        let index = &mut self.sent[way as usize];
        *index += 1;
        match self.loss {
            Loss::None => false,
            Loss::EveryTenth => index.is_multiple_of(10),
            Loss::CutFrom(cut) => self.now >= cut,
        }
    }

    /// The transport's own probe timeout, before doubling.
    fn transport_timeout(&self) -> Duration {
        self.round_trip * 2 + Duration::from_millis(25)
    }

    fn send(&mut self, way: Way, frame: Frame, attempt: u32) {
        if !self.lost(way) {
            return self.at(self.now + self.round_trip / 2, Happens::Arrives(way, frame));
        }
        if frame != Frame::Packet {
            let again = self.now + self.transport_timeout() * 2u32.pow(attempt.min(10));
            self.at(again, Happens::SentAgain(way, frame, attempt + 1));
        }
    }

    fn ping(&mut self) {
        self.send(Way::Up, Frame::Ping, 0);
        self.answering.pinged(self.now);
    }

    fn happen(&mut self, happens: Happens) {
        match happens {
            Happens::Typed => {
                self.answering.sent(self.now);
                if matches!(self.loss, Loss::CutFrom(cut) if self.now >= cut) {
                    self.first_unanswered_typed.get_or_insert(self.now);
                }
                self.send(Way::Up, Frame::Packet, 0);
                self.at(self.now + TYPED_EVERY, Happens::Typed);
            }
            Happens::PingTick => {
                self.ping();
                self.at(self.now + PING_EVERY, Happens::PingTick);
            }
            Happens::Arrives(Way::Up, Frame::Ping) => self.send(Way::Down, Frame::Pong, 0),
            Happens::Arrives(Way::Up, Frame::Packet) => self.send(Way::Down, Frame::Packet, 0),
            Happens::Arrives(Way::Down, Frame::Pong) => self.answering.ponged(self.now),
            Happens::Arrives(Way::Down, _) => self.answering.heard(self.now),
            Happens::Arrives(Way::Up, Frame::Pong) => unreachable!("the relay sends no pong up"),
            Happens::SentAgain(way, frame, attempt) => self.send(way, frame, attempt),
        }
    }

    /// Run the model until `until`.
    fn run(&mut self, until: Instant) {
        while self.now < until {
            let next = self.queue.peek().map(|Reverse((when, _, _))| *when).unwrap_or(until);
            let due = self.answering.due().map(|(when, _)| when);
            if let Some(due) = due.filter(|due| *due <= next && *due <= until) {
                self.now = self.now.max(due);
                match self.answering.act(self.now, false) {
                    Some(Due::Ask) => self.ping(),
                    Some(Due::Unanswered) => self.words.push(self.now),
                    None => {}
                }
                continue;
            }
            if next > until {
                self.now = until;
                return;
            }
            let Reverse((when, _, happens)) = self.queue.pop().unwrap();
            self.now = when;
            self.happen(happens);
        }
    }
}

fn start() -> Instant {
    Instant::now()
}

#[test]
fn a_relay_that_drops_the_machine_while_it_types_is_said_unanswered_within_five_seconds_of_the_first_lost_key() {
    let start = start();
    let cut = start + Duration::from_secs(61);
    let mut model = Model::new(Loss::CutFrom(cut), Duration::from_millis(20), true, start);
    model.run(cut + Duration::from_secs(30));
    let typed = model.first_unanswered_typed.unwrap();
    let word = *model.words.first().expect("never said unanswered");
    assert!(word >= cut, "said before the relay stopped answering");
    assert!(word <= typed + Duration::from_secs(5), "said {:?} after the first lost key", word - typed);
    assert_eq!(model.words.len(), 1, "said once until something is heard again");
}

#[test]
fn an_idle_connection_whose_relay_drops_it_is_said_unanswered_within_thirteen_seconds() {
    let start = start();
    for offset in [1, 4, 9] {
        let cut = start + Duration::from_secs(60 + offset);
        let mut model = Model::new(Loss::CutFrom(cut), Duration::from_millis(20), false, start);
        model.run(cut + Duration::from_secs(30));
        let word = *model.words.first().expect("never said unanswered");
        assert!(word >= cut && word <= cut + Duration::from_secs(13), "said {:?} after the cut", word - cut);
    }
}

#[test]
fn ten_minutes_at_one_in_ten_lost_and_a_300_ms_round_trip_say_nothing() {
    for typing in [false, true] {
        let start = start();
        let mut model = Model::new(Loss::EveryTenth, Duration::from_millis(300), typing, start);
        model.run(start + Duration::from_secs(600));
        assert!(model.words.is_empty(), "typing {typing}: said unanswered at {:?}", model.words);
        assert!(model.answering.answer_wait() >= Table::REAL.relay_answer_wait);
    }
}

#[test]
fn a_take_over_proved_quiets_the_word_for_the_answer_wait_and_no_longer() {
    let start = start();
    let mut model = Model::new(Loss::None, Duration::from_millis(20), true, start);
    // Ten local moves in a row, each proved a take-over.
    for move_ in 1..=10 {
        model.run(start + Duration::from_secs(move_));
        model.answering.proved(model.now);
    }
    let cut = model.now + Duration::from_secs(4);
    model.loss = Loss::CutFrom(cut);
    model.run(cut + Duration::from_secs(30));
    let typed = model.first_unanswered_typed.unwrap();
    let word = *model.words.first().expect("never said unanswered");
    assert!(word <= typed + Duration::from_secs(5), "said {:?} after the first lost key", word - typed);
}

#[test]
fn nothing_is_said_while_a_take_over_is_under_way_and_it_is_said_once_after() {
    let start = start();
    let mut answering = Answering::new(&Table::REAL);
    answering.pinged(start);
    let past = start + Duration::from_secs(4);
    assert_eq!(answering.act(past, true), None, "a socket closed under a ping is the take-over running");
    assert_eq!(answering.act(past, false), Some(Due::Unanswered));
    assert_eq!(answering.act(past + Duration::from_secs(10), false), None, "said once");
    answering.heard(past);
    answering.pinged(past);
    assert_eq!(answering.act(past + Duration::from_secs(4), false), Some(Due::Unanswered));
}

#[test]
fn a_send_unheard_for_the_ask_time_asks_once() {
    let start = start();
    let mut answering = Answering::new(&Table::REAL);
    assert!(answering.sent(start));
    assert!(!answering.sent(start + Duration::from_millis(100)), "only the first send since heard counts");
    assert_eq!(answering.due(), Some((start + Table::REAL.relay_ask_after, Due::Ask)));
    assert_eq!(answering.act(start + Duration::from_secs(1), false), None);
    assert_eq!(answering.act(start + Duration::from_secs(2), false), Some(Due::Ask));
    answering.pinged(start + Duration::from_secs(2));
    assert_eq!(answering.due().map(|(_, due)| due), Some(Due::Unanswered), "one early ping outstanding at most");
}

#[test]
fn the_answer_wait_grows_with_the_measured_round_trip() {
    let start = start();
    let mut answering = Answering::new(&Table::REAL);
    answering.pinged(start);
    answering.ponged(start + Duration::from_millis(2000));
    // 2 s smoothed, 1 s variation: three probe timeouts of 6 s each.
    assert_eq!(answering.answer_wait(), Duration::from_secs(18));
}
