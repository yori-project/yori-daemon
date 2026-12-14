//! Keeping the client connected ([`Core::supervise`]): whenever its
//! connection ends, its daemon is reached again, and how the machine is
//! doing is said meanwhile.

use super::telling::TELL_WAIT;
use super::{Core, Remote, Way};
use crate::Error;
#[cfg(unix)]
use crate::daemon::Patience;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::{oneshot, watch};
use yori_proto as proto;

/// The first wait between dials of another machine whose connection ended,
/// doubling up to `redial_most` ([`proto::timers`], 30 s).
const REDIAL_FIRST: Duration = Duration::from_millis(250);

impl Core {
    /// Whenever the connection ends, reach the daemon again, however long
    /// it takes: it is restarting, or it stopped for good and
    /// is started again. Requests meanwhile are answered at once with why.
    pub(super) async fn supervise(self: Arc<Self>) {
        let mut link = self.link.subscribe();
        loop {
            if link.wait_for(Option::is_none).await.is_err() {
                return;
            }
            // Closed for good: never reached again.
            if self.closed.load(Ordering::Acquire) {
                return;
            }
            if self.held.subscribe().wait_for(|held| !held).await.is_err() {
                return;
            }
            let reached = match &self.way {
                Way::Remote(remote) => self.redial(remote).await,
                Way::Home(_) => ControlFlow::Break(()),
                #[cfg(unix)]
                Way::Local => {
                    self.reach_local_again().await;
                    ControlFlow::Continue(())
                }
                #[cfg(not(unix))]
                Way::Local => ControlFlow::Break(()),
            };
            if reached.is_break() {
                return;
            }
        }
    }

    /// Dial `remote` again until it answers: at once, then with a growing
    /// wait, for as long as the client is wanted. `Break` once the client
    /// stops: a key no longer trusted, or closed for good.
    async fn redial(self: &Arc<Self>, remote: &Remote) -> ControlFlow<()> {
        // At once, then with a growing wait, for as long as the
        // client is wanted; a key no longer trusted stops it.
        let mut wait = Duration::ZERO;
        let ControlFlow::Continue(mut restarting) = self.restarting_since_end().await else {
            return ControlFlow::Break(());
        };
        self.set_state(crate::MachineState::Connecting);
        loop {
            match self.dial_after(remote, wait, &mut restarting).await {
                None => return ControlFlow::Break(()),
                Some(Ok(())) => return ControlFlow::Continue(()),
                Some(Err(Error::NotTrusted(why))) => {
                    self.not_trusted(why).await;
                    return ControlFlow::Break(());
                }
                // Nothing takes a connection yet where a daemon
                // said it was restarting: still connecting, as it
                // said.
                Some(Err(e)) if restarting.is_some() && self.none_taken.load(Ordering::Relaxed) => {
                    *self.why.lock().unwrap() = e;
                }
                Some(Err(e)) => {
                    restarting = None;
                    self.offline(&e);
                    *self.why.lock().unwrap() = e;
                }
            }
            wait = if wait.is_zero() { REDIAL_FIRST } else { (wait * 2).min(proto::timers::get().redial_most) };
        }
    }

    /// How the connection that ended last ended, as it said. A machine
    /// that stopped trusting this home's key closes the connection saying
    /// so: told at once, and not dialed again (it may not
    /// even listen any more): `Break`. A daemon that restarts closes the
    /// connection saying so: another
    /// listens there in a moment, and until then nothing does. For as long
    /// as a handshake may take from when it closed, a dial that finds
    /// nothing there leaves the machine connecting: until when.
    async fn restarting_since_end(self: &Arc<Self>) -> ControlFlow<(), Option<tokio::time::Instant>> {
        let ended = self.ended.lock().unwrap().take();
        let Some((ended, at)) = ended else { return ControlFlow::Continue(None) };
        // Said on its stream, it needs no closing packet.
        let cut_off = ended.cut_off.lock().unwrap().take();
        if let Some(why) = cut_off {
            self.not_trusted(why).await;
            return ControlFlow::Break(());
        }
        match self.how_closed(ended._quic.as_ref()).await {
            Some(yori_net::quic::Ended::Refused(why)) => {
                self.not_trusted(why).await;
                ControlFlow::Break(())
            }
            Some(yori_net::quic::Ended::Restarting) => {
                ControlFlow::Continue(Some(at + proto::timers::get().handshake_time))
            }
            _ => ControlFlow::Continue(None),
        }
    }

