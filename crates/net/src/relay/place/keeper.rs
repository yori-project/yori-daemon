//! What keeps a long-lived place at its relay: it reads the connection to
//! the relay and takes it over from elsewhere while the connection lasts
//! ([`follow`]); once it is over (its place at the relay gone, the relay
//! restarted, a take-over refused) the dials on it end, and a fresh connection
//! is made from the place's socket for the address the system reaches the relay
//! from now, after the backoff's waits ([`Backoff`]), for as long as the place is used.
//! It holds the place only weakly, and only while it makes a connection: the
//! place's last use ends it.

use super::Place;
use super::reader::{Heard, read};
use super::taking_over::NewSocket;
use crate::relay::backoff::{self, Backoff};
use crate::relay::direct::beneath::Beneath;
use crate::relay::direct::landed::SocketId;
use crate::relay::direct::on_networks::OnNetworks;
use crate::relay::follow::{Told, follow};
use crate::relay::{Outgoing, Reached};
use std::sync::{Arc, Weak};
use tokio::sync::oneshot;
use tokio::time::Instant;

/// Keep `place` at its relay, starting from `reached`, proved on its
/// socket `relay_socket`, until the place is left, or gone (`gone` says
/// so): then the connection it has is given up at the relay, its events
/// read meanwhile ([`Reached::leave`]).
pub(super) async fn keep(
    place: Weak<Place>,
    mut reached: Reached,
    mut relay_socket: SocketId,
    mut gone: oneshot::Receiver<()>,
) {
    let mut backoff = Backoff::new(yori_proto::timers::get());
    loop {
        let connected_at = Instant::now();
        match lasts(&place, reached, relay_socket, &mut gone).await {
            Lasted::Over => {}
            Lasted::Given(reached) => return reached.leave().await,
            Lasted::Left => return,
        }
        let Some(waiting) = place.upgrade().map(|held| held.waiting.subscribe()) else { return };
        let mut again = Again { wait: backoff.after_loss(connected_at.elapsed()), last: Instant::now(), waiting };
        (reached, relay_socket) = loop {
            if !again.waited(&mut gone).await {
                return;
            }
            let Some(held) = place.upgrade() else { return };
            again.last = Instant::now();
            match held.connect_again().await {
                Ok(connected) => break connected,
                Err(()) => again.wait = backoff.after_failure(),
            }
        };
    }
}

/// When a place makes its next fresh connection to the relay: `wait`
/// after the `last` attempt (or the loss), as the backoff says, but sooner
/// while any session of the place waits for it ([`backoff::due`]).
struct Again {
    wait: std::time::Duration,
    last: Instant,
    waiting: tokio::sync::watch::Receiver<usize>,
}

impl Again {
    /// Once the next attempt is due. `false`: the place is gone.
    async fn waited(&mut self, gone: &mut oneshot::Receiver<()>) -> bool {
        let waiting = self.waiting.clone();
        let waits = move || *waiting.borrow() > 0;
        tokio::select! {
            due = backoff::due(self.last, self.wait, waits, &mut self.waiting) => due,
            _ = &mut *gone => false,
        }
    }
}

/// How a connection to the relay ended.
enum Lasted {
    /// It is over: a fresh one is to be made.
    Over,
    /// The place is gone, or was left before it took this one: it is to
    /// be given up.
    Given(Reached),
    /// The place was left, and the connection given up already.
    Left,
}

/// Read `reached`, the place's connection to its relay now, and follow
/// the machine with it, until it is over or the place is gone.
async fn lasts(
    place: &Weak<Place>,
    reached: Reached,
    relay_socket: SocketId,
    gone: &mut oneshot::Receiver<()>,
) -> Lasted {
    let Reached { link, mut events } = reached;
    let Some(held) = place.upgrade().filter(|held| held.is_connected(link.clone(), relay_socket)) else {
        return Lasted::Given(Reached { link, events });
    };
    let (unanswered, told_unanswered) = tokio::sync::watch::channel(0);
    let heard = Heard { link: link.clone(), dials: held.dials.clone(), unanswered };
    let beneath: Arc<dyn Beneath> = held.clone();
    let told = Told { networks: OnNetworks::of(&beneath), unanswered: told_unanswered };
    drop((beneath, held));
    let following = follow(told, Arc::new(NewSocket(place.clone())));
    tokio::select! {
        () = read(&mut events, heard) => {}
        () = following => {}
        _ = gone => return Lasted::Given(Reached { link, events }),
    }
    match place.upgrade() {
        Some(held) if held.connection_over() => Lasted::Over,
        _ => Lasted::Left,
    }
}

impl Place {
    /// A fresh connection to the relay, from the place's socket for
    /// the address the system reaches the relay from now, and that
    /// socket's number. `Err`: none was made now.
    async fn connect_again(&self) -> Result<(Reached, SocketId), ()> {
        let socket = self.relay_socket_here().await.map_err(drop)?;
        let networks = self.paths.networks();
        let from = Outgoing::filtered(&socket.endpoint, socket.udp.filter());
        let reached = self.relay.connect(&from, &self.key, &networks).await.map_err(drop)?;
        Ok((reached, socket.id))
    }
}
