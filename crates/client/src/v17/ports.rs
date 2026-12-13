//! Every TCP port the user's programs on a machine listen on, looked up by
//! its daemon as it is asked (`Ports`): [`Client::ports`]. Each terminal's
//! own are in the listing, kept current ([`crate::Terminal::ports`]).

use super::Core;
use crate::{Client, Error, Port};
use yori_proto::{ClientMsg, ServerMsg};

impl Client {
    /// Every TCP port this user's programs on the machine listen on, in a
    /// terminal or not, by port, as its daemon looks them up now (at most
    /// [`crate::MAX_PORTS`]). An Owner of the machine only: the daemon
    /// refuses anyone else.
    pub async fn ports(&self) -> Result<Vec<Port>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.ports().await }).await?
    }
}

impl Core {
    async fn ports(&self) -> Result<Vec<Port>, Error> {
        match self.ask(|id| ClientMsg::Ports { id }).await? {
            ServerMsg::PortList { ports, .. } => Ok(ports),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }
}
