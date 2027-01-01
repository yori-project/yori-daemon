//! Cross-machine Browser CDP tunnel & loopback listener broker (Gate M8g, T8g.3):
//! delegates host tracking and request-response calls to [`AppBridgeBroker`]
//! and owns only live bidirectional CDP WebSocket streams and per-session
//! daemon loopback listeners.

use crate::app_bridge::{AppBridgeBroker, CALL_TIMEOUT, DispatchCall, PeerOut};
use crate::browser_cdp::{ListenerSpec, SessionListeners};
use anyhow::{Result, bail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use yori_proto::ServerMsg;
use yori_proto::app_bridge::AppReply;
use yori_proto::browser::{BrowserCdpOpen, BrowserServerMsg};

/// Synthetic internal connection id space for daemon-hosted loopback CDP listeners.
const INTERNAL_CONN_BASE: u64 = 1u64 << 62;
/// Maximum concurrent open CDP WebSocket streams across this daemon.
const MAX_CDP_STREAMS: usize = 64;

/// Handle to one internal CDP stream opened by a daemon-hosted loopback listener.
pub(crate) struct InternalCdp {
    pub(crate) cdp_id: u64,
    pub(crate) conn_id: u64,
    pub(crate) rx: mpsc::Receiver<(u16, ServerMsg)>,
}

struct CdpStream {
    agent_conn: u64,
    agent_out: PeerOut,
    host_conn: u64,
    host_out: PeerOut,
}

/// Tracks live CDP WebSocket tunnels and daemon-hosted loopback CDP listeners,
/// backed by the daemon's single [`AppBridgeBroker`].
pub(crate) struct BrowserBroker {
    bridge: Arc<AppBridgeBroker>,
    streams: Mutex<BTreeMap<u64, CdpStream>>,
    listeners: SessionListeners,
    next_cdp: AtomicU64,
}

impl BrowserBroker {
    pub(crate) fn new(bridge: Arc<AppBridgeBroker>) -> Self {
        Self {
            bridge,
            streams: Mutex::new(BTreeMap::new()),
            listeners: SessionListeners::default(),
            next_cdp: AtomicU64::new(0),
        }
    }

    /// Stop streams and loopback listeners owned by `conn_id` when a host unregisters.
    pub(crate) fn on_host_gone(&self, conn_id: u64, why: &str) {
        self.close_streams_for(conn_id, why);
        self.listeners.stop_for_host(conn_id);
    }

    /// Clean up when any connection (host or agent) closes.
    pub(crate) fn unregister(&self, conn_id: u64) {
        self.close_streams_for(conn_id, "peer disconnected");
        self.listeners.stop_for_host(conn_id);
    }

    /// Start or reuse the daemon-hosted loopback CDP listener for `spec.session`.
    pub(crate) fn ensure_listener(self: &Arc<Self>, spec: ListenerSpec) -> Result<Value> {
        self.listeners.ensure(self, spec)
    }

    /// Current loopback CDP listener status for `session`.
    pub(crate) fn status(&self, session: u64) -> Value {
        self.listeners.status(session)
    }

    /// Open a streaming CDP tunnel from `agent` to the active Owner app host.
    pub(crate) fn open_cdp(
        &self,
        agent: (u64, PeerOut),
        session: u64,
        caller_terminal: String,
        path: String,
    ) -> Result<u64> {
        let (agent_conn, agent_out) = agent;
        let (host_conn, host_out, _) = self.bridge.pick_host(false).map_err(|e| anyhow::anyhow!("{e}"))?;
        let cdp_id = self.next_cdp.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut streams = self.streams.lock().unwrap();
            if streams.len() >= MAX_CDP_STREAMS {
                bail!("too many open CDP streams, close an existing browser session first");
            }
            streams.insert(cdp_id, CdpStream { agent_conn, agent_out, host_conn, host_out: host_out.clone() });
        }
        let open = BrowserCdpOpen { cdp_id, session, caller_terminal, path };
        if host_out.try_send((0, ServerMsg::Browser(BrowserServerMsg::CdpOpen(open)))).is_err() {
            self.streams.lock().unwrap().remove(&cdp_id);
            bail!("connected Yori app browser host queue is full or closed");
        }
        Ok(cdp_id)
    }

    /// Open a streaming CDP tunnel on behalf of a daemon-hosted loopback listener.
    pub(crate) fn open_cdp_internal(&self, session: u64, path: String) -> Result<InternalCdp> {
        let (tx, rx) = mpsc::channel(256);
        let conn_id = INTERNAL_CONN_BASE + self.next_cdp.fetch_add(1, Ordering::Relaxed) + 1;
        let cdp_id = self.open_cdp((conn_id, tx), session, String::new(), path)?;
        Ok(InternalCdp { cdp_id, conn_id, rx })
    }

    /// Dispatch a `browser.cdp_http` call from a daemon-hosted loopback listener.
    pub(crate) async fn call_cdp_http(&self, session: u64, params_json: String) -> AppReply {
        let Ok((_, call_id, rx)) = self.bridge.dispatch(DispatchCall {
            caller_conn: 0,
            session,
            terminal_id: None,
            caller_terminal: String::new(),
            command: "browser.cdp_http".into(),
            target: String::new(),
            params_json,
        }) else {
            return AppReply { ok: false, result_json: String::new(), error: "browser host unavailable".into() };
        };
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => AppReply { ok: false, result_json: String::new(), error: "browser host dropped".into() },
            Err(_) => {
                self.bridge.cancel(call_id);
                AppReply { ok: false, result_json: String::new(), error: "CDP HTTP timed out".into() }
            }
        }
    }

    /// Forward one CDP text frame from `sender_conn` to the opposite peer of `cdp_id`.
    pub(crate) fn forward_cdp_frame(&self, sender_conn: u64, cdp_id: u64, payload: String) {
        let target = {
            let streams = self.streams.lock().unwrap();
            streams.get(&cdp_id).and_then(|s| {
                if s.agent_conn == sender_conn {
                    Some(s.host_out.clone())
                } else if s.host_conn == sender_conn {
                    Some(s.agent_out.clone())
                } else {
                    None
                }
            })
        };
        if let Some(out) = target {
            let msg = ServerMsg::Browser(BrowserServerMsg::CdpFrame { cdp_id, payload });
            if out.try_send((0, msg)).is_err() {
                self.close_cdp(sender_conn, cdp_id, "CDP stream backpressure or closed".into());
            }
        }
    }

    /// Close `cdp_id` from either peer (or `cdp_id == 0` with `reason = "session:#..."`
    /// to stop the daemon's loopback listener when the user clicks Stop in `yori-app`).
    pub(crate) fn close_cdp(&self, sender_conn: u64, cdp_id: u64, reason: String) {
        if cdp_id == 0 {
            if let Some(hex) = reason.strip_prefix("session:")
                && let Some(sid) = yori_proto::parse_id(hex)
            {
                self.listeners.stop_session(sid, sender_conn);
            }
            return;
        }
        let removed = {
            let mut streams = self.streams.lock().unwrap();
            let authorized =
                streams.get(&cdp_id).is_some_and(|s| s.agent_conn == sender_conn || s.host_conn == sender_conn);
            if authorized { streams.remove(&cdp_id) } else { None }
        };
        if let Some(s) = removed {
            let peer = if s.agent_conn == sender_conn { &s.host_out } else { &s.agent_out };
            let _ = peer.try_send((0, ServerMsg::Browser(BrowserServerMsg::CdpClose { cdp_id, reason })));
        }
    }

    fn close_streams_for(&self, conn_id: u64, why: &str) {
        let dropped: Vec<(u64, CdpStream)> = {
            let mut streams = self.streams.lock().unwrap();
            let ids: Vec<u64> = streams
                .iter()
                .filter(|(_, s)| s.agent_conn == conn_id || s.host_conn == conn_id)
                .map(|(k, _)| *k)
                .collect();
            ids.into_iter().filter_map(|id| streams.remove(&id).map(|s| (id, s))).collect()
        };
        for (cdp_id, s) in dropped {
            let peer = if s.agent_conn == conn_id { &s.host_out } else { &s.agent_out };
            let _ = peer.try_send((0, ServerMsg::Browser(BrowserServerMsg::CdpClose { cdp_id, reason: why.into() })));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_bridge::{HostConn, HostMode};

    #[tokio::test]
    async fn cdp_streams_share_app_bridge_host_and_close_on_disconnect() {
        let bridge = Arc::new(AppBridgeBroker::default());
        let broker = BrowserBroker::new(bridge.clone());
        let (host_tx, mut host_rx) = mpsc::channel(8);
        let (agent_tx, mut agent_rx) = mpsc::channel(8);
        let (_tx, hangup) = tokio::sync::watch::channel(None);
        bridge.set_host(
            HostConn { conn_id: 7, out: host_tx, peer: crate::grant::Peer::ThisMachine, hangup },
            HostMode::Bridge,
            true,
        );

        let cdp_id = broker.open_cdp((42, agent_tx), 1, "work/1".into(), "/devtools/browser/1".into()).unwrap();
        let (_, open_msg) = host_rx.recv().await.unwrap();
        assert!(matches!(open_msg, ServerMsg::Browser(BrowserServerMsg::CdpOpen(o)) if o.cdp_id == cdp_id));

        broker.forward_cdp_frame(42, cdp_id, r#"{"id":1}"#.into());
        let (_, to_host) = host_rx.recv().await.unwrap();
        assert!(matches!(to_host, ServerMsg::Browser(BrowserServerMsg::CdpFrame { cdp_id: id, .. }) if id == cdp_id));

        broker.forward_cdp_frame(7, cdp_id, r#"{"id":1,"result":{}}"#.into());
        let (_, to_agent) = agent_rx.recv().await.unwrap();
        assert!(matches!(to_agent, ServerMsg::Browser(BrowserServerMsg::CdpFrame { cdp_id: id, .. }) if id == cdp_id));

        bridge.unregister(7);
        broker.unregister(7);
        let (_, closed) = agent_rx.recv().await.unwrap();
        assert!(matches!(closed, ServerMsg::Browser(BrowserServerMsg::CdpClose { cdp_id: id, .. }) if id == cdp_id));
    }
}
