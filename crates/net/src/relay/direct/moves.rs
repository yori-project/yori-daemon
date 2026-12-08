//! Moving a connection this end dialed to the path its upkeep decided on:
//! straight to an address that answered, or back through the relay; and
//! resuming it through a fresh dial when its way through the relay ended.
//! One move at a time; once it is over, the next is decided on afresh.

use super::prober::Proof;
use super::resume::{ENDS_A_MOVE, ResumeBackoff, ends_the_session, resume};
use crate::quic::Via;
use crate::quic::moving::handover::{Redial, Unmoved, Way, move_to};
use crate::quic::moving::session::Session;
use std::sync::{Arc, Mutex};
use tokio::time::Instant;

pub(crate) struct Mover {
    session: Arc<Session>,
    redial: Arc<Redial>,
    /// The move under way, if one is.
    moving: Option<tokio::task::JoinHandle<Result<(), Unmoved>>>,
    /// The waits between resumes, kept across them.
    resuming: Arc<Mutex<ResumeBackoff>>,
    /// The underlying connection the last resume was begun for, by the
    /// number of the move that made it ([`Session::carrying`]): none is
    /// begun again for it, and once that resume is over no move back
    /// through the relay is tried for it either, so the session's idle
    /// time ends it.
    resumed_for: Option<u64>,
}

impl Drop for Mover {
    fn drop(&mut self) {
        if let Some(moving) = self.moving.take() {
            moving.abort();
        }
    }
}

impl Mover {
    pub(crate) fn new(session: Arc<Session>, redial: Redial) -> Mover {
        let resuming = Arc::new(Mutex::new(ResumeBackoff::new(yori_proto::timers::get())));
        Mover { session, redial: Arc::new(redial), moving: None, resuming, resumed_for: None }
    }

    /// Go straight by the path `direct` proved, or (`None`) through the
    /// relay: a move begins, unless one is under way, the connection goes
    /// so already, or (back through the relay) a resume was given up for
    /// the connection that carries it now. A move back through the relay
    /// counts as waiting for the place's connection there. One
    /// answered "no such session" ends the session, the other end having
    /// lost it; one answered anything else leaves it where it was.
    pub(crate) fn steer(&mut self, direct: Option<Proof>) {
        let to = direct.map_or(Way::Relay, Way::Straight);
        let given_up = to == Way::Relay && self.resumed();
        if self.moving.is_some() || to.is_how(&self.session) || given_up {
            return;
        }
        let (session, redial) = (self.session.clone(), self.redial.clone());
        let waiting = (to == Way::Relay).then(|| redial.place.waiting());
        // Said from here, so its holder shows it at once; over when the
        // move is, however it ends (the task aborted with the mover too).
        let towards_direct = matches!(to, Way::Straight(_)) && session.via() == Via::Relayed;
        let moving = towards_direct.then(|| session.moves_to_direct());
        self.moving = Some(tokio::spawn(async move {
            let moved = move_to(&session, &redial, to).await;
            drop((waiting, moving));
            if let Err(unmoved) = &moved {
                ends_the_session(&session, unmoved, &ENDS_A_MOVE);
            }
            moved
        }));
    }

    /// The session's way through the relay ended (its dial, or its path
    /// with no move back), the other end last heard on it at
    /// `last_heard`: resume it until the other end would have idled it out,
    /// unless a move is under way or a resume was begun for the
    /// underlying connection that carries it now already. The
    /// shorter of the two ends' idle times is this end's: quinn doesn't
    /// say the other end's, and the two are the same setting
    /// (`network.idle_timeout`, 30 s).
    pub(crate) fn resume(&mut self, last_heard: Instant) {
        if self.moving.is_some() || self.resumed() {
            return;
        }
        self.resumed_for = Some(self.session.carrying());
        let deadline = last_heard + self.redial.timers.idle_timeout;
        let (session, redial, backoff) = (self.session.clone(), self.redial.clone(), self.resuming.clone());
        let waiting = redial.place.waiting();
        #[cfg(feature = "test-hooks")]
        session.resume_begun();
        self.moving = Some(tokio::spawn(resume(session, redial, deadline, backoff, waiting)));
    }

    /// Whether a move or a resume is under way.
    pub(crate) fn is_moving(&self) -> bool {
        self.moving.is_some()
    }

    /// Whether a resume was begun for the underlying connection that
    /// carries the session now.
    pub(crate) fn resumed(&self) -> bool {
        self.resumed_for == Some(self.session.carrying())
    }

    /// Once the move under way is over: why it failed, if it did. Never,
    /// while none is.
    pub(crate) async fn moved(mover: &mut Option<Mover>) -> Option<Unmoved> {
        let Some(moving) = mover.as_mut().and_then(|mover| mover.moving.as_mut()) else {
            return std::future::pending().await;
        };
        let moved = moving.await;
        if let Some(mover) = mover.as_mut() {
            mover.moving = None;
        }
        match moved {
            Ok(Ok(())) => None,
            Ok(Err(unmoved)) => Some(unmoved),
            Err(_) => Some(Unmoved::default()),
        }
    }
}
