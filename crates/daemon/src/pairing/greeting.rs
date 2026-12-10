//! How a pairing begins on each side (the letter): the dialer says `Hello`, its
//! home relay and, pairing `both` ways, who lets the accepter in there
//! (`LetInBy`); the accepter `Welcome` and its own home relay, each before the
//! exchange runs.

use super::letter;
use crate::Daemon;
use crate::peer_relay::PeerRelay;
use anyhow::{Result, bail};
use yori_net::PublicKey;
use yori_net::pair::{self, Hello, Msg, Purpose, Welcome, Wire};
use yori_net::quic::Connection;
use yori_net::relay::RelayAddress;

/// What the dialer said after its `Hello`, as the accepter heard it.
pub(super) struct Heard {
    /// Its home relay, and how it came.
    pub came: PeerRelay,
    /// Pairing `both` ways, the device it named to let this machine in
    /// there: kept only once both people said yes.
    pub letter: Option<PublicKey>,
}

impl Daemon {
    /// The accepter's side, once the dialer's `Hello` was read: hear its
    /// home relay and, pairing `both` ways, its letter, then say `Welcome`
    /// and this machine's home relay.
    pub(super) async fn welcomes(&self, conn: &Connection, wire: &mut Wire, both: bool) -> Result<Heard> {
        let came = PeerRelay::of(conn, wire.recv_home_relay().await?);
        let letter = match both {
            true => Some(letter::received(wire).await?),
            false => None,
        };
        let name = self.identity.name().to_string();
        let (user, addresses, capabilities) = (self.user(), self.reported_addresses(), pair::own_capabilities());
        let welcome = Welcome { name, user, addresses, capabilities };
        wire.send(&Msg::Welcome(welcome)).await?;
        wire.send_home_relay(self.home_relay()).await?;
        Ok(Heard { came, letter })
    }

    /// The dialer's side: say `Hello`, this machine's home relay and,
    /// with `letter` (pairing `both` ways), the device that lets the
    /// accepter in here; then hear the accepter's `Welcome` and its home
    /// relay.
    pub(super) async fn says_hello(
        &self,
        wire: &mut Wire,
        letter: Option<PublicKey>,
    ) -> Result<(Welcome, Option<RelayAddress>)> {
        let hello = Hello {
            purpose: Purpose::Pair { both: letter.is_some() },
            name: self.identity.name().to_string(),
            user: self.user(),
            addresses: self.reported_addresses(),
            capabilities: pair::own_capabilities(),
        };
        wire.send(&Msg::Hello(hello)).await?;
        wire.send_home_relay(self.home_relay()).await?;
        if let Some(by) = letter {
            wire.send(&Msg::LetInBy(*by.as_bytes())).await?;
        }
        let welcome = match wire.recv().await? {
            Msg::Welcome(welcome) => welcome,
            Msg::Refused(why) => bail!("{}", yori_net::name::peer_text(&why)),
            other => return Err(wire.refuse_unexpected(&other, "Welcome").await),
        };
        Ok((welcome, wire.recv_home_relay().await?))
    }
}
