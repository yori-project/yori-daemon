//! Each side of a `yori-pair` connection telling the other its home
//! relay: the relay it is at while it listens for
//! someone who reaches it through one, or none when it uses none. What
//! was told is what the other side records for the machine, so it can
//! be dialed through its relay later; it decides nothing about who is
//! let in.

use super::{Msg, Wire};
use crate::relay::RelayAddress;
use anyhow::Result;

impl Wire {
    /// Tell the other end this machine's home relay: a pairing's dialer
    /// right after its `Hello`, an accepter right after its `Welcome`.
    pub async fn send_home_relay(&mut self, relay: Option<RelayAddress>) -> Result<()> {
        self.send(&Msg::HomeRelay(relay)).await
    }

    /// The other end's home relay, which is the next thing it says.
    pub async fn recv_home_relay(&mut self) -> Result<Option<RelayAddress>> {
        let told = self.expect("HomeRelay", |msg| match msg {
            Msg::HomeRelay(relay) => Ok(relay),
            other => Err(other),
        });
        told.await
    }
}
