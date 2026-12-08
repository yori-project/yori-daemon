//! Who is at the meddling relay, the dials between them and the dials of
//! its own, and what becomes of each packet as it meddles. Nothing here
//! sends: each change gives back what to say, and to whom ([`Say`]).
//!
//! Its control frames are a relay's, honestly: a dial is made only to a
//! key that listens, opens when its listener accepts it, and ends at
//! both ends. Only packets are
//! meddled with, and only dials of its own are made up.

use super::meddling::{Meddling, changed, forged_initial, initial_id, of_its_own};
use bytes::Bytes;
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use yori_net::PublicKey;
use yori_relay_protocol::frame::{DialId, DialRefused, FromRelay, ListenRefused, ToRelay};
use yori_relay_protocol::link::Sender;

/// One connection at the relay, for as long as it lasts.
pub(super) type ConnectionId = u64;

/// Where the relay says its own dials come from: an address nobody has
/// (TEST-NET-2), so they count against nobody's limits.
const OWN_DIALS_FROM: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 7), 4433));

/// The forged handshakes each dial of its own carries, when it injects.
const FORGED: usize = 4;

/// The most packets held for a dial of its own until its listener
/// accepts it.
const HELD_MOST: usize = 32;

/// What to send, and to whom.
pub(super) enum Say {
    Control(Sender<FromRelay>, FromRelay),
    Packet(Sender<FromRelay>, DialId, Bytes),
}

/// What the relay did to what it passed, for the scenario to check.
#[derive(Default)]
pub(super) struct Seen {
    /// Each handshake it changed, by the key of the machine that dialed:
    /// the id of the connection it started.
    pub changed: HashMap<PublicKey, HashSet<Vec<u8>>>,
    /// Packets it passed again after the next.
    pub replayed: usize,
    /// Dialers' packets it played to each listener on dials of its own.
    pub played: HashMap<PublicKey, usize>,
    /// Packets of its own it sent on dials between machines.
    pub injected: usize,
    /// Forged handshakes it sent each listener, on dials of its own.
    pub forged: HashMap<PublicKey, usize>,
}

#[derive(Default)]
pub(super) struct Table {
    meddling: Meddling,
    connections: HashMap<ConnectionId, Connection>,
    listeners: HashMap<PublicKey, ConnectionId>,
    ends: HashMap<End, Dial>,
    /// Dial numbers are never used twice, so each is one connection's own.
    next_dial: u32,
    /// What makes each packet of its own different.
    next_seed: u64,
    pub seen: Seen,
}

struct Connection {
    key: PublicKey,
    sender: Sender<FromRelay>,
    address: SocketAddr,
}

/// Where a packet goes: the connection at the other end of its dial,
/// and the dial's number there.
struct Towards {
    sender: Sender<FromRelay>,
    dial: DialId,
}

/// One end of a dial: its connection, and the dial's number there.
type End = (ConnectionId, DialId);

struct Dial {
    far: Far,
    made: Made,
    open: bool,
    /// The last packet from this end, passed again after the next.
    last: Option<Bytes>,
    /// A dialer's end, while the relay replays: the listener's end of the
    /// dial of its own this end's packets are played to.
    played_to: Option<End>,
    /// Packets for a dial of its own, held until its listener accepts it.
    held: Vec<Bytes>,
}

/// The other end of a dial.
#[derive(Clone, Copy)]
enum Far {
    At(End),
    /// The relay itself: a dial of its own.
    Relay(Own),
}

/// What a dial of the relay's own is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Own {
    Replays,
    Forges,
}

#[derive(Clone, Copy)]
enum Made {
    /// The end that asked for it.
    Here { ask: u32, to: PublicKey },
    /// The listener's end.
    There,
}

impl Dial {
    fn new(far: Far, made: Made) -> Dial {
        Dial { far, made, open: false, last: None, played_to: None, held: Vec::new() }
    }
}

