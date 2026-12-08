//! A connection in doubt ([`Core::doubt`]): its machine said nothing
//! listens there any more, a hint found out by dialing it afresh.

use super::connect::Established;
use super::link::Link;
use super::{Core, Way};
use crate::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// What came of each time a machine said nothing listens there while a
/// connection to it was open ([`Core::doubt`]): counted, for tests.
#[derive(Debug, Default)]
pub(crate) struct Doubts {
    /// A fresh dial reached the same daemon: the connection was kept.
    pub(super) kept: AtomicU64,
    /// A fresh dial reached another daemon: it took the connection's
    /// place.
    pub(super) replaced: AtomicU64,
    /// A fresh dial was told the same at every address: the connection
    /// was ended.
    pub(super) ended: AtomicU64,
    /// A fresh dial showed nothing either way: the connection was left
    /// to its own timers.
    pub(super) left: AtomicU64,
}

impl Core {
    /// The machine of the connection `link`, whose path is `path`, said
    /// nothing listens there any more (ICMP "port unreachable"). That isn't
    /// authenticated, so it is a hint: the machine is **offline at once**, and
    /// what is true is found out by dialing it afresh beside the connection,
    /// which ends on nobody's word but the daemon's or a second "nothing
    /// listens there":
    ///
    /// - **The fresh dial is told the same at every address**
    ///   (`DialError::NotListening`): the hint is borne out. The
    ///   connection is ended, saying its daemon isn't running, and the
    ///   machine is dialed again with the growing wait, as after any end.
    /// - **The fresh dial gets in, and reaches the daemon the connection
    ///   reaches** (it goes on from where this client's listing is,
    ///   `Resumed`: [`Core::establish_as`]): the hint was false. The
    ///   fresh one is closed and the connection kept, with everything
    ///   attached on it.
    /// - **It gets in, and reaches another daemon** (one started since:
    ///   it answers with a fresh snapshot): the connection is to a daemon
    ///   that is gone. The fresh one takes its place at once, already
    ///   greeted and subscribed: nothing is dialed a third time.
    /// - **Anything else** (silence for a handshake's time, a daemon that
    ///   takes no connection now, another key, a name that doesn't
    ///   resolve, no socket, a hello refused): nothing is known either
    ///   way, so nothing is done. The connection is left to its own
    ///   timers, as if nothing had been said: a cut network must not end
    ///   it sooner than they would.
    ///
    /// Keys typed meanwhile are bounded as while it isn't answering
    /// ([`super::blind::Blind`]). No timer of its own, and nothing is decided by which
    /// of two things comes first. A forged hint costs one dial and a
    /// hello.
    pub(super) async fn doubt(self: &Arc<Self>, link: &Link, path: &yori_net::quic::Path) {
        let Way::Remote(remote) = &self.way else { return };
        // Counted as a stop, as it is said ([`Blind::take`]).
        let why = Error::NoAnswer(format!("nothing listens at {} any more, its machine says", remote.name));
        let last_seen = *self.seen.lock().unwrap();
        self.state.send_modify(|now| {
            self.quiet.fetch_add(1, Ordering::Relaxed);
            *now = crate::MachineState::Offline { why: why.to_string(), silent: true, last_seen };
        });
        let fresh = async {
            let _turn = match &remote.dialing {
                Some(d) => d.clone().acquire_owned().await.ok(),
                None => None,
            };
            let spare = self.dial_transport(remote).await?;
            drop(_turn);
            Ok(self.greet(remote, spare, true).await)
        };
        let mut gone = link.gone.subscribe();
        let found: Result<Result<Established, Error>, yori_net::quic::DialError> = tokio::select! {
            _ = gone.wait_for(|g| *g) => return,
            _ = path.closed() => return,
            found = fresh => found,
        };
        let count = match found {
            Err(yori_net::quic::DialError::NotListening(_)) => {
                path.end_not_running();
                &self.doubts.ended
            }
            Ok(Ok(Established::SameDaemon)) => &self.doubts.kept,
            Ok(Ok(Established::Installed)) => &self.doubts.replaced,
            Err(_) | Ok(Err(_)) => &self.doubts.left,
        };
        count.fetch_add(1, Ordering::Relaxed);
    }
}
