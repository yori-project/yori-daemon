//! The dials open at a dialer's place at a relay: one
//! for each machine dialed there, with every connection on it, and what
//! the relay ends meanwhile.

use crate::key::PublicKey;
use crate::relay::DialId;
use crate::relay::dialed::Route;
use crate::relay::inbox::Datagram;
use crate::relay::stable::Stables;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

/// The dials open at a place.
#[derive(Default)]
pub(super) struct Dials {
    pub(super) open: HashMap<DialId, Open>,
    pub(super) stables: Stables,
    /// While a dial is asked of the relay: the dials it ended that aren't
    /// open here. The relay's answer and its events are read apart, so
    /// the dial asked for may be ended before it is known here.
    pub(super) ended_unopened: Option<Vec<DialId>>,
}

/// The most dials kept as ended and not open, while one is asked for: a
/// relay may name any number.
const ENDED_UNOPENED: usize = 64;

/// One machine's dial.
pub(super) struct Open {
    pub(super) to: PublicKey,
    /// The address quinn knows the machine by.
    pub(super) stable: SocketAddr,
    /// The connections on it: each hears every packet the dial brings,
    /// and its endpoint takes those of its own connection.
    pub(super) routes: Vec<Arc<Route>>,
}

impl Dials {
    /// Put `route` on the dial open to the machine with the key `to`,
    /// if there is one: the dial, and its stable address.
    pub(super) fn join(&mut self, to: PublicKey, route: &Arc<Route>) -> Option<(DialId, SocketAddr)> {
        let (dial, open) = self.open.iter_mut().find(|(_, open)| open.to == to)?;
        open.routes.push(route.clone());
        Some((*dial, open.stable))
    }

    /// The relay passed `packet` on `dial`.
    pub(super) fn pass(&self, dial: DialId, packet: bytes::Bytes) {
        let Some(open) = self.open.get(&dial) else { return };
        for route in &open.routes {
            route.heard(Datagram { from: open.stable, bytes: packet.clone(), ecn: None });
        }
    }

    /// The relay ended `dial`: its connections hear nothing more, and
    /// the next dial of its machine asks for a new one.
    pub(super) fn ended(&mut self, dial: DialId) {
        let Some(open) = self.open.remove(&dial) else { return self.ended_unopened(dial) };
        for route in open.routes {
            route.end();
        }
    }

    /// The relay ended a dial that isn't open here: the one being asked
    /// for, if its answer hasn't been read yet.
    fn ended_unopened(&mut self, dial: DialId) {
        if let Some(ended) = &mut self.ended_unopened
            && ended.len() < ENDED_UNOPENED
        {
            ended.push(dial);
        }
    }

    /// The connection to the relay is over, and every dial with it.
    pub(super) fn all_ended(&mut self) {
        for (_, open) in self.open.drain() {
            for route in open.routes {
                route.end();
            }
        }
    }
}
