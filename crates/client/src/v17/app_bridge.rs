//! Generic request-response App Bridge client methods.

use super::{Core, Link, speech::Speech};
use crate::{Client, Error};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::mpsc;
use yori_proto::app_bridge::{AppAsk, AppBridgeClientMsg, AppBridgeServerMsg, AppCall, AppReply};
use yori_proto::{ClientMsg, Refusal, ServerMsg, capability};

/// Combined host state for generic App Bridge and legacy Browser CDP streams.
#[derive(Default)]
pub(super) struct HostStates {
    pub(super) app_bridge: AppBridgeHostState,
    pub(super) browser: super::browser::BrowserHostState,
}

/// Per-client state for hosting allowlisted App Bridge calls.
#[derive(Default)]
pub(super) struct AppBridgeHostState {
    pub(super) active: AtomicBool,
    host_tx: Mutex<Option<mpsc::UnboundedSender<AppAsk>>>,
    /// Maps each delivered `call_id` to the exact `Link` that delivered it so
    /// a late reply after reconnect can never answer a reused `call_id`.
    ask_links: Mutex<BTreeMap<u64, Weak<Link>>>,
}

impl Link {
    pub(super) fn supports_app_bridge(&self) -> bool {
        matches!(self.speech, Speech::One) && self.capabilities.iter().any(|c| c == capability::APP_BRIDGE)
    }
}

impl Client {
    /// Whether the connected daemon advertises the `app-bridge` capability.
    pub fn supports_app_bridge(&self) -> bool {
        self.core.current().is_ok_and(|link| link.supports_app_bridge())
    }

    /// Register this Owner connection as a live App Bridge host and return a
    /// receiver of incoming [`AppAsk`] calls (re-registered on reconnect).
    pub async fn register_app_bridge(&self) -> Result<mpsc::UnboundedReceiver<AppAsk>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.register_app_bridge().await }).await?
    }

    /// Answer an incoming [`AppAsk`] (`call_id`) with `reply`.
    pub async fn respond_app_ask(&self, call_id: u64, reply: AppReply) -> Result<(), Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.respond_app_ask(call_id, reply).await }).await?
    }

    /// Call one allowlisted command on an attached Owner app through the daemon.
    pub async fn app_call(&self, call: AppCall) -> Result<AppReply, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.app_call(call).await }).await?
    }
}

