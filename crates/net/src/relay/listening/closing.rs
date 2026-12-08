//! Closing what a listener reached through its relay before it leaves
//! for another: each connection that came
//! through the relay and still goes by it is closed, saying the listener
//! restarts there (code 3), so its dialer takes the reconnect for a
//! restarting daemon rather than resume; and its close is waited for
//! until it has gone to the relay, which the leave then follows.

use super::*;

impl ListenSocket {
    /// The listener is leaving its relay for another: it no longer counts
    /// as listening there, though its connection to it stays until what
    /// came through it is closed, and what it sends there from now on
    /// goes in order, ahead of its `Leaving` ([`Link::send_in_order`]).
    pub(crate) fn is_leaving(&self) {
        let mut relayed = self.relayed.lock().unwrap();
        relayed.leaving = true;
        self.listening.send_replace(false);
    }

    /// A connection, `conn`, arrived through the relay: closed before
    /// the listener leaves for another relay, while its holder keeps what
    /// this returns. Those let go of since are forgotten.
    pub(crate) fn arrived_through_the_relay(&self, conn: &quinn::Connection) -> Arc<RelayedConnection> {
        let to = canonical(conn.remote_address());
        let kept = Arc::new(RelayedConnection(conn.clone()));
        let mut relayed = self.relayed_connections.lock().unwrap();
        relayed.open.retain(|(_, open)| open.strong_count() > 0);
        relayed.open.push((to, Arc::downgrade(&kept)));
        let open: Vec<SocketAddr> = relayed.open.iter().map(|(to, _)| *to).collect();
        relayed.sent.retain(|to, _| open.contains(to));
        relayed.sent.entry(to).or_default();
        kept
    }

    /// Close every connection that came through the relay and still goes
    /// by it with `code`, and wait until each close has gone to the relay,
    /// for `within` at most.
    pub(crate) async fn close_relayed(&self, code: u32, within: std::time::Duration) {
        let open = std::mem::take(&mut self.relayed_connections.lock().unwrap().open);
        let still = open.into_iter().filter_map(|(to, open)| Some((to, open.upgrade()?)));
        let closing: Vec<(SocketAddr, u64)> = still
            .filter(|(_, open)| open.0.close_reason().is_none())
            .map(|(to, open)| {
                open.0.close(quinn::VarInt::from_u32(code), b"");
                // Counted once the close is asked for, not before: quinn
                // sends it after, so what goes there from now on is the
                // close or later, never a packet sent before it. A close
                // the driver sends before this count is waited for again
                // (quinn sends it again as packets come), at worst until
                // `within`: never taken as gone before it went.
                (to, self.sent_to(to))
            })
            .collect();
        let all_gone = async {
            loop {
                let sent = self.relayed_sent.notified();
                tokio::pin!(sent);
                sent.as_mut().enable();
                if self.closes_went(&closing) {
                    return;
                }
                sent.await;
            }
        };
        let _ = tokio::time::timeout(within, all_gone).await;
    }

    /// How many datagrams went to the stable address `to` so far.
    fn sent_to(&self, to: SocketAddr) -> u64 {
        self.relayed_connections.lock().unwrap().sent.get(&to).copied().unwrap_or(0)
    }

    /// Whether something more went to each of `closing`'s addresses than
    /// had when it was closed.
    fn closes_went(&self, closing: &[(SocketAddr, u64)]) -> bool {
        let relayed = self.relayed_connections.lock().unwrap();
        closing.iter().all(|(to, before)| relayed.sent.get(to).copied().unwrap_or(0) > *before)
    }
}