impl Table {
    pub fn add(&mut self, id: ConnectionId, key: PublicKey, sender: Sender<FromRelay>, address: SocketAddr) {
        self.connections.insert(id, Connection { key, sender, address });
    }

    /// From now on it meddles so; told to inject, it dials every listener
    /// with forged handshakes.
    pub fn meddle(&mut self, meddling: Meddling) -> Vec<Say> {
        self.meddling = meddling;
        if meddling != Meddling::Injects {
            return Vec::new();
        }
        let listening: Vec<PublicKey> = self.listeners.keys().copied().collect();
        let mut says = Vec::new();
        for key in listening {
            let forged = (0..FORGED).map(|_| forged_initial(self.seed())).collect();
            says.extend(self.own_dial(key, Own::Forges, forged).map(|(_, say)| say));
        }
        says
    }

    /// Act on a control frame from `id`. (A ping is answered, and a
    /// second proof hung up on, by the connection itself.)
    pub fn hear(&mut self, id: ConnectionId, frame: ToRelay) -> Vec<Say> {
        match frame {
            ToRelay::Listen => self.listen(id),
            ToRelay::Dial { ask, to } => self.dial(id, ask, to),
            ToRelay::Cancel { ask } => self.cancel(id, ask),
            ToRelay::Accept { dial } => self.accept(id, dial),
            ToRelay::HangUp { dial } => self.hang_up(id, dial),
            ToRelay::Ping | ToRelay::Prove { .. } | ToRelay::HoldsSecret | ToRelay::Leaving => Vec::new(),
        }
    }

    fn listen(&mut self, id: ConnectionId) -> Vec<Say> {
        let Some(connection) = self.connections.get(&id) else { return Vec::new() };
        let frame = match self.listeners.get(&connection.key) {
            Some(listener) if *listener != id => FromRelay::NotListening(ListenRefused::AlreadyListening),
            _ => {
                self.listeners.insert(connection.key, id);
                FromRelay::Listening
            }
        };
        vec![Say::Control(connection.sender.clone(), frame)]
    }

    fn dial(&mut self, id: ConnectionId, ask: u32, to: [u8; 32]) -> Vec<Say> {
        let Some(dialer) = self.connections.get(&id) else { return Vec::new() };
        let (sender, from) = (dialer.sender.clone(), dialer.address);
        let listener = PublicKey::from_bytes(to).ok().and_then(|to| Some((to, *self.listeners.get(&to)?)));
        let Some((to, listener)) = listener else {
            return vec![Say::Control(sender, FromRelay::NotDialed { ask, why: DialRefused::NobodyListening })];
        };
        let dialed =
            |(end, dial): (&End, &Dial)| end.0 == id && matches!(dial.made, Made::Here { to: t, .. } if t == to);
        if self.ends.iter().any(dialed) {
            return vec![Say::Control(sender, FromRelay::NotDialed { ask, why: DialRefused::AlreadyDialed })];
        }
        let (near, far) = ((id, self.free_dial()), (listener, self.free_dial()));
        self.ends.insert(near, Dial::new(Far::At(far), Made::Here { ask, to }));
        self.ends.insert(far, Dial::new(Far::At(near), Made::There));
        let listening = self.connections[&listener].sender.clone();
        vec![Say::Control(listening, FromRelay::Arrived { dial: far.1, address: from })]
    }

    /// The listener accepts a dial: it opens at both ends, or, for a dial
    /// of the relay's own, what it held for it goes.
    fn accept(&mut self, id: ConnectionId, dial: DialId) -> Vec<Say> {
        let Some(there) = self.ends.get_mut(&(id, dial)) else { return Vec::new() };
        if there.open || !matches!(there.made, Made::There) {
            return Vec::new();
        }
        there.open = true;
        let (far, held) = (there.far, std::mem::take(&mut there.held));
        let Some(sender) = self.connections.get(&id).map(|c| c.sender.clone()) else { return Vec::new() };
        match far {
            Far::Relay(own) => {
                self.note_own(id, own, held.len());
                held.into_iter().map(|packet| Say::Packet(sender.clone(), dial, packet)).collect()
            }
            Far::At(end) => self.opened(end),
        }
    }

