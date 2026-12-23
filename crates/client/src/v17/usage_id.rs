//! The machine's usage ID, by which the app's anonymous usage counts know it
//! again: [`Client::usage_id`].

use super::Core;
use crate::{Client, Error, Feature, UsageId};
use yori_proto::{ClientMsg, ServerMsg};

impl Client {
    /// This machine's usage ID, which its daemon makes the first time one is
    /// asked for: ask only to report usage. `None`, with nothing asked, from
    /// a daemon without [`Feature::UsageId`], and from one that can't keep
    /// an ID. An Owner of the machine only: the daemon refuses anyone else.
    pub async fn usage_id(&self) -> Result<Option<UsageId>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.usage_id().await }).await?
    }
}

impl Core {
    pub(super) async fn usage_id(&self) -> Result<Option<UsageId>, Error> {
        if !self.can(Feature::UsageId) {
            return Ok(None);
        }
        match self.ask(|id| ClientMsg::UsageId { id }).await? {
            ServerMsg::UsageId { usage_id, .. } => Ok(usage_id),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }
}