    /// The wait, and then the dial; and through both, the moment the
    /// restart has taken too long: said then, not at whichever dial fails
    /// next. `None` once the client was closed for good meanwhile.
    async fn dial_after(
        self: &Arc<Self>,
        remote: &Remote,
        pause: Duration,
        restarting: &mut Option<tokio::time::Instant>,
    ) -> Option<Result<(), Error>> {
        let dialing = async {
            tokio::time::sleep(pause).await;
            if self.closed.load(Ordering::Acquire) {
                return None;
            }
            Some(self.dial(remote).await)
        };
        tokio::pin!(dialing);
        loop {
            let until = *restarting;
            let lapses = async {
                match until {
                    Some(until) => tokio::time::sleep_until(until).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                dialed = &mut dialing => break dialed,
                _ = lapses => {
                    *restarting = None;
                    self.offline(&Error::NoAnswer(format!(
                        "{}'s daemon said it was restarting, and none has answered since",
                        remote.name
                    )));
                }
            }
        }
    }

    /// Reach this machine's daemon again, however long it takes.
    #[cfg(unix)]
    async fn reach_local_again(self: &Arc<Self>) {
        let patience = if self.start_again { Patience::RECONNECT } else { Patience::WAIT };
        let mut reach = self.daemon.reach(patience);
        loop {
            let reached = match reach.next().await {
                Ok(stream) => self.establish_here(stream).await,
                Err(e) => Err(e),
            };
            match reached {
                Ok(()) => return,
                Err(Error::Disconnected) => {}
                Err(e) => *self.why.lock().unwrap() = e,
            }
        }
    }

    /// Another machine refused this home's key, saying `why`: it no longer
    /// trusts this home. Said (`NotTrusted`, which every attachment of this
    /// client hears: [`Core::removed`]), never dialed again, and told to
    /// this home's daemon, which keeps it so every client of this home says
    /// so too.
    pub(super) async fn not_trusted(self: &Arc<Self>, why: String) {
        // The home first, so that once this client says so, so does every
        // client of the home (its own daemon answers at once): after
        // anything told before it, as told.
        let (done, told) = oneshot::channel();
        self.tell(crate::reach::Told::Refused(why.clone()), Some(done));
        let _ = tokio::time::timeout(TELL_WAIT * 2, told).await;
        // Its chats are given up before this client says so. One
        // that can't be now is given up by the next chat of it opened
        // here, whose watch ends cut off.
        let _ = crate::session_chat::machine_cut_off(self).await;
        *self.why.lock().unwrap() = Error::NotTrusted(why.clone());
        self.set_state(crate::MachineState::NotTrusted { why });
    }

    /// What an attachment on this client says as it ends because the
    /// machine no longer trusts this home, once it doesn't: a member's
    /// access was removed; a machine this home owned no longer trusts it.
    pub(crate) fn removed(&self) -> Option<String> {
        let Way::Remote(remote) = &self.way else { return None };
        if !matches!(*self.state.borrow(), crate::MachineState::NotTrusted { .. }) {
            return None;
        }
        Some(match remote.transport.owns_machine {
            true => format!("{} doesn't trust this machine", remote.name),
            false => format!("your access to {} was removed", remote.name),
        })
    }

    /// How the machine is doing now, and each change.
    pub fn state(&self) -> watch::Receiver<crate::MachineState> {
        self.state.subscribe()
    }

    pub(super) fn set_state(&self, state: crate::MachineState) {
        self.state.send_if_modified(|now| {
            let changed = *now != state;
            if changed {
                *now = state;
            }
            changed
        });
    }

    /// Dialing it failed, saying why.
    fn offline(&self, why: &Error) {
        let last_seen = match &*self.state.borrow() {
            crate::MachineState::Offline { last_seen, .. } => *last_seen,
            _ => None,
        };
        let last_seen = last_seen.or(*self.seen.lock().unwrap());
        self.said_offline.fetch_add(1, Ordering::Relaxed);
        let silent = matches!(why, Error::NoAnswer(_));
        self.set_state(crate::MachineState::Offline { why: why.to_string(), silent, last_seen });
    }
}
