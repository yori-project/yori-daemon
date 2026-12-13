//! A machine's end of the relay protocol, as `crates/net` asks for it:
//! `crates/net` puts the QUIC between two machines over a relay through
//! [`yori_net::relay::Relay`], which a [`RelayAt`] is. Nothing is added here:
//! each call is this module's own, in `crates/net`'s words.

use super::open::Outward;
use super::open::race::Cached;
use super::{Connection, Event, Events, Failed, NotTakenOver, RelayAt, Transport};
use futures_util::future::BoxFuture;
use std::net::SocketAddr;
use std::sync::Arc;
use std::task::{Context, Poll};
use yori_net::relay::{self as net, ConnectFailed, NotDialed, Over, Reached, TakeOver};
use yori_net::{DeviceKey, PublicKey};
use yori_relay_protocol::frame::{DialId, DialRefused};

impl net::Relay for RelayAt {
    fn host(&self) -> &str {
        &self.host
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn checked(&self) -> net::Checked {
        crate::checked::checked(&self.check)
    }

    fn connect<'a>(
        &'a self,
        from: &'a net::Outgoing,
        key: &'a DeviceKey,
        networks: &'a net::SystemNetworks,
    ) -> BoxFuture<'a, Result<Reached, ConnectFailed>> {
        Box::pin(async move {
            let cached = Cached::on(Some(networks.clone()));
            let (connection, events) = super::connect_from(self, key, Outward::On(from), cached).await?;
            Ok(Reached { link: Arc::new(connection), events: Box::new(events) })
        })
    }
}

impl net::Link for Connection {
    fn listen(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { Connection::listen(self).await.map_err(|refused| refused.to_string()) })
    }

    fn dial(&self, to: PublicKey) -> BoxFuture<'_, Result<net::DialId, NotDialed>> {
        Box::pin(async move { Connection::dial(self, to).await.map(|dial| net::DialId(dial.0)).map_err(not_dialed) })
    }

    fn send(&self, dial: net::DialId, packet: &[u8]) -> bool {
        Connection::send(self, DialId(dial.0), packet)
    }

    fn send_in_order(&self, dial: net::DialId, packet: &[u8]) -> bool {
        Connection::send_on_stream(self, DialId(dial.0), packet)
    }

    fn hang_up(&self, dial: net::DialId) {
        Connection::hang_up(self, DialId(dial.0));
    }

    fn cut_from(&self, from: SocketAddr) -> bool {
        Connection::cut_from(self, from)
    }

    fn public_address(&self) -> Option<SocketAddr> {
        (!self.shared.taking_over()).then(|| Connection::public_address(self))
    }

    fn over(&self) -> Over {
        match self.transport() {
            Transport::Udp => Over::Udp,
            Transport::Tcp => Over::Tcp,
        }
    }

    fn relay_address(&self) -> Option<SocketAddr> {
        Connection::relay_address(self)
    }

    fn local_address(&self) -> Option<SocketAddr> {
        Connection::local_address(self)
    }

    fn kept_until(&self) -> tokio::time::Instant {
        Connection::kept_until(self)
    }

    fn datagram_room(&self) -> Option<usize> {
        Connection::datagram_room(self)
    }

    fn take_over(&self) -> BoxFuture<'_, Result<(), TakeOver>> {
        Box::pin(async move { Connection::take_over(self).await.map_err(not_taken_over) })
    }

    fn take_over_from<'a>(&'a self, from: &'a net::Outgoing) -> BoxFuture<'a, Result<(), TakeOver>> {
        Box::pin(async move { Connection::take_over_from(self, from).await.map_err(not_taken_over) })
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        Box::pin(Connection::leave(self))
    }
}

/// Why a take-over came to nothing, as `crates/net` tells the cases
/// apart: the connection is over, or it is as it was and a later one may
/// take it over.
fn not_taken_over(failed: NotTakenOver) -> TakeOver {
    match failed.ends_connection() {
        true => TakeOver::Gone(failed.to_string()),
        false => TakeOver::Unreached(failed.to_string()),
    }
}

/// Why no dial was opened, as `crates/net` tells the cases apart: a
/// machine that isn't there, one that is busy, and everything else.
fn not_dialed(failed: Failed<DialRefused>) -> NotDialed {
    let why = failed.to_string();
    match failed {
        Failed::Refused(DialRefused::NobodyListening | DialRefused::NoAnswer) => NotDialed::NotThere(why),
        Failed::Refused(DialRefused::ListenerBusy) => NotDialed::Busy(why),
        Failed::Refused(
            DialRefused::AlreadyDialed
            | DialRefused::TooManyMachines
            | DialRefused::TooManyDials
            | DialRefused::Unknown,
        )
        | Failed::Gone => NotDialed::Failed(why),
    }
}

impl net::Events for Events {
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<net::Event>> {
        Events::poll_next(self, cx).map(|event| {
            event.map(|event| match event {
                Event::Packet { dial, packet } => net::Event::Packet { dial: net::DialId(dial.0), packet },
                Event::Arrived { dial, address } => net::Event::Arrived { dial: net::DialId(dial.0), address },
                Event::Ended { dial } => net::Event::Ended { dial: net::DialId(dial.0) },
                Event::Limiting => net::Event::Limiting,
                Event::Unanswered => net::Event::Unanswered,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_relay_protocol::frame::Refused;

    #[test]
    fn a_take_over_ends_the_connection_only_when_the_connection_ends() {
        let gone = |failed: NotTakenOver| matches!(not_taken_over(failed), TakeOver::Gone(_));
        assert!(gone(NotTakenOver::Gone));
        assert!(gone(NotTakenOver::Refused(Refused::NotTakenOver)));
        let refusals = [Refused::TooManyConnections, Refused::TooManyFromAddress, Refused::NotProved, Refused::Unknown];
        for refused in refusals {
            assert!(!gone(NotTakenOver::Refused(refused)), "{refused:?} ends nothing: a later take-over may be taken");
        }
        assert!(!gone(NotTakenOver::Unreached("no answer".into())));
    }
}
