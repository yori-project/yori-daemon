//! Cross-machine Browser Agent & CDP tunnel client methods (Gate M8g, T8g.3).

use super::{Core, Link};
use crate::{Client, Error};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::mpsc;
use yori_proto::browser::{BrowserAsk, BrowserCall, BrowserCdpOpen, BrowserClientMsg, BrowserReply, BrowserServerMsg};
use yori_proto::{ClientMsg, ServerMsg};

/// Event pushed by the daemon to a registered Owner browser host (`yori-app`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserHostEvent {
    /// Control call (`cdp_open` / `cdp_http`).
    Ask(BrowserAsk),
    /// Open a streaming CDP tunnel to `path` on the isolated Agent browser helper.
    CdpOpen(BrowserCdpOpen),
    /// Inbound CDP JSON frame from the remote agent.
    CdpFrame {
        /// Tunnel id.
        cdp_id: u64,
        /// UTF-8 CDP JSON text.
        payload: String,
    },
    /// Remote agent closed the CDP tunnel.
    CdpClose {
        /// Tunnel id.
        cdp_id: u64,
        /// Human-readable close reason.
        reason: String,
    },
}

/// Event delivered to a `yori browser cdp` client on one open CDP tunnel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserCdpEvent {
    /// Inbound CDP JSON frame from the isolated Agent browser helper.
    Frame(String),
    /// Tunnel closed by the host or daemon.
    Close(String),
}

/// Per-client state for hosting browser panes and active agent-side CDP tunnels.
#[derive(Default)]
pub(super) struct BrowserHostState {
    pub(super) active: AtomicBool,
    pub(super) host_tx: Mutex<Option<mpsc::UnboundedSender<BrowserHostEvent>>>,
    pub(super) ask_links: Mutex<BTreeMap<u64, Weak<Link>>>,
    pub(super) cdp_rx: Mutex<BTreeMap<u64, mpsc::UnboundedSender<BrowserCdpEvent>>>,
}

impl Client {
    /// Register this Owner connection as a live embedded browser host and
    /// return a receiver of incoming [`BrowserHostEvent`]s.
    pub async fn register_browser_host(&self) -> Result<mpsc::UnboundedReceiver<BrowserHostEvent>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.register_browser_host().await }).await?
    }

    /// Answer an incoming [`BrowserAsk`] (`call_id`) with `reply`.
    pub async fn respond_browser_ask(&self, call_id: u64, reply: BrowserReply) -> Result<(), Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.respond_browser_ask(call_id, reply).await }).await?
    }

    /// Run one control browser call (`cdp_open` or `cdp_http`) on an attached Owner app.
    pub async fn browser_call(&self, call: BrowserCall) -> Result<BrowserReply, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.browser_call(call).await }).await?
    }

    /// Open a streaming CDP tunnel to `path` on the attached Owner app's Agent browser helper.
    pub async fn open_browser_cdp(
        &self,
        session: u64,
        path: String,
    ) -> Result<(u64, mpsc::UnboundedReceiver<BrowserCdpEvent>), Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.open_browser_cdp(session, path).await }).await?
    }

    /// Send one CDP JSON text frame on `cdp_id` (either direction).
    pub async fn send_browser_cdp_frame(&self, cdp_id: u64, payload: String) -> Result<(), Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.send_browser_cdp_frame(cdp_id, payload).await }).await?
    }

    /// Close CDP tunnel `cdp_id` with `reason` (either direction).
    pub async fn close_browser_cdp(&self, cdp_id: u64, reason: String) -> Result<(), Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.close_browser_cdp(cdp_id, reason).await }).await?
    }
}

impl Core {
    fn should_register_legacy_browser(&self) -> bool {
        let app_bridge_hosting = self.hosts.app_bridge.active.load(Ordering::Acquire);
        self.current().is_ok_and(|link| !(app_bridge_hosting && link.supports_app_bridge()))
    }