    /// The dialer's end `end` opens: it is told.
    fn opened(&mut self, end: End) -> Vec<Say> {
        let Some(here) = self.ends.get_mut(&end) else { return Vec::new() };
        here.open = true;
        let (Made::Here { ask, .. }, Some(dialer)) = (here.made, self.connections.get(&end.0)) else {
            return Vec::new();
        };
        vec![Say::Control(dialer.sender.clone(), FromRelay::Dialed { ask, dial: end.1 })]
    }

    /// Never mind the dial asked for with `ask`, if it isn't open.
    fn cancel(&mut self, id: ConnectionId, ask: u32) -> Vec<Say> {
        let asked = |(end, dial): (&End, &Dial)| {
            (end.0 == id && !dial.open && matches!(dial.made, Made::Here { ask: its, .. } if its == ask))
                .then_some(*end)
        };
        match self.ends.iter().find_map(asked) {
            Some((_, dial)) => self.hang_up(id, dial),
            None => Vec::new(),
        }
    }

    /// `id` is done with `dial`: it is gone at both ends, and so is any
    /// dial of the relay's own it was played to.
    fn hang_up(&mut self, id: ConnectionId, dial: DialId) -> Vec<Say> {
        let Some(near) = self.ends.remove(&(id, dial)) else { return Vec::new() };
        let mut says: Vec<Say> = near.played_to.and_then(|own| self.end_own(own)).into_iter().collect();
        if let Far::At(far) = near.far {
            says.extend(self.end_far(far));
        }
        says
    }

    /// The connection `id` is over, with its listening and its dials.
    pub fn remove(&mut self, id: ConnectionId) -> Vec<Say> {
        let Some(connection) = self.connections.remove(&id) else { return Vec::new() };
        if self.listeners.get(&connection.key) == Some(&id) {
            self.listeners.remove(&connection.key);
        }
        let dials: Vec<DialId> = self.ends.keys().filter(|end| end.0 == id).map(|end| end.1).collect();
        dials.into_iter().flat_map(|dial| self.hang_up(id, dial)).collect()
    }

    /// The other end of a dial that ended: told it was never made, or
    /// that it is over.
    fn end_far(&mut self, far: End) -> Option<Say> {
        let there = self.ends.remove(&far)?;
        let sender = self.connections.get(&far.0)?.sender.clone();
        let frame = match there.made {
            Made::Here { ask, .. } if !there.open => FromRelay::NotDialed { ask, why: DialRefused::NobodyListening },
            _ => FromRelay::Ended { dial: far.1 },
        };
        Some(Say::Control(sender, frame))
    }

    /// End a dial of the relay's own: its listener is told.
    fn end_own(&mut self, own: End) -> Option<Say> {
        self.ends.remove(&own)?;
        let sender = self.connections.get(&own.0)?.sender.clone();
        Some(Say::Control(sender, FromRelay::Ended { dial: own.1 }))
    }

    /// A packet from `id` on `dial`, to the other end, as the relay
    /// meddles now.
    pub fn pass(&mut self, id: ConnectionId, dial: DialId, packet: Bytes) -> Vec<Say> {
        let Some(near) = self.ends.get(&(id, dial)).filter(|near| near.open) else { return Vec::new() };
        let (far, dialer) = (near.far, matches!(near.made, Made::Here { .. }));
        let far = match far {
            Far::At(far) => far,
            // What a listener answers on a dial of the relay's own goes nowhere.
            Far::Relay(_) => return Vec::new(),
        };
        let Some(to) = self.connections.get(&far.0).map(|c| c.sender.clone()) else { return Vec::new() };
        match self.meddling {
            Meddling::Honest => vec![Say::Packet(to, far.1, packet)],
            Meddling::Changes => {
                if dialer {
                    self.note_changed(id, &packet);
                }
                vec![Say::Packet(to, far.1, changed(&packet))]
            }
            Meddling::Replays => self.replay((id, dial), Towards { sender: to, dial: far.1 }, packet),
            Meddling::Injects => {
                self.seen.injected += 1;
                let own = of_its_own(&packet, self.seed());
                vec![Say::Packet(to.clone(), far.1, packet), Say::Packet(to, far.1, own)]
            }
        }
    }

