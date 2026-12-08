//! Whether a connection hears its other end, and how long it hasn't.

use super::{Path, not_answering};
use std::time::{Duration, Instant};

/// Whether a connection hears its other end: asked every
/// [`hearing_every`](super::hearing_every), and as soon as it is heard again after an outage
/// ([`Hearing::heard_again`]), it says how long nothing has come.
pub struct Hearing {
    path: Path,
    /// The count heard at the last look, of the underlying connection that
    /// carried it then (by the number of the move that made it), and when
    /// that look was.
    heard: (u64, u64),
    looked: Instant,
    /// When the other end was last heard, as far as can be told.
    since: Instant,
}

impl std::fmt::Debug for Hearing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hearing")
            .field("path", &self.path)
            .field("heard", &self.heard)
            .field("since", &self.since)
            .finish()
    }
}

impl Hearing {
    pub fn new(path: Path) -> Hearing {
        let (heard, now) = (path.heard_on(), Instant::now());
        Hearing { path, heard, looked: now, since: now }
    }

    /// How long nothing has come from the other end, as of now: since it
    /// last acknowledged anything, if that is when it was last heard (it
    /// acknowledges its keepalive's answers, and anything else, within a
    /// round trip), else since the look that found it heard. Once something
    /// comes after [`not_answering`] of silence, the connection is told to
    /// send again at once ([`Path::send_again`]); while nothing comes for
    /// that long, each look sends a packet the other end must acknowledge
    /// ([`Path::probe`]), so it is heard soon after the network is back.
    ///
    /// So does each look while this end's own way looks cut
    /// ([`Reopen::cut_off`](super::Reopen::cut_off)): it hears the other end (its keepalives come
    /// all along, so this is never not answering), but nothing it sent is
    /// acknowledged and what it typed waits. Only an acknowledgement can
    /// tell it the way is back, and only something sent after the heal
    /// gets one: without the probe that was its own loss probe, backed off
    /// by what went into the outage, and a line of keys came 5.3 to 5.8 s
    /// after the heal. The look is the poll a
    /// client already makes, so there is no timer for it; the accepting
    /// end, which nobody polls, asks at each packet it answers instead
    /// ([`Reopen::only_acknowledged`](super::Reopen::only_acknowledged)). Not on an idle link that works,
    /// where nothing waits long. With its way cut and nothing typed, a
    /// client's own keepalive is what waits once one has gone into the
    /// outage, and its looks probe then too: one small packet a look until
    /// the heal or the idle timeout (6 of them in a 25 s cut on the real
    /// timers; none in 8 or 11 s on the short ones, where the other end's
    /// keepalives keep coming within one).
    ///
    /// The keys come within a look, the probe's round trip and their own
    /// way of the heal (about 3 s at most at 150 ms each way), and a look
    /// more if that probe is lost: each probe puts quinn's own loss probe
    /// off again.
    pub fn silent_for(&mut self) -> Duration {
        let (heard, now, reopen) = (self.path.heard_on(), Instant::now(), self.path.reopen());
        if heard != self.heard {
            // Heard since the last look: when, if what came was an
            // acknowledgement; otherwise as late as it can have been, so a
            // link that works is never taken for one that doesn't.
            let at = reopen.as_ref().map(|r| r.acked_at()).filter(|&at| at > self.looked).unwrap_or(now);
            if at.saturating_duration_since(self.since) >= not_answering() {
                self.path.send_again();
            }
            self.heard = heard;
            self.since = at;
        }
        self.looked = now;
        let silent = now.saturating_duration_since(self.since);
        if silent >= not_answering() || reopen.as_ref().is_some_and(|r| r.cut_off(now)) {
            self.path.probe();
        }
        silent
    }

    /// Resolves once the other end is heard again after an outage: the
    /// first acknowledgement after [`not_answering`] without one, what was
    /// sent meanwhile acknowledged at last or found lost (never on an idle
    /// link, [`Reopen::acknowledged`](super::Reopen::acknowledged)); or, for a connection that moves,
    /// once it answers on another path,
    /// or a move of it to a direct path begins or is over: look
    /// again then ([`Hearing::silent_for`], [`Path::moving_to_direct`])
    /// rather than at the next poll. Whatever carries the connection now
    /// is heard. Never, for a connection without the transport's
    /// controller.
    pub fn heard_again(&self) -> impl Future<Output = ()> + Send + 'static {
        let (mut moves, reopen) = (self.path.moves(), self.path.reopen());
        let mut moving = self.path.moving_changes();
        async move {
            let heard = async {
                match &reopen {
                    Some(reopen) => reopen.heard_again.notified().await,
                    None => std::future::pending().await,
                }
            };
            let moved = async {
                match &mut moves {
                    Some(moves) => drop(moves.changed().await),
                    None => std::future::pending().await,
                }
            };
            let begun = async {
                match &mut moving {
                    Some(moving) => drop(moving.changed().await),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = heard => {}
                () = moved => {}
                () = begun => {}
            }
        }
    }

    /// It has heard nothing for [`not_answering`].
    pub fn not_answering(&mut self) -> bool {
        self.silent_for() >= not_answering()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}
