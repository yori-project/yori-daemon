//! Cross-machine Browser Agent & isolated CDP tunnel broker (Gate M8g, T8g.3):
//! tracks registered Owner browser hosts, in-flight control calls, active CDP
//! WebSocket streams, and per-session loopback CDP listeners.

use crate::browser_cdp::{ListenerSpec, SessionListeners};
use anyhow::{Result, bail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use yori_proto::ServerMsg;
use yori_proto::browser::{BrowserAsk, BrowserCall, BrowserCdpOpen, BrowserReply, BrowserServerMsg};

/// Maximum time a `BrowserCall` waits for user consent + completion.
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(65);
/// Synthetic internal connection id space for daemon-hosted loopback CDP listeners.
const INTERNAL_CONN_BASE: u64 = 1u64 << 62;

type PeerOut = mpsc::Sender<(u16, ServerMsg)>;
type PendingCall = (u64, oneshot::Sender<BrowserReply>);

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

/// Tracks Owner connections registered as browser hosts, pending calls, live
/// CDP tunnels, and daemon-hosted loopback CDP listeners.
#[derive(Default)]
pub(crate) struct BrowserBroker {
    hosts: Mutex<Vec<(u64, PeerOut)>>,
    pending: Mutex<BTreeMap<u64, PendingCall>>,
    streams: Mutex<BTreeMap<u64, CdpStream>>,
    listeners: SessionListeners,
    next_call: AtomicU64,
    next_cdp: AtomicU64,
}

impl BrowserBroker {
    /// Register or unregister `conn_id` as an active Owner browser host.
    pub(crate) fn set_host(&self, conn_id: u64, out: PeerOut, active: bool) {
        let mut hosts = self.hosts.lock().unwrap();
        hosts.retain(|(id, _)| *id != conn_id);
        if active {
            hosts.push((conn_id, out));
        } else {
            drop(hosts);
            self.fail_pending_for(conn_id, "browser host unregistered");
            self.close_streams_for(conn_id, "browser host unregistered");
            self.listeners.stop_for_host(conn_id);
        }
    }

    /// Clean up when any connection (host or agent) closes.
    pub(crate) fn unregister(&self, conn_id: u64) {
        self.hosts.lock().unwrap().retain(|(id, _)| *id != conn_id);
        self.fail_pending_for(conn_id, "browser host disconnected");
        self.close_streams_for(conn_id, "peer disconnected");
        self.listeners.stop_for_host(conn_id);
    }

    /// Complete an in-flight call answered by `conn_id`.
    pub(crate) fn respond(&self, conn_id: u64, call_id: u64, reply: BrowserReply) -> Result<()> {
        let entry = {
            let mut pending = self.pending.lock().unwrap();
            match pending.get(&call_id) {
                Some((owner, _)) if *owner == conn_id => pending.remove(&call_id),
                Some(_) => bail!("browser call {call_id} belongs to another connection"),
                None => None,
            }
        };
        if let Some((_, tx)) = entry {
            let _ = tx.send(reply);
        }
        Ok(())
    }

    /// Start or reuse the daemon-hosted loopback CDP listener for `spec.session`.
    pub(crate) fn ensure_listener(self: &Arc<Self>, spec: ListenerSpec) -> Result<Value> {
        self.listeners.ensure(self, spec)
    }

    /// Current loopback CDP listener status for `session`.
    pub(crate) fn status(&self, session: u64) -> Value {
        self.listeners.status(session)
    }

    /// Open a streaming CDP tunnel from `agent` to the active Owner browser host.
    pub(crate) fn open_cdp(
        &self,
        agent: (u64, PeerOut),
        session: u64,
        caller_terminal: String,
        path: String,
    ) -> Result<u64> {
        let (agent_conn, agent_out) = agent;
        let (host_conn, host_out) = self.pick_host()?;
        let cdp_id = self.next_cdp.fetch_add(1, Ordering::Relaxed) + 1;
        let open = BrowserCdpOpen { cdp_id, session, caller_terminal, path };
        if host_out.try_send((0, ServerMsg::Browser(BrowserServerMsg::CdpOpen(open)))).is_err() {
            bail!("connected Yori app browser host queue is full or closed");
        }
        self.streams.lock().unwrap().insert(cdp_id, CdpStream { agent_conn, agent_out, host_conn, host_out });
        Ok(cdp_id)
    }

    /// Open a streaming CDP tunnel on behalf of a daemon-hosted loopback listener.
    pub(crate) fn open_cdp_internal(&self, session: u64, path: String) -> Result<InternalCdp> {
        let (tx, rx) = mpsc::channel(256);
        let conn_id = INTERNAL_CONN_BASE + self.next_call.fetch_add(1, Ordering::Relaxed) + 1;
        let cdp_id = self.open_cdp((conn_id, tx), session, String::new(), path)?;
        Ok(InternalCdp { cdp_id, conn_id, rx })
    }

    /// Dispatch a `BrowserCall` (`cdp_http`) from a daemon-hosted loopback listener.
    pub(crate) async fn call_internal(&self, session: u64, call: BrowserCall) -> BrowserReply {
        let Ok((_, call_id, rx)) = self.dispatch(session, String::new(), call) else {
            return BrowserReply { ok: false, result_json: String::new(), error: "browser host unavailable".into() };
        };
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => BrowserReply { ok: false, result_json: String::new(), error: "browser host dropped".into() },
            Err(_) => {
                self.cancel(call_id);
                BrowserReply { ok: false, result_json: String::new(), error: "CDP HTTP timed out".into() }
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

    pub(crate) fn dispatch(
        &self,
        session: u64,
        caller_terminal: String,
        call: BrowserCall,
    ) -> Result<(u64, u64, oneshot::Receiver<BrowserReply>)> {
        let (host_id, host_out) = self.pick_host()?;
        let call_id = self.next_call.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(call_id, (host_id, tx));
        let ask = BrowserAsk {
            call_id,
            session,
            caller_terminal,
            action: call.action,
            target: call.target,
            params_json: call.params_json,
        };
        if host_out.try_send((0, ServerMsg::Browser(BrowserServerMsg::Ask(ask)))).is_err() {
            self.pending.lock().unwrap().remove(&call_id);
            bail!("connected Yori app browser host queue is full or closed");
        }
        Ok((host_id, call_id, rx))
    }

    pub(crate) fn cancel(&self, call_id: u64) {
        self.pending.lock().unwrap().remove(&call_id);
    }

    fn pick_host(&self) -> Result<(u64, PeerOut)> {
        let mut hosts = self.hosts.lock().unwrap();
        hosts.retain(|(_, out)| !out.is_closed());
        hosts
            .last()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no Yori app with browser support is connected to this machine"))
    }

    fn fail_pending_for(&self, conn_id: u64, why: &str) {
        let mut pending = self.pending.lock().unwrap();
        let ids: Vec<u64> = pending.iter().filter(|(_, (owner, _))| *owner == conn_id).map(|(k, _)| *k).collect();
        for id in ids {
            if let Some((_, tx)) = pending.remove(&id) {
                let _ = tx.send(BrowserReply { ok: false, result_json: String::new(), error: why.into() });
            }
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

    #[tokio::test]
    async fn broker_dispatches_to_host_and_cleans_up_on_disconnect() {
        let broker = BrowserBroker::default();
        let (host_tx, mut host_rx) = mpsc::channel(8);
        let (agent_tx, mut agent_rx) = mpsc::channel(8);
        broker.set_host(7, host_tx, true);

        let call =
            BrowserCall { session: 1, action: "cdp_open".into(), target: String::new(), params_json: "{}".into() };
        let (host_id, call_id, reply_rx) = broker.dispatch(1, "work/1".into(), call).unwrap();
        assert_eq!(host_id, 7);
        let (_, msg) = host_rx.recv().await.unwrap();
        let ServerMsg::Browser(BrowserServerMsg::Ask(ask)) = msg else { panic!("expected Ask") };
        assert_eq!(ask.call_id, call_id);
        broker
            .respond(7, call_id, BrowserReply { ok: true, result_json: r#"{"ok":1}"#.into(), error: String::new() })
            .unwrap();
        assert!(reply_rx.await.unwrap().ok);

        let cdp_id = broker.open_cdp((42, agent_tx), 1, "work/1".into(), "/devtools/browser/1".into()).unwrap();
        let (_, open_msg) = host_rx.recv().await.unwrap();
        assert!(matches!(open_msg, ServerMsg::Browser(BrowserServerMsg::CdpOpen(o)) if o.cdp_id == cdp_id));

        broker.forward_cdp_frame(42, cdp_id, r#"{"id":1}"#.into());
        let (_, to_host) = host_rx.recv().await.unwrap();
        assert!(matches!(to_host, ServerMsg::Browser(BrowserServerMsg::CdpFrame { cdp_id: id, .. }) if id == cdp_id));

        broker.forward_cdp_frame(7, cdp_id, r#"{"id":1,"result":{}}"#.into());
        let (_, to_agent) = agent_rx.recv().await.unwrap();
        assert!(matches!(to_agent, ServerMsg::Browser(BrowserServerMsg::CdpFrame { cdp_id: id, .. }) if id == cdp_id));

        broker.unregister(7);
        let (_, closed) = agent_rx.recv().await.unwrap();
        assert!(matches!(closed, ServerMsg::Browser(BrowserServerMsg::CdpClose { cdp_id: id, .. }) if id == cdp_id));
    }
}
