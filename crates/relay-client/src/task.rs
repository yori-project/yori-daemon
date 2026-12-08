//! The one reader of a connection to a relay: it matches the relay's
//! answers to what was asked, accepts each arriving dial once the holder
//! has been told of it, and keeps the connection alive. A take-over gives
//! it the new transport connection to read from then on, and what the
//! relay says the place has squares what this end knows with it.

use super::dials::{DialAnswer, ListenAnswer, Squared};
use super::{Event, Shared};
use asking::{answering_due, answers, ping_now};
use bytes::Bytes;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;
use tokio::time::Instant;
use yori_net::PublicKey;
use yori_relay_protocol::frame::{DialId, FromRelay, MAX_PLACE_DIALS, PING_EVERY, PlaceDial, SILENT_FOR, ToRelay};
use yori_relay_protocol::link::{Received, Receiver, WhyOver};

mod asking;

/// What comes in on a transport connection: the packets read on it before
/// the relay took its proof (on a take-over, what the place's dials
/// brought ahead of `Proved`), and the rest.
pub(super) struct Incoming {
    pub receiver: Receiver<FromRelay>,
    pub ahead: Vec<(DialId, Bytes)>,
    /// The number of the take-over it was made by: 0 for none.
    pub number: u32,
}

/// What a holder asks the relay for, and where the answer goes.
pub(super) enum Request {
    Listen(ListenAnswer),
    Dial {
        ask: u32,
        to: PublicKey,
        answer: DialAnswer,
    },
    /// The connection was taken over: read this from now on. What was
    /// asked and not answered waits on: the place's word squares it.
    Read(Box<Incoming>),
    /// A take-over came to nothing: the connection is as it was.
    Unchanged,
    /// The place at the relay is gone: so is the connection.
    End,
    /// The holders are done with the place: the relay is told so on the
    /// transport connection read now, if there is one, and the connection
    /// ends.
    Leave,
}

/// Run the connection until it is over: the relay hangs up or says
/// nothing for as long as it is waited for ([`waits_for_relay`]), its
/// place is gone, every holder is, or they leave it.
/// Whoever still waits for an answer then is told it is gone.
pub(super) async fn run(
    incoming: Incoming,
    requests: mpsc::Receiver<Request>,
    events: mpsc::Sender<Event>,
    shared: Arc<Shared>,
) {
    read_until_over(incoming, requests, events, &shared).await;
    shared.dials.lock().unwrap().forget_all();
}

async fn read_until_over(
    incoming: Incoming,
    mut requests: mpsc::Receiver<Request>,
    events: mpsc::Sender<Event>,
    shared: &Shared,
) {
    let Incoming { receiver, ahead, number } = incoming;
    let (place, saying) = (Vec::new(), None);
    let mut reading =
        Reading { receiver, heard: Instant::now(), read_since: number, place, expects_place: false, saying };
    if !queue_ahead(ahead, &events) {
        return;
    }
    let mut ping = tokio::time::interval(PING_EVERY);
    loop {
        let carried_on = tokio::select! {
            received = reading.receiver.next() => reading.received(received, &mut requests, &events, shared).await,
            request = requests.recv() => match request {
                Some(Request::Leave) => {
                    reading.leaves(shared).await;
                    false
                }
                request => reading.asks(request, &events, shared),
            },
            () = said(&mut reading.saying) => {
                reading.saying = None;
                true
            }
            _ = ping.tick() => {
                ping_now(shared);
                shared.dials.lock().unwrap().forget_given_up();
                true
            }
            () = answering_due(shared) => answers(shared, &events).await,
            () = shared.sent_first.notified() => true,
            () = tokio::time::sleep_until(reading.heard + waits_for_relay(shared, reading.read_since)) => {
                // A take-over started meanwhile waits longer.
                Instant::now() < reading.heard + waits_for_relay(shared, reading.read_since)
            }
        };
        if !carried_on {
            return;
        }
    }
}

