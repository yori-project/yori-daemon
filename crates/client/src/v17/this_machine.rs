//! What is asked of the machine this client reaches about itself: its
//! key, its build and updates, the machines near it, and pairing.

use super::Core;
use super::link::{Link, Opened, Waiter};
use crate::{Error, Fingerprint};
use std::sync::Arc;
use tokio::sync::oneshot;
use yori_proto::{self as proto, ClientMsg, ServerMsg};

impl Core {
    /// The machines announcing on the LAN.
    pub async fn nearby(&self) -> Result<Vec<crate::Nearby>, Error> {
        if let Some(home) = self.home_way() {
            return crate::home::pairing::nearby(&home).await;
        }
        match self.ask(|id| ClientMsg::Nearby { id }).await? {
            ServerMsg::Nearby { machines, .. } => Ok(machines
                .into_iter()
                .map(|m| crate::Nearby {
                    name: m.name,
                    fingerprint: Fingerprint(m.fingerprint.0),
                    addresses: m.addresses,
                })
                .collect()),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// Open a pairing (`PairOpen` or `PairDial`, made by `msg`): its
    /// channel, on the connection now.
    pub async fn pairing(&self, msg: impl FnOnce(u64) -> ClientMsg) -> Result<(Arc<Link>, Opened), Error> {
        let link = self.current()?;
        let id = self.id();
        let (reply, answer) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, Waiter::Pairing { reply });
        if let Err(e) = link.send(0, &msg(id)).await {
            link.waiting.lock().unwrap().remove(&id);
            return Err(e);
        }
        let opened = answer.await.map_err(|_| Error::Disconnected)??;
        Ok((link, opened))
    }

    /// Ask its daemon to update the machine to `version` (the latest
    /// release with none): `Update`, an Owner of the machine only.
    pub async fn update(&self, version: Option<String>) -> Result<(), Error> {
        match self.ask(|id| ClientMsg::Update { id, version }).await? {
            ServerMsg::Done { .. } => Ok(()),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// How the machine's last update went (`LastUpdate`).
    pub async fn last_update(&self) -> Result<Option<proto::UpdateReport>, Error> {
        match self.ask(|id| ClientMsg::LastUpdate { id }).await? {
            ServerMsg::LastUpdate { update, .. } => Ok(update),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// Its daemon's build, from `Status`: its release (`0.2.0`), the hash
    /// of its binary and how it was made, the same whichever major the
    /// connection speaks. An Owner of the machine only.
    pub async fn version(&self) -> Result<proto::Build, Error> {
        match self.ask(|id| ClientMsg::Status { id }).await? {
            ServerMsg::Status { status, .. } => Ok(status.build),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// This machine's name and fingerprint.
    pub async fn key(&self) -> Result<crate::ThisMachine, Error> {
        if let Some(home) = self.home_way() {
            return Ok(home.key_info());
        }
        match self.ask(|id| ClientMsg::Key { id, new: false }).await? {
            ServerMsg::Key { key, .. } => {
                Ok(crate::ThisMachine { name: key.name, fingerprint: Fingerprint(key.fingerprint.0) })
            }
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }
}
