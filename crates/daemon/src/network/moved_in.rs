//! A connection that moves: another
//! machine's connection through this machine's relay goes direct on a new
//! connection of its own, which takes the old one's place here only once
//! this daemon lets it in by its key, exactly as a fresh dial.

use crate::{Daemon, log};
use yori_net::quic::{Connection, Said, Via};

impl Daemon {
    /// A connection on another path that takes the place of one this
    /// daemon let in: let in by its key
    /// exactly as a fresh dial would be, and only then does it carry on
    /// the other's stream; refused, saying why, otherwise.
    pub(super) async fn moved_in(&self, conn: Connection, refusals: &Said) {
        let peer = conn.peer();
        if let Err(e) = self.admit(&peer) {
            let why = format!("{e:#}");
            refusals.note("untrusted", || {
                format!("yori: refused {} from {}: {why}", peer.fingerprint().short(), conn.remote())
            });
            return conn.refuse(&why);
        }
        let to = match conn.via() {
            Via::Direct => format!("to a direct path ({})", conn.remote()),
            Via::Relayed => "back to the relay".to_string(),
        };
        let from = peer.fingerprint().short();
        match conn.moves_in().await {
            Ok(()) => log!(self.config.log, "yori: a connection from {from} moved {to}"),
            Err(why) => log!(self.config.log, "yori: a connection from {from} couldn't move: {why}"),
        }
    }
}
