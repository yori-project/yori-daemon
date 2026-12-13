//! The people asked, on either side of a pairing: the code shown on the
//! pairing's channel, and both people's yes waited for.

use super::{Telling, answer_to, attempt_id};
use anyhow::Result;
use std::time::Duration;
use tokio::sync::mpsc;
use yori_net::PublicKey;
use yori_net::pair::{self, Side, Wire};
use yori_proto::{Code, PairCode, PairPeer, ServerMsg};

/// The client through which the people are asked: told the code, and
/// their answers heard.
pub(super) struct Asking<'a> {
    pub(super) telling: &'a Telling,
    pub(super) answers: &'a mut mpsc::Receiver<(u64, bool)>,
}

impl Asking<'_> {
    /// Show the people `code`, reached with `peer` (`both`: pairing both
    /// ways): the attempt their answers name.
    pub(super) async fn show(&self, peer: PairPeer, both: bool, code: &pair::Code) -> Result<u64> {
        let attempt = attempt_id()?;
        let shown = PairCode { attempt, peer, both, code: Code(code.digits()) };
        self.telling.tell_soon(ServerMsg::PairCode(shown)).await?;
        Ok(attempt)
    }

    /// Both people said yes to `attempt` within `within`, this side's
    /// person here and the other side's over `wire`, this being `side`.
    pub(super) async fn confirmed(self, side: Side, wire: &mut Wire, attempt: u64, within: Duration) -> Result<()> {
        let answer = answer_to(self.answers, attempt);
        let confirmed = self.telling.clone();
        pair::confirm(side, wire, answer, within, || confirmed.tell_now(ServerMsg::PairConfirmed)).await?;
        Ok(())
    }
}

/// The machine or device `key` at `address`, as the people are shown it:
/// `name` as it is offered here, and the `user` it says it is.
pub(super) fn shown_peer(key: PublicKey, name: &str, user: &str, address: String) -> PairPeer {
    PairPeer {
        name: name.to_string(),
        user: yori_net::name::clean_name(user).unwrap_or_default(),
        fingerprint: key.fingerprint(),
        key: *key.as_bytes(),
        address,
    }
}
