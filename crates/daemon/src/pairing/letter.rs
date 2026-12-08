//! Who lets the other side in, in a pairing (the letter): the
//! accepter names the device whose client opened its window (`Paired`),
//! and a dialer pairing `both` ways the device that asked for the dial
//! (`LetInBy`, right after its `Hello`). Each side keeps what the other
//! named with that machine's record, once both people said yes.

use super::Daemon;
use anyhow::{Context as _, Result, bail};
use yori_net::PublicKey;
use yori_net::pair::{Msg, Wire};

/// The dialer's letter, read where it is due: refused otherwise.
pub(super) async fn received(wire: &mut Wire) -> Result<PublicKey> {
    match wire.recv().await? {
        Msg::LetInBy(key) => PublicKey::from_bytes(key).context("the device named to let this machine in"),
        Msg::Refused(why) => bail!("{}", yori_net::name::peer_text(&why)),
        other => Err(wire.refuse_unexpected(&other, "LetInBy").await),
    }
}

impl Daemon {
    /// The device whose client opened the pairing window open now.
    pub(super) fn window_opener(&self) -> Result<PublicKey> {
        let pairings = self.pairings.lock().unwrap();
        pairings.window.as_ref().map(|window| window.opened_by).context("the pairing window closed")
    }
}