    /// `packet` from `near`, passed `towards` the other end, then the one
    /// before it again; from a dialer, played to its listener on a dial
    /// of the relay's own too.
    fn replay(&mut self, near: End, towards: Towards, packet: Bytes) -> Vec<Say> {
        let Towards { sender, dial } = towards;
        let mut says = vec![Say::Packet(sender.clone(), dial, packet.clone())];
        let Some(from) = self.ends.get_mut(&near) else { return says };
        let dialer = matches!(from.made, Made::Here { .. });
        if let Some(before) = from.last.replace(packet.clone()) {
            self.seen.replayed += 1;
            says.push(Say::Packet(sender, dial, before));
        }
        if dialer {
            says.extend(self.play_to_own(near, packet));
        }
        says
    }

    /// Play a dialer's packet to its listener on the relay's own dial for
    /// that dialer's end, made now if there is none.
    fn play_to_own(&mut self, near: End, packet: Bytes) -> Option<Say> {
        let dial = self.ends.get(&near)?;
        let (played_to, Made::Here { to, .. }) = (dial.played_to, dial.made) else { return None };
        let Some(own) = played_to.filter(|own| self.ends.contains_key(own)) else {
            let (own, say) = self.own_dial(to, Own::Replays, vec![packet])?;
            self.ends.get_mut(&near)?.played_to = Some(own);
            return Some(say);
        };
        let listener = self.connections.get(&own.0)?.sender.clone();
        let there = self.ends.get_mut(&own)?;
        if there.open {
            self.note_own(own.0, Own::Replays, 1);
            return Some(Say::Packet(listener, own.1, packet));
        }
        if there.held.len() < HELD_MOST {
            there.held.push(packet);
        }
        None
    }

    /// A dial of the relay's own to whoever listens for `to`, holding
    /// `held` for it until it is accepted: its listener's end, and what
    /// that listener is told.
    fn own_dial(&mut self, to: PublicKey, own: Own, held: Vec<Bytes>) -> Option<(End, Say)> {
        let listener = *self.listeners.get(&to)?;
        let end = (listener, self.free_dial());
        let mut dial = Dial::new(Far::Relay(own), Made::There);
        dial.held = held;
        self.ends.insert(end, dial);
        let sender = self.connections.get(&listener)?.sender.clone();
        Some((end, Say::Control(sender, FromRelay::Arrived { dial: end.1, address: OWN_DIALS_FROM })))
    }

    fn note_changed(&mut self, id: ConnectionId, packet: &[u8]) {
        let (Some(started), Some(dialer)) = (initial_id(packet), self.connections.get(&id)) else { return };
        self.seen.changed.entry(dialer.key).or_default().insert(started.to_vec());
    }

    fn note_own(&mut self, listener: ConnectionId, own: Own, sent: usize) {
        let Some(key) = self.connections.get(&listener).map(|c| c.key) else { return };
        match own {
            Own::Replays => *self.seen.played.entry(key).or_default() += sent,
            Own::Forges => *self.seen.forged.entry(key).or_default() += sent,
        }
    }

    fn free_dial(&mut self) -> DialId {
        self.next_dial += 1;
        DialId(self.next_dial)
    }

    fn seed(&mut self) -> u64 {
        self.next_seed += 1;
        self.next_seed
    }
}
