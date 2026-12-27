//! An app opts in for each connection, without replaying opens across links.

use super::{Core, Link, Way, speech::Speech};
use crate::{Client, Error, OpenAsked, OpenInApp, Runtime};
use std::sync::{Arc, Weak};
use tokio::sync::broadcast;
use yori_proto::{ClientMsg, Refusal, ServerMsg, capability};

type Delivery = Option<(Weak<Link>, OpenAsked)>;
pub(super) type Actions = broadcast::Sender<Delivery>;

impl Client {
    /// Ask every listening Owner. The count is accepted notifications, never confirmation of display.
    pub async fn open_in_app(&self, ask: OpenInApp) -> Result<u32, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.open_in_app(ask).await }).await?
    }

    /// Subscribe to live requests, including on subsequent supported connections.
    /// Returns after the initial watch is acknowledged, or immediately on older daemons.
    pub async fn app_actions(&self) -> Result<AppActions, Error> {
        let core = self.core.clone();
        let incoming = core.actions.subscribe();
        let link = core.current()?;
        self.runtime.run(async move { core.watch_actions(&link).await }).await??;
        Ok(AppActions { incoming, closed: false, _runtime: self.runtime.clone() })
    }

    /// Connect locally without redialing. A caller check stays bound to this connection.
    pub async fn connect_once(options: crate::Options) -> Result<Client, Error> {
        let runtime = Arc::new(Runtime::new()?);
        let core = runtime.run(Core::initial(Core::new(options, Way::Local))).await??;
        Ok(Client { core, runtime })
    }
}

/// Live requests. A slow reader skips excess requests without affecting session state.
pub struct AppActions {
    incoming: broadcast::Receiver<Delivery>,
    closed: bool,
    _runtime: Arc<Runtime>,
}

impl AppActions {
    /// Wait for the next request from a still-connected daemon.
    pub async fn next(&mut self) -> Option<OpenAsked> {
        while !self.closed {
            match self.incoming.recv().await {
                Ok(Some((link, event))) if link.upgrade().is_some_and(|l| !l.is_gone()) => return Some(event),
                Ok(Some(_)) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Ok(None) | Err(broadcast::error::RecvError::Closed) => self.closed = true,
            }
        }
        None
    }
}

impl Link {
    pub(super) fn can_open(&self) -> bool {
        matches!(self.speech, Speech::One) && self.capabilities.iter().any(|c| c == capability::AGENT_TOOLS)
    }
}

impl Core {
    pub(super) async fn open_in_app(&self, ask: OpenInApp) -> Result<u32, Error> {
        let link = self.current()?;
        if !link.can_open() {
            return Err(Error::NotAnswered(format!(
                "update the daemon to Yori {} or later for agent tools",
                capability::AGENT_TOOLS_SINCE
            )));
        }
        let id = self.id();
        match link.ask(id, ClientMsg::OpenInApp { id, ask }).await? {
            ServerMsg::OpenedInApp { delivered_to, .. } => Ok(delivered_to),
            ServerMsg::Refused { refusal, .. } => Err(refused(refusal)),
            _ => Err(Error::NotAnswered("unexpected answer to OpenInApp".into())),
        }
    }

    pub(super) fn resume_actions(self: &Arc<Self>, link: &Arc<Link>) {
        if self.actions.receiver_count() > 0 {
            let core = self.clone();
            let link = link.clone();
            tokio::spawn(async move {
                if let Err(e) = core.watch_actions(&link).await {
                    tracing::warn!("couldn't subscribe to app actions: {e}");
                }
            });
        }
    }

    async fn watch_actions(&self, link: &Link) -> Result<(), Error> {
        if !link.can_open() {
            return Ok(());
        }
        let id = self.id();
        match link.ask(id, ClientMsg::WatchAppActions { id }).await? {
            ServerMsg::Done { .. } => Ok(()),
            ServerMsg::Refused { refusal, .. } => Err(refused(refusal)),
            _ => Err(Error::NotAnswered("unexpected answer to WatchAppActions".into())),
        }
    }
}

fn refused(why: Refusal) -> Error {
    Error::Refused(
        match why {
            Refusal::Busy => "too many open requests, try again shortly",
            Refusal::Ended => "the calling terminal is unknown or has ended",
            _ => "only a machine owner can listen, and only a local machine owner can ask to open",
        }
        .into(),
    )
}
