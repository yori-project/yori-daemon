//! Forwards, asked of this machine's daemon on channel 0 (`Forward`,
//! `StopForward`, `Forwards`), and the list it tells its owners by itself
//! (`forwards_changed`), kept as it was told.

use super::Core;
use crate::forwards::{Forward, Forwarded};
use crate::{Error, Fingerprint};
use tokio::sync::watch;
use yori_proto::forwards::{ForwardAsk, ForwardInfo, ForwardTold};
use yori_proto::{ClientMsg, ServerMsg};

impl Core {
    /// `Forward`: the forward, once its daemon listens.
    pub async fn forward(&self, machine: String, port: u16, local: Option<u16>) -> Result<Forwarded, Error> {
        match self.ask(|id| ClientMsg::Forwarding(ForwardAsk::Forward { id, machine, port, local })).await? {
            ServerMsg::Forwarding(ForwardTold::Forwarded { forward: f, elsewhere, .. }) => {
                Ok(Forwarded { forward: forward(&f), elsewhere })
            }
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// `StopForward`.
    pub async fn stop_forward(&self, machine: String, port: u16) -> Result<(), Error> {
        self.ask(|id| ClientMsg::Forwarding(ForwardAsk::StopForward { id, machine, port })).await.map(|_| ())
    }

    /// `Forwards`.
    pub async fn forwards(&self) -> Result<Vec<Forward>, Error> {
        match self.ask(|id| ClientMsg::Forwarding(ForwardAsk::Forwards { id })).await? {
            ServerMsg::Forwarding(ForwardTold::Forwards { forwards, .. }) => Ok(forwards.iter().map(forward).collect()),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// The forwards as the daemon told them last, kept current.
    pub fn forwards_told(&self) -> watch::Receiver<Option<Vec<Forward>>> {
        self.news.forwards.subscribe()
    }

    /// Keep what `msg` tells of the forwards, if it tells of them.
    pub(super) fn told_of_forwards(&self, msg: &ServerMsg) {
        let ServerMsg::Forwarding(ForwardTold::Changed { forwards }) = msg else { return };
        let told = Some(forwards.iter().map(forward).collect());
        self.news.forwards.send_if_modified(|kept| {
            let news = *kept != told;
            if news {
                *kept = told;
            }
            news
        });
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