/// The transport connection read from now, and when it was last heard.
struct Reading {
    receiver: Receiver<FromRelay>,
    heard: Instant,
    /// The number of the take-over the transport connection read now was
    /// made by. One started since came to nothing, or is under way: the
    /// relay may have handed the place to it, and keeps it for the next.
    read_since: u32,
    /// What the relay has said so far of the place it was taken over
    /// with, while it says more.
    place: Vec<PlaceDial>,
    /// The relay is yet to say all the place has: only right after a
    /// take-over is it said, and never twice.
    expects_place: bool,
    /// What squaring with the place says to the relay, while it waits its
    /// turn in the queue: the reader reads on meanwhile.
    saying: Option<Saying>,
}

/// What squaring with a place says to the relay, as it is said.
type Saying = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;

/// Once what `saying` says is queued; never, while nothing is said.
async fn said(saying: &mut Option<Saying>) {
    match saying {
        Some(saying) => saying.await,
        None => std::future::pending().await,
    }
}

impl Reading {
    /// The relay sent `received`, or the transport connection is over.
    /// `false`: so is the connection.
    async fn received(
        &mut self,
        received: Result<Received<FromRelay>, WhyOver>,
        requests: &mut mpsc::Receiver<Request>,
        events: &mpsc::Sender<Event>,
        shared: &Shared,
    ) -> bool {
        let Ok(received) = received else {
            // The relay was last heard before its connection ended, not as it did.
            return match taken_over(requests, shared, self.read_since, self.heard).await {
                Some(taken_over) => self.read(taken_over, events, shared),
                None => false,
            };
        };
        self.heard = Instant::now();
        match &received {
            Received::Control(FromRelay::Pong { .. }) => shared.answering.lock().unwrap().ponged(self.heard),
            _ => shared.answering.lock().unwrap().heard(self.heard),
        }
        match received {
            Received::Packet(dial, packet, _) => queue_packet(events, Event::Packet { dial, packet }),
            Received::Control(FromRelay::Place { listening, dials, more }) => {
                self.hears_place(listening, dials, more, events, shared).await
            }
            Received::Control(frame) => hear(frame, events, shared).await,
            // From a newer relay, which may say what this build doesn't
            // know without being asked.
            Received::Unknown { .. } => true,
        }
    }

    /// A frame of what the place taken over has. `false`: the connection
    /// is over, as it came when none was waited for, or told of more dials
    /// than a place may have ([`MAX_PLACE_DIALS`]).
    async fn hears_place(
        &mut self,
        listening: bool,
        dials: Vec<PlaceDial>,
        more: bool,
        events: &mpsc::Sender<Event>,
        shared: &Shared,
    ) -> bool {
        if !self.expects_place || self.place.len() + dials.len() > MAX_PLACE_DIALS {
            return false;
        }
        self.place.extend(dials);
        if more {
            return true;
        }
        self.expects_place = false;
        self.squares(listening, events, shared).await
    }

    /// The relay has said all the place has: square what this end knows
    /// with it, telling the holder what that comes to, then saying the
    /// rest to the relay, on this take-over's connection: once a later one
    /// took over it is that one's word that squares what is to be said.
    /// `false`: the holder is gone.
    async fn squares(&mut self, listening: bool, events: &mpsc::Sender<Event>, shared: &Shared) -> bool {
        let place = std::mem::take(&mut self.place);
        let Squared { ended, arrived, say } = shared.dials.lock().unwrap().square(listening, &place, self.read_since);
        let ended = ended.into_iter().map(|dial| Event::Ended { dial });
        let arrived = arrived.into_iter().map(|(dial, address)| Event::Arrived { dial, address });
        for event in ended.chain(arrived) {
            if events.send(event).await.is_err() {
                return false;
            }
        }
        let (sender, number) = shared.sending();
        if number == self.read_since {
            self.saying = Some(Box::pin(async move { sender.control_all(say).await }));
        }
        true
    }