    async fn register_browser_host(&self) -> Result<mpsc::UnboundedReceiver<BrowserHostEvent>, Error> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.hosts.browser.host_tx.lock().unwrap() = Some(tx);
        self.hosts.browser.active.store(true, Ordering::Release);
        if self.should_register_legacy_browser()
            && let Ok(ServerMsg::Error { .. } | ServerMsg::Refused { .. }) =
                self.ask(|id| ClientMsg::Browser(BrowserClientMsg::HostRegister { id, active: true })).await
        {
            self.hosts.browser.active.store(false, Ordering::Release);
            *self.hosts.browser.host_tx.lock().unwrap() = None;
            return Err(Error::Refused("only an owner of this machine can host browser panes".into()));
        }
        Ok(rx)
    }

    /// Re-register as a legacy browser host when this client is not already hosting `app-bridge`.
    pub(super) fn reregister_browser_host(self: &Arc<Self>) {
        if !self.hosts.browser.active.load(Ordering::Acquire) {
            return;
        }
        let core = self.clone();
        tokio::spawn(async move {
            if core.should_register_legacy_browser() {
                let _ = core.ask(|id| ClientMsg::Browser(BrowserClientMsg::HostRegister { id, active: true })).await;
            }
        });
    }

    /// Deliver any server-pushed [`BrowserServerMsg`] (`id() == None`) to the
    /// registered browser host or matching agent CDP tunnel.
    pub(super) fn deliver_browser_push(&self, link: &Arc<Link>, msg: BrowserServerMsg) {
        match msg {
            BrowserServerMsg::Ask(ask) => {
                let call_id = ask.call_id;
                self.hosts.browser.ask_links.lock().unwrap().insert(call_id, Arc::downgrade(link));
                if !self.push_host(link, BrowserHostEvent::Ask(ask)) {
                    self.hosts.browser.ask_links.lock().unwrap().remove(&call_id);
                }
            }
            BrowserServerMsg::CdpOpen(open) => {
                let _ = self.push_host(link, BrowserHostEvent::CdpOpen(open));
            }
            BrowserServerMsg::CdpFrame { cdp_id, payload } => {
                if let Some(tx) = self.hosts.browser.cdp_rx.lock().unwrap().get(&cdp_id) {
                    let _ = tx.send(BrowserCdpEvent::Frame(payload));
                } else {
                    let _ = self.push_host(link, BrowserHostEvent::CdpFrame { cdp_id, payload });
                }
            }
            BrowserServerMsg::CdpClose { cdp_id, reason } => {
                if let Some(tx) = self.hosts.browser.cdp_rx.lock().unwrap().remove(&cdp_id) {
                    let _ = tx.send(BrowserCdpEvent::Close(reason));
                } else {
                    let _ = self.push_host(link, BrowserHostEvent::CdpClose { cdp_id, reason });
                }
            }
            BrowserServerMsg::Reply { .. } | BrowserServerMsg::CdpConnected { .. } => {}
        }
    }

    fn push_host(&self, link: &Arc<Link>, ev: BrowserHostEvent) -> bool {
        let mut slot = self.hosts.browser.host_tx.lock().unwrap();
        let Some(tx) = slot.as_ref() else { return false };
        if tx.send(ev).is_ok() {
            return true;
        }
        *slot = None;
        self.hosts.browser.active.store(false, Ordering::Release);
        let link = link.clone();
        let reg_id = self.id();
        tokio::spawn(async move {
            let _ = link
                .ask(reg_id, ClientMsg::Browser(BrowserClientMsg::HostRegister { id: reg_id, active: false }))
                .await;
        });
        false
    }

    async fn respond_browser_ask(&self, call_id: u64, reply: BrowserReply) -> Result<(), Error> {
        let origin = self
            .hosts
            .browser
            .ask_links
            .lock()
            .unwrap()
            .remove(&call_id)
            .and_then(|weak| weak.upgrade())
            .ok_or(Error::Disconnected)?;
        let id = self.id();
        match origin.ask(id, ClientMsg::Browser(BrowserClientMsg::Respond { id, call_id, reply })).await? {
            ServerMsg::Done { .. } => Ok(()),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    async fn browser_call(&self, call: BrowserCall) -> Result<BrowserReply, Error> {
        match self.ask(|id| ClientMsg::Browser(BrowserClientMsg::Call { id, call })).await? {
            ServerMsg::Browser(BrowserServerMsg::Reply { reply, .. }) => Ok(reply),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    async fn open_browser_cdp(
        &self,
        session: u64,
        path: String,
    ) -> Result<(u64, mpsc::UnboundedReceiver<BrowserCdpEvent>), Error> {
        let reply = self.ask(|id| ClientMsg::Browser(BrowserClientMsg::CdpConnect { id, session, path })).await?;
        let ServerMsg::Browser(BrowserServerMsg::CdpConnected { cdp_id, .. }) = reply else {
            return Err(Error::NotAnswered(format!("unexpected answer {reply:?}")));
        };
        let (tx, rx) = mpsc::unbounded_channel();
        self.hosts.browser.cdp_rx.lock().unwrap().insert(cdp_id, tx);
        Ok((cdp_id, rx))
    }

    async fn send_browser_cdp_frame(&self, cdp_id: u64, payload: String) -> Result<(), Error> {
        let link = self.current()?;
        let msg = ClientMsg::Browser(BrowserClientMsg::CdpFrame { id: 0, cdp_id, payload });
        link.send(0, &msg).await.map_err(|e| self.after_close(e))
    }

    async fn close_browser_cdp(&self, cdp_id: u64, reason: String) -> Result<(), Error> {
        self.hosts.browser.cdp_rx.lock().unwrap().remove(&cdp_id);
        let link = self.current()?;
        let msg = ClientMsg::Browser(BrowserClientMsg::CdpClose { id: 0, cdp_id, reason });
        link.send(0, &msg).await.map_err(|e| self.after_close(e))
    }
}
