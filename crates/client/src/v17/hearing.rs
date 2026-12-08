//! Hearing whether another machine answers, for as long as its
//! connection lasts ([`hear`]).

use super::link::Link;
use super::{Core, path};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use yori_proto as proto;

/// How often, at most, [`hear`] asks whether a machine is heard: the
/// transport's [`yori_net::quic::hearing_every`] (half a keepalive), as
/// `yori attach` asks; the round trip is read again at the same cadence.
fn hear_every() -> Duration {
    yori_net::quic::hearing_every()
}

/// Hear whether `link`'s machine answers, for as long as the connection
/// lasts: online with its round trip, or not answering once nothing has
/// come for [`yori_net::quic::not_answering`]. It sleeps
/// until that silence would be reached, at most [`hear_every`] at a time
/// (anything heard meanwhile puts it off again), or until the transport
/// says the machine is heard again after an outage. Only while a client of
/// it is kept: nothing polls a machine nobody wants. While it answers,
/// this home's daemon is told so by [`crate::reach::Reaches`], and as the
/// connection ends if it answered to its end ([`Core::tell_reached`]).
/// And when its machine says nothing listens there any more, it is
/// offline at once and found out about ([`Core::doubt`]).
pub(super) fn hear(
    core: std::sync::Weak<Core>,
    link: Arc<Link>,
    hearing: yori_net::quic::Hearing,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
    // Boxed, with its type said: a doubt may start hearing the connection
    // that takes this one's place, so the future would contain itself.
    Box::pin(hears(core, link, hearing))
}

/// [`hear`], as it runs.
async fn hears(core: std::sync::Weak<Core>, link: Arc<Link>, mut hearing: yori_net::quic::Hearing) {
    let mut gone = link.gone.subscribe();
    let mut said = path::PathSaid::new();
    let mut next = Duration::ZERO;
    // Told as it was reached, just before this started.
    let mut reaches = crate::reach::Reaches::new(crate::reach::REACHED_EVERY);
    loop {
        let doubted = tokio::select! {
            _ = tokio::time::sleep(next) => false,
            // Heard again after an outage: said at once, not at the next look.
            _ = hearing.heard_again() => false,
            _ = gone.wait_for(|g| *g) => false,
            // Its machine says nothing listens there: a hint, acted on at
            // once and borne out or not before anything ends.
            _ = hearing.path().said_not_listening() => true,
        };
        let Some(core) = core.upgrade() else { return };
        if doubted && !link.is_gone() && !hearing.path().is_closed() {
            // Offline until it is settled: kept or left (said as it is
            // heard just below), or ended or replaced (seen as gone just
            // below).
            core.doubt(&link, hearing.path()).await;
        }
        if link.is_gone() || hearing.path().is_closed() {
            // It answered until the connection ended (a daemon that stops
            // closes its connections saying so; this client may have closed
            // it): that is when it was last reached. One that went silent
            // first was last told of within a minute of its last answer.
            // But not one it closed saying it no longer trusts this home:
            // that refusal is told instead ([`Core::not_trusted`]).
            core.heard_to_the_end(&link, &mut hearing).await;
            return;
        }
        let silent = hearing.silent_for();
        if silent >= yori_net::quic::not_answering() {
            core.stopped_answering();
            next = hear_every();
            continue;
        }
        next = hear_every().min(yori_net::quic::not_answering() - silent);
        *core.seen.lock().unwrap() = Some(std::time::SystemTime::now());
        if reaches.answering(silent) {
            core.tell_reached(proto::ReachKind::Answering);
        }
        // Said again when its path changes, or its round trip moves by a
        // tenth or more.
        let online = matches!(*core.state.borrow(), crate::MachineState::Online { .. });
        if let Some(state) = said.heard(&core, hearing.path(), online).await {
            core.set_state(state);
        }
    }
}

impl Core {
    /// The connection heard ended: it answered until then unless it went
    /// silent first, or closed saying it no longer trusts this home.
    async fn heard_to_the_end(self: &Arc<Self>, link: &Link, hearing: &mut yori_net::quic::Hearing) {
        let silent = hearing.silent_for();
        let ended = self.how_closed(link._quic.as_ref()).await;
        if crate::reach::Reaches::at_end(silent, ended.as_ref()) == crate::reach::AtEnd::Reached {
            self.tell_reached(proto::ReachKind::Ended);
        }
    }

    /// The machine heard has gone silent for longer than an answer takes:
    /// not answering.
    fn stopped_answering(&self) {
        // A new stop, counted as the state says it, under the same
        // lock ([`Blind::take`]): counted after, keys typed by someone
        // who saw it in between went against the last stop, and the
        // count started over under them, past the 64 KiB.
        self.state.send_if_modified(|now| {
            if matches!(now, crate::MachineState::NotAnswering) {
                return false;
            }
            // Unless a doubt of this connection counted it already
            // (offline with a connection open: [`Core::doubt`]).
            if !matches!(now, crate::MachineState::Offline { .. }) {
                self.quiet.fetch_add(1, Ordering::Relaxed);
            }
            *now = crate::MachineState::NotAnswering;
            true
        });
    }
}
