//! What a connection's end knows of its dials: the listens and dials it asked
//! for that aren't answered yet, and the dials it has, open or told to its
//! holder. A take-over may lose words on the way with the connection it had (an
//! answer, a dial ended, a dial made to it), so the relay says what the place
//! has once it is taken over
//! ([`yori_relay_protocol::frame::FromRelay::Place`]), and this end squares
//! what it knows with that.

use super::{Failed, Shared};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use tokio::sync::oneshot;
use yori_net::PublicKey;
use yori_relay_protocol::frame::{DialId, DialRefused, ListenRefused, PlaceDial, ToRelay};

/// Where the answer to a listen goes.
pub(super) type ListenAnswer = oneshot::Sender<Result<(), ListenRefused>>;

/// Where the answer to a dial goes.
pub(super) type DialAnswer = oneshot::Sender<Result<DialId, DialRefused>>;

#[derive(Default)]
pub(super) struct Dials {
    /// Listens asked for and not answered, oldest first, each with the
    /// number of the take-over whose connection it was sent on (0 for the
    /// first).
    listens: VecDeque<(ListenAnswer, u32)>,
    /// Dials asked for and not answered, by their `ask`.
    asked: HashMap<u32, Asking>,
    /// The dials this end has: those it asked for that opened, and those
    /// made to it that its holder was told of.
    known: HashSet<DialId>,
}

/// A dial asked for and not answered.
struct Asking {
    to: PublicKey,
    answer: DialAnswer,
    /// The number of the take-over whose connection it was sent on.
    sent_on: u32,
}

/// What squaring with a place's word comes to: what the holder is to be
/// told, in this order, and what is to be said to the relay after.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Squared {
    /// Dials that are gone: the holder is told each ended.
    pub ended: Vec<DialId>,
    /// Dials made to the place the holder hasn't heard of.
    pub arrived: Vec<(DialId, SocketAddr)>,
    pub say: Vec<ToRelay>,
}

impl Dials {
    /// A listen was asked for, on the connection of take-over `sent_on`.
    pub(super) fn listen(&mut self, answer: ListenAnswer, sent_on: u32) {
        self.listens.push_back((answer, sent_on));
    }

    /// The relay answered the oldest listen.
    pub(super) fn listened(&mut self, listened: Result<(), ListenRefused>) {
        if let Some((answer, _)) = self.listens.pop_front() {
            let _ = answer.send(listened);
        }
    }

    /// A dial to `to` was asked for with `ask`, on the connection of
    /// take-over `sent_on`.
    pub(super) fn dial(&mut self, ask: u32, to: PublicKey, answer: DialAnswer, sent_on: u32) {
        self.asked.insert(ask, Asking { to, answer, sent_on });
    }

    /// The relay made no dial for `ask`.
    pub(super) fn not_dialed(&mut self, ask: u32, why: DialRefused) {
        if let Some(asking) = self.asked.remove(&ask) {
            let _ = asking.answer.send(Err(why));
        }
    }

    /// The relay opened `dial` for `ask`. `false`: nobody waits for it any
    /// more, and it is to be hung up.
    pub(super) fn dialed(&mut self, ask: u32, dial: DialId) -> bool {
        let wanted = self.asked.remove(&ask).is_some_and(|asking| asking.answer.send(Ok(dial)).is_ok());
        if wanted {
            self.known.insert(dial);
        }
        wanted
    }

    /// A dial made to this end, that its holder is told of.
    pub(super) fn arrived(&mut self, dial: DialId) {
        self.known.insert(dial);
    }

    /// `dial` is over: the other end ended it, or this end hung it up.
    pub(super) fn ended(&mut self, dial: DialId) {
        self.known.remove(&dial);
    }

    /// Forget the dials asked for whose askers gave up: nobody waits for
    /// their answers.
    pub(super) fn forget_given_up(&mut self) {
        self.asked.retain(|_, asking| !asking.answer.is_closed());
    }

    /// The connection is over: whoever waits for an answer is told so,
    /// and nothing is known any more.
    pub(super) fn forget_all(&mut self) {
        *self = Dials::default();
    }

    /// Square what this end knows with what the place taken over by
    /// take-over `taken_by` has: it `listening`, and its `dials`. A dial
    /// known here and not there is gone; an answer to a dial asked for is
    /// given; what was asked on an earlier connection and never reached
    /// the relay is asked again; a dial there that nobody here wants is
    /// let go of; one made to the place that the holder never heard of is
    /// told and accepted.
    pub(super) fn square(&mut self, listening: bool, dials: &[PlaceDial], taken_by: u32) -> Squared {
        self.forget_given_up();
        let mut squared = Squared::default();
        let listed: HashSet<DialId> = dials.iter().map(number).collect();
        let gone: Vec<DialId> = self.known.iter().filter(|dial| !listed.contains(dial)).copied().collect();
        for dial in gone {
            self.known.remove(&dial);
            squared.ended.push(dial);
        }
        for dial in dials {
            match *dial {
                PlaceDial::Asked { ask, dial, open } => self.square_asked(ask, dial, open, &mut squared),
                PlaceDial::Arrived { dial, address, open } => self.square_arrived(dial, address, open, &mut squared),
            }
        }
        self.ask_again(dials, taken_by, &mut squared);
        self.listen_again(listening, taken_by, &mut squared);
        squared
    }

