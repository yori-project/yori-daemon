//! A long-lived place's connection to its relay, and its state:
//! connected, with the place's socket it was last proved on; being made afresh
//! after the last one was over; or left on purpose, when nothing more is made.

use super::Place;
use crate::relay::direct::landed::SocketId;
use crate::relay::{Link, NotDialed};
use std::sync::Arc;

/// Where a place's connection to its relay is.
#[derive(Clone)]
pub(super) enum Relaying {
    /// Connected (a take-over may be under way inside it): the connection,
    /// and the place's socket it was last proved on.
    Connected { link: Arc<dyn Link>, relay_socket: SocketId },
    /// The last connection is over, and a fresh one is being made.
    Reconnecting,
    /// The place was left on purpose: nothing more is made.
    Left,
}

impl Relaying {
    /// The connection, while connected.
    pub(super) fn link(&self) -> Option<Arc<dyn Link>> {
        match self {
            Relaying::Connected { link, .. } => Some(link.clone()),
            Relaying::Reconnecting | Relaying::Left => None,
        }
    }

    /// The socket the connection was last proved on, while connected.
    pub(super) fn relay_socket(&self) -> Option<SocketId> {
        match self {
            Relaying::Connected { relay_socket, .. } => Some(*relay_socket),
            Relaying::Reconnecting | Relaying::Left => None,
        }
    }
}

impl Place {
    /// The connection to the relay, while the place is connected.
    pub(super) fn link(&self) -> Option<Arc<dyn Link>> {
        self.relaying.borrow().link()
    }

    /// The connection to the relay once the place is connected: at once
    /// when it is, and when a fresh one is made while it isn't. Refused
    /// once the place was left.
    pub(super) async fn connected(&self) -> Result<Arc<dyn Link>, NotDialed> {
        let mut relaying = self.relaying.subscribe();
        let connected = relaying.wait_for(|relaying| !matches!(relaying, Relaying::Reconnecting)).await;
        let link = connected.ok().and_then(|relaying| relaying.link());
        link.ok_or_else(|| NotDialed::Failed("the place at the relay was left".into()))
    }

    /// `link` is the place's connection to the relay now, proved on its
    /// socket `relay_socket`; unless the place was left meanwhile. `false`:
    /// it was, and the connection is to be given up.
    pub(super) fn is_connected(&self, link: Arc<dyn Link>, relay_socket: SocketId) -> bool {
        let mut left = false;
        self.relaying.send_modify(|relaying| match relaying {
            Relaying::Left => left = true,
            Relaying::Connected { .. } | Relaying::Reconnecting => {
                *relaying = Relaying::Connected { link, relay_socket };
            }
        });
        !left
    }

    /// A take-over of the connection was proved from the place's socket
    /// `relay_socket`.
    pub(super) fn proved_on(&self, relay_socket: SocketId) {
        self.relaying.send_modify(|relaying| {
            if let Relaying::Connected { relay_socket: on, .. } = relaying {
                *on = relay_socket;
            }
        });
    }

    /// The connection to the relay is over: every dial on it ended, and a
    /// fresh one is to be made, unless the place was left. `false`: it was.
    pub(super) fn connection_over(&self) -> bool {
        self.dials.lock().unwrap().all_ended();
        let mut left = false;
        self.relaying.send_modify(|relaying| match relaying {
            Relaying::Left => left = true,
            Relaying::Connected { .. } | Relaying::Reconnecting => *relaying = Relaying::Reconnecting,
        });
        !left
    }

    /// The process that uses the place is ending: it gives its place at the
    /// relay up now and waits for the relay to have read it, within the leave's
    /// own bound; no fresh connection is made after.
    pub(super) async fn leave_now(&self) {
        let link = self.relaying.send_replace(Relaying::Left).link();
        if let Some(link) = link {
            link.leave().await;
        }
    }
}
