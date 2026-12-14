//! Forwards, asked of this machine's daemon on channel 0 (`Forward`,
//! `StopForward`, `Forwards`), and the list it tells its owners by itself
//! (`forwards_changed`), kept as the connection now told it
//! ([`super::said`]).

use super::Core;
use super::link::Link;
use crate::forwards::{Forward, Forwarded};
use crate::{Error, Fingerprint};
use std::sync::Arc;
use tokio::sync::watch;
use yori_proto::forwards::{ForwardAsk, ForwardInfo, ForwardTold};
use yori_proto::{ClientMsg, ServerMsg};

impl Core {
    /// `Forward`: the forward, once its daemon listens.
    pub async fn forward(&self, machine: String, port: u16, local: Option<u16>) -> Result<Forwarded, Error> {
        if let Some(home) = self.home_way() {
            return home.forwards().open(&home, &machine, port, local).await;
        }
        match self.ask(|id| ClientMsg::Forwarding(ForwardAsk::Forward { id, machine, port, local })).await? {
            ServerMsg::Forwarding(ForwardTold::Forwarded { forward: f, elsewhere, .. }) => {
                Ok(Forwarded { forward: forward(&f), elsewhere })
            }
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// `StopForward`.
    pub async fn stop_forward(&self, machine: String, port: u16) -> Result<(), Error> {
        if let Some(home) = self.home_way() {
            return home.forwards().stop(&home, &machine, port);
        }
        self.ask(|id| ClientMsg::Forwarding(ForwardAsk::StopForward { id, machine, port })).await.map(|_| ())
    }

    /// `Forwards`.
    pub async fn forwards(&self) -> Result<Vec<Forward>, Error> {
        if let Some(home) = self.home_way() {
            return Ok(home.forwards().list(&home));
        }
        match self.ask(|id| ClientMsg::Forwarding(ForwardAsk::Forwards { id })).await? {
            ServerMsg::Forwarding(ForwardTold::Forwards { forwards, .. }) => Ok(forwards.iter().map(forward).collect()),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// The forwards as the connection now told them, kept current.
    pub fn forwards_told(&self) -> watch::Receiver<Option<Vec<Forward>>> {
        if let Some(home) = self.home_way() {
            return home.forwards().subscribe();
        }
        self.said.forwards.subscribe()
    }

    /// Keep what `msg`, from `link`, tells of the forwards, if it tells of
    /// them.
    pub(super) fn told_of_forwards(&self, link: &Arc<Link>, msg: &ServerMsg) {
        let ServerMsg::Forwarding(ForwardTold::Changed { forwards }) = msg else { return };
        self.link_told_forwards(link, forwards.iter().map(forward).collect());
    }
}

/// A forward as the daemon tells it, as this crate's type.
fn forward(told: &ForwardInfo) -> Forward {
    Forward {
        machine: told.machine.clone(),
        fingerprint: Fingerprint(yori_net::key::fingerprint(&told.key).0),
        port: told.port,
        local: told.local,
        listening: told.listening,
    }
}
