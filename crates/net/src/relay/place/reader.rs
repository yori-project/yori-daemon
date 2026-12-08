//! A place's reader: what the relay brings, passed to the dials it is
//! for, until the connection is over.

use super::dials::Dials;
use crate::relay::{Event, Events, Link};
use std::sync::{Arc, Mutex};

/// What a place's reader passes on what the relay brings to.
pub(super) struct Heard {
    pub(super) link: Arc<dyn Link>,
    pub(super) dials: Arc<Mutex<Dials>>,
    /// Counts the relay's silences, for the follower to take over.
    pub(super) unanswered: tokio::sync::watch::Sender<u64>,
}

/// Read what the relay brings until its connection is over.
pub(super) async fn read(events: &mut Box<dyn Events>, heard: Heard) {
    let Heard { link, dials, unanswered } = heard;
    while let Some(event) = std::future::poll_fn(|cx| events.poll_next(cx)).await {
        match event {
            Event::Packet { dial, packet } => dials.lock().unwrap().pass(dial, packet),
            Event::Ended { dial } => dials.lock().unwrap().ended(dial),
            // A dialer listens for nothing.
            Event::Arrived { dial, .. } => link.hang_up(dial),
            Event::Unanswered => unanswered.send_modify(|said| *said += 1),
            Event::Limiting => {}
        }
    }
}