impl Core {
    async fn register_app_bridge(&self) -> Result<mpsc::UnboundedReceiver<AppAsk>, Error> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.hosts.app_bridge.host_tx.lock().unwrap() = Some(tx);
        self.hosts.app_bridge.active.store(true, Ordering::Release);
        if self.current().is_ok_and(|link| link.supports_app_bridge())
            && let Ok(ServerMsg::Refused { refusal, .. }) =
                self.ask(|id| ClientMsg::AppBridge(AppBridgeClientMsg::Register { id, active: true })).await
        {
            self.hosts.app_bridge.active.store(false, Ordering::Release);
            *self.hosts.app_bridge.host_tx.lock().unwrap() = None;
            return Err(refused(refusal));
        }
        Ok(rx)
    }

    /// Close all active CDP streams and invalidate in-flight ask links when the
    /// underlying daemon connection drops.
    pub(super) fn on_link_lost_hosts(&self) {
        self.hosts.app_bridge.ask_links.lock().unwrap().clear();
        self.hosts.browser.ask_links.lock().unwrap().clear();
        let dropped = std::mem::take(&mut *self.hosts.browser.cdp_rx.lock().unwrap());
        for (_, tx) in dropped {
            let _ = tx.send(super::browser::BrowserCdpEvent::Close("daemon connection lost".into()));
        }
    }

    /// Shut down host receivers and CDP streams when this client closes for good.
    pub(super) fn close_hosts(&self) {
        self.hosts.app_bridge.active.store(false, Ordering::Release);
        *self.hosts.app_bridge.host_tx.lock().unwrap() = None;
        self.hosts.browser.active.store(false, Ordering::Release);
        *self.hosts.browser.host_tx.lock().unwrap() = None;
        self.on_link_lost_hosts();
    }

    /// Re-register App Bridge and legacy browser hosts whenever a new daemon connection comes up.
    pub(super) fn reregister_hosts(self: &Arc<Self>) {
        self.reregister_app_bridge();
        self.reregister_browser_host();
    }

    fn reregister_app_bridge(self: &Arc<Self>) {
        if !self.hosts.app_bridge.active.load(Ordering::Acquire) {
            return;
        }
        let core = self.clone();
        tokio::spawn(async move {
            if core.current().is_ok_and(|link| link.supports_app_bridge()) {
                let _ = core.ask(|id| ClientMsg::AppBridge(AppBridgeClientMsg::Register { id, active: true })).await;
            }
        });
    }

    /// Route server-pushed App Bridge or Browser host frames (`id() == None`), returning
    /// `None` when consumed or `Some(msg)` for normal channel-0 handling.
    pub(super) fn take_host_push(&self, link: &Arc<Link>, msg: ServerMsg) -> Option<ServerMsg> {
        match msg {
            ServerMsg::AppBridge(b) if b.id().is_none() => {
                self.deliver_app_bridge_push(link, b);
                None
            }
            ServerMsg::Browser(b) if b.id().is_none() => {
                self.deliver_browser_push(link, b);
                None
            }
            other => Some(other),
        }
    }

    fn deliver_app_bridge_push(&self, link: &Arc<Link>, msg: AppBridgeServerMsg) {
        let AppBridgeServerMsg::Ask(ask) = msg else { return };
        let call_id = ask.call_id;
        let sent = {
            let mut slot = self.hosts.app_bridge.host_tx.lock().unwrap();
            match slot.as_ref() {
                Some(tx) => {
                    self.hosts.app_bridge.ask_links.lock().unwrap().insert(call_id, Arc::downgrade(link));
                    if tx.send(ask).is_ok() {
                        true
                    } else {
                        *slot = None;
                        self.hosts.app_bridge.active.store(false, Ordering::Release);
                        self.hosts.app_bridge.ask_links.lock().unwrap().remove(&call_id);
                        false
                    }
                }
                None => false,
            }
        };
        if !sent {
            self.unregister_dead_app_bridge(link.clone(), call_id);
        }
    }

    fn unregister_dead_app_bridge(&self, link: Arc<Link>, call_id: u64) {
        let reg_id = self.id();
        let resp_id = self.id();
        tokio::spawn(async move {
            let reply = AppReply {
                ok: false,
                result_json: String::new(),
                error: "connected Yori app host stopped listening".into(),
            };
            let _ = link
                .ask(resp_id, ClientMsg::AppBridge(AppBridgeClientMsg::Respond { id: resp_id, call_id, reply }))
                .await;
            let _ = link
                .ask(reg_id, ClientMsg::AppBridge(AppBridgeClientMsg::Register { id: reg_id, active: false }))
                .await;
        });
    }

    async fn respond_app_ask(&self, call_id: u64, reply: AppReply) -> Result<(), Error> {
        let origin = self
            .hosts
            .app_bridge
            .ask_links
            .lock()
            .unwrap()
            .remove(&call_id)
            .and_then(|weak| weak.upgrade())
            .ok_or(Error::Disconnected)?;
        let id = self.id();
        match origin.ask(id, ClientMsg::AppBridge(AppBridgeClientMsg::Respond { id, call_id, reply })).await? {
            ServerMsg::Done { .. } => Ok(()),
            ServerMsg::Refused { refusal, .. } => Err(refused(refusal)),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    async fn app_call(&self, call: AppCall) -> Result<AppReply, Error> {
        let link = self.current()?;
        if !link.supports_app_bridge() {
            return Err(Error::Unsupported(format!(
                "update the daemon to Yori {} or later for app-bridge",
                capability::APP_BRIDGE_SINCE
            )));
        }
        let id = self.id();
        match link.ask(id, ClientMsg::AppBridge(AppBridgeClientMsg::Call { id, call })).await? {
            ServerMsg::AppBridge(AppBridgeServerMsg::Reply { reply, .. }) => Ok(reply),
            ServerMsg::Refused { refusal, .. } => Err(refused(refusal)),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }
}

fn refused(why: Refusal) -> Error {
    match why {
        Refusal::Busy => Error::Busy,
        Refusal::Unreachable => Error::NoAnswer("no Yori app is currently connected to this machine".into()),
        Refusal::NotFound => {
            Error::Unsupported("connected Yori app does not support app-bridge (update Yori to 0.2.8 or later)".into())
        }
        Refusal::Ended => Error::Refused("the calling terminal is unknown or has ended".into()),
        _ => Error::Refused("app-bridge is only available to a local machine owner in a solo session".into()),
    }
}