    /// The place has `dial`, which it asked for with `ask`.
    fn square_asked(&mut self, ask: u32, dial: DialId, open: bool, squared: &mut Squared) {
        if self.known.contains(&dial) {
            return;
        }
        match (self.asked.contains_key(&ask), open) {
            (true, true) if !self.dialed(ask, dial) => squared.say.push(ToRelay::HangUp { dial }),
            // Answered now, or still to be.
            (true, _) => {}
            (false, true) => squared.say.push(ToRelay::HangUp { dial }),
            (false, false) => squared.say.push(ToRelay::Cancel { ask }),
        }
    }

    /// The place has `dial`, made to it from `address`.
    fn square_arrived(&mut self, dial: DialId, address: SocketAddr, open: bool, squared: &mut Squared) {
        match (self.known.contains(&dial), open) {
            (true, true) => {}
            // Accepted here, and the word lost.
            (true, false) => squared.say.push(ToRelay::Accept { dial }),
            // Hung up here, and the word lost.
            (false, true) => squared.say.push(ToRelay::HangUp { dial }),
            (false, false) => {
                self.known.insert(dial);
                squared.arrived.push((dial, address));
                squared.say.push(ToRelay::Accept { dial });
            }
        }
    }

    /// Ask again for the dials asked on an earlier connection that the
    /// place doesn't have: their words never reached the relay, or its
    /// answers never came.
    fn ask_again(&mut self, dials: &[PlaceDial], taken_by: u32, squared: &mut Squared) {
        let there: HashSet<u32> = dials
            .iter()
            .filter_map(|dial| match dial {
                PlaceDial::Asked { ask, .. } => Some(*ask),
                PlaceDial::Arrived { .. } => None,
            })
            .collect();
        for (ask, asking) in &mut self.asked {
            if asking.sent_on < taken_by && !there.contains(ask) {
                asking.sent_on = taken_by;
                squared.say.push(ToRelay::Dial { ask: *ask, to: *asking.to.as_bytes() });
            }
        }
    }

    /// Answer the listens asked on an earlier connection, if the place
    /// listens; ask for them again if not.
    fn listen_again(&mut self, listening: bool, taken_by: u32, squared: &mut Squared) {
        let (earlier, later): (VecDeque<_>, VecDeque<_>) =
            std::mem::take(&mut self.listens).into_iter().partition(|(_, sent_on)| *sent_on < taken_by);
        self.listens = later;
        for (answer, _) in earlier {
            if listening {
                let _ = answer.send(Ok(()));
            } else {
                // Said after those already said on the connection now,
                // so answered after them.
                squared.say.push(ToRelay::Listen);
                self.listens.push_back((answer, taken_by));
            }
        }
    }
}

/// A place's dial's number.
fn number(dial: &PlaceDial) -> DialId {
    match *dial {
        PlaceDial::Asked { dial, .. } | PlaceDial::Arrived { dial, .. } => dial,
    }
}

/// A dial asked for, whose answer nobody has read yet. Dropped so, the
/// dial is not left behind at the relay: if the relay hasn't answered it
/// is told never mind, and if it has opened the dial, that is hung up.
pub(super) struct AskedDial<'a> {
    shared: &'a Shared,
    ask: u32,
    /// Where the answer comes, until it is read.
    answered: Option<oneshot::Receiver<Result<DialId, DialRefused>>>,
}

impl<'a> AskedDial<'a> {
    /// The dial asked for with `ask` on the connection `shared` is, whose
    /// answer comes to `answered`.
    pub(super) fn new(
        shared: &'a Shared,
        ask: u32,
        answered: oneshot::Receiver<Result<DialId, DialRefused>>,
    ) -> AskedDial<'a> {
        AskedDial { shared, ask, answered: Some(answered) }
    }

    /// The relay's answer, once it comes.
    pub(super) async fn answer(&mut self) -> Result<DialId, Failed<DialRefused>> {
        let Some(answered) = &mut self.answered else { return Err(Failed::Gone) };
        let answer = answered.await;
        self.answered = None;
        answer.map_err(|_| Failed::Gone)?.map_err(Failed::Refused)
    }
}

impl Drop for AskedDial<'_> {
    fn drop(&mut self) {
        let Some(mut answered) = self.answered.take() else { return };
        // An answer that comes after this finds nobody waiting, and the
        // connection's reader hangs the dial up itself.
        answered.close();
        match answered.try_recv() {
            Ok(Ok(dial)) => self.shared.hang_up(dial),
            _ => self.shared.sender().control(ToRelay::Cancel { ask: self.ask }),
        }
    }
}

#[cfg(test)]
mod tests;