    /// A holder asked for `request`. `false`: the connection is over.
    fn asks(&mut self, request: Option<Request>, events: &mpsc::Sender<Event>, shared: &Shared) -> bool {
        match request {
            Some(Request::Read(taken_over)) => return self.read(*taken_over, events, shared),
            Some(Request::End) | None => return false,
            Some(Request::Unchanged) => {}
            Some(request) => ask(request, shared),
        }
        true
    }

    /// Tell the relay this machine is leaving the place, on the transport
    /// connection read now, which holds it unless a take-over this machine
    /// never heard of was taken (then the relay changes nothing for it),
    /// after every packet sent on its stream before, and wait until the
    /// relay has read it: it hangs up then (the relay protocol's answer to
    /// `Leaving`), never answering the `Ping` said after it; at most
    /// [`relay_leave_wait`](yori_proto::timers::Table::relay_leave_wait),
    /// after which the connection is closed anyway.
    async fn leaves(&mut self, shared: &Shared) {
        let sender = shared.sender();
        sender.control_after_packets(ToRelay::Leaving);
        sender.control(ToRelay::Ping);
        let hung_up = async { while self.receiver.next().await.is_ok() {} };
        tokio::time::timeout(yori_proto::timers::get().relay_leave_wait, hung_up).await.unwrap_or(());
    }

    /// Read `taken_over` from now on, after what came on it ahead of its
    /// proof. `false`: the holder is gone.
    fn read(&mut self, taken_over: Incoming, events: &mpsc::Sender<Event>, shared: &Shared) -> bool {
        let Incoming { receiver, ahead, number } = taken_over;
        (self.receiver, self.heard, self.read_since, self.place) = (receiver, Instant::now(), number, Vec::new());
        shared.cut.store(false, Ordering::Release);
        shared.answering.lock().unwrap().proved(self.heard);
        // What squaring with the place before says is that one's word no more.
        self.saying = None;
        self.expects_place = true;
        queue_ahead(ahead, events)
    }
}

/// Queue for the holder the packets a transport connection brought ahead
/// of its proof, before anything read on it. `false`: the holder is gone.
fn queue_ahead(ahead: Vec<(DialId, Bytes)>, events: &mpsc::Sender<Event>) -> bool {
    ahead.into_iter().all(|(dial, packet)| queue_packet(events, Event::Packet { dial, packet }))
}

/// Queue a packet for the holder, or drop it when it reads too slowly.
/// `false`: the holder is gone.
fn queue_packet(events: &mpsc::Sender<Event>, packet: Event) -> bool {
    !matches!(events.try_send(packet), Err(mpsc::error::TrySendError::Closed(_)))
}

/// Send a holder's request, remembering who waits for its answer and the
/// take-over whose transport connection it went out on.
pub(super) fn ask(request: Request, shared: &Shared) {
    let (sender, sent_on) = shared.sending();
    let frame = match request {
        Request::Listen(answer) => {
            shared.dials.lock().unwrap().listen(answer, sent_on);
            ToRelay::Listen
        }
        Request::Dial { ask, to, answer } => {
            shared.dials.lock().unwrap().dial(ask, to, answer, sent_on);
            ToRelay::Dial { ask, to: *to.as_bytes() }
        }
        Request::Read(_) | Request::Unchanged | Request::End | Request::Leave => return,
    };
    sender.control(frame);
    shared.holder_sent();
}

