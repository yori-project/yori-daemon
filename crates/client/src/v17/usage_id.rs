//! What the app's anonymous usage counts are told of a machine: its usage ID,
//! by which they know it again, and its system ([`Client::usage_facts`]).

use super::Core;
use crate::{Client, Error, Feature, System, UsageId};
use yori_proto::{ClientMsg, ServerMsg};

/// What a machine's daemon says of it for the app's anonymous usage counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsageFacts {
    /// `None` if the machine can't keep one.
    pub usage_id: Option<UsageId>,
    /// The system the daemon was built for: `None` from a daemon before
    /// 0.1.31, and for one without a word ([`System`]).
    pub system: Option<System>,
}

impl Client {
    /// This machine's usage ID, which its daemon makes the first time one is
    /// asked for, and its system: ask only to report usage. Neither, with
    /// nothing asked, from a daemon without [`Feature::UsageId`]. An Owner of
    /// the machine only: the daemon refuses anyone else.
    pub async fn usage_facts(&self) -> Result<UsageFacts, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.usage_facts().await }).await?
    }

    /// The usage ID alone, as [`usage_facts`](Self::usage_facts) gives it.
    pub async fn usage_id(&self) -> Result<Option<UsageId>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.usage_id().await }).await?
    }
}

impl Core {
    pub(super) async fn usage_id(&self) -> Result<Option<UsageId>, Error> {
        Ok(self.usage_facts().await?.usage_id)
    }

    pub(super) async fn usage_facts(&self) -> Result<UsageFacts, Error> {
        if !self.can(Feature::UsageId) {
            return Ok(UsageFacts::default());
        }
        match self.ask(|id| ClientMsg::UsageId { id }).await? {
            ServerMsg::UsageId { usage_id, system, .. } => Ok(UsageFacts { usage_id, system }),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }
}