/// The transport connection read from is over: what a take-over reads in
/// its place, if one does. (The relay hangs the old one up as soon as it
/// hands its place over, which may be heard before the take-over is.)
/// Once a take-over has started since the one it was made by
/// (`read_since`), whether under way, given up or come to nothing, one is
/// waited for, until the relay was last `heard` as long ago as its
/// `Proved` said it keeps a place whose holder went quiet, for its machine
/// to take it over.
/// Otherwise the relay hung up, and the connection is over. What is asked
/// meanwhile waits for the place's word, as what was asked before does.
pub(super) async fn taken_over(
    requests: &mut mpsc::Receiver<Request>,
    shared: &Shared,
    read_since: u32,
    heard: Instant,
) -> Option<Incoming> {
    let kept_until = heard + waits_for_relay(shared, read_since);
    loop {
        let started = awaits_take_over(shared, read_since);
        let request = if started {
            tokio::time::timeout_at(kept_until, requests.recv()).await.ok().flatten()
        } else {
            requests.try_recv().ok()
        };
        match request? {
            Request::Read(taken_over) => return Some(*taken_over),
            Request::Unchanged => {}
            // No transport connection holds the place to say it on: the
            // relay keeps it for its grace.
            Request::End | Request::Leave => return None,
            asked @ (Request::Listen(_) | Request::Dial { .. }) => ask(asked, shared),
        }
    }
}

/// How long after the relay was last heard on the transport connection
/// read now, made by the take-over numbered `read_since`, the connection
/// is given up: its silence; or, once a take-over has started since
/// (under way, given up or come to nothing), as long as the relay said it
/// keeps a place, which it may have handed to a connection this machine
/// never heard `Proved` on.
fn waits_for_relay(shared: &Shared, read_since: u32) -> std::time::Duration {
    match awaits_take_over(shared, read_since) {
        true => shared.now.lock().unwrap().keeps_place,
        false => SILENT_FOR,
    }
}

/// Whether the transport connection read now, made by the take-over
/// numbered `read_since`, waits for a take-over: one has started since
/// (under way, given up or come to nothing), or this machine cut it to
/// make one ([`super::Connection::cut_from`]).
fn awaits_take_over(shared: &Shared, read_since: u32) -> bool {
    shared.take_overs.load(Ordering::Relaxed) > read_since || shared.cut.load(Ordering::Acquire)
}

/// Act on one control frame from the relay. `false`: the connection is
/// over (the holder is gone, or the relay said what it never should
/// here: `NotUnderstood` among it, as this build sends no kind a relay
/// doesn't know).
async fn hear(frame: FromRelay, events: &mpsc::Sender<Event>, shared: &Shared) -> bool {
    match frame {
        FromRelay::Arrived { dial, address } => {
            shared.dials.lock().unwrap().arrived(dial);
            // The holder hears of the dial before the relay may pass a
            // packet on it, so no packet comes from a dial it doesn't know.
            let told = events.send(Event::Arrived { dial, address }).await.is_ok();
            shared.sender().control(ToRelay::Accept { dial });
            told
        }
        FromRelay::Ended { dial } => {
            shared.dials.lock().unwrap().ended(dial);
            events.send(Event::Ended { dial }).await.is_ok()
        }
        FromRelay::Limiting => events.send(Event::Limiting).await.is_ok(),
        FromRelay::Pong { address } => {
            shared.seen_at(address);
            true
        }
        FromRelay::Challenge { .. }
        | FromRelay::Proved { .. }
        | FromRelay::Refused(_)
        | FromRelay::NotUnderstood { .. } => false,
        answered => {
            hear_answer(answered, shared);
            true
        }
    }
}

/// Give the relay's answer to a listen or a dial to whoever asked.
fn hear_answer(frame: FromRelay, shared: &Shared) {
    let mut dials = shared.dials.lock().unwrap();
    match frame {
        FromRelay::Listening => dials.listened(Ok(())),
        FromRelay::NotListening(why) => dials.listened(Err(why)),
        FromRelay::NotDialed { ask, why } => dials.not_dialed(ask, why),
        // Nobody waits for it any more: the relay needn't keep it.
        FromRelay::Dialed { ask, dial } if !dials.dialed(ask, dial) => {
            shared.sender().control(ToRelay::HangUp { dial })
        }
        _ => {}
    }
}
