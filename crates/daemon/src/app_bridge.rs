//! Generic request-response App Bridge broker: tracks connected Owner app hosts
//! (both `app-bridge` hosts and legacy `v0.2.7` browser hosts), enforces per-caller
//! rate limits, and routes in-flight RPC calls with consistent lock ordering.

use crate::Daemon;
use crate::grant::Peer;
use crate::served::Hangup;
use anyhow::{Result, bail};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};
use yori_proto::ServerMsg;
use yori_proto::app_bridge::{AppAsk, AppBridgeServerMsg, AppReply};
use yori_proto::browser::{BrowserAsk, BrowserServerMsg};

/// Timeout for ordinary allowlisted App Bridge calls (`layout.*`, `browser.cdp_http`).
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(15);
/// Timeout for `browser.cdp_open`, which waits for interactive user approval in the app.
pub(crate) const CONSENT_TIMEOUT: Duration = Duration::from_secs(65);
/// Maximum concurrent in-flight App Bridge calls across this daemon.
const MAX_PENDING: usize = 64;
/// Rate-limit window for per-caller App Bridge invocations.
const RATE_WINDOW: Duration = Duration::from_secs(10);
/// Calls permitted per caller per window for ordinary commands (`layout.*`, `cdp_open`).
const RATE_GENERAL: u32 = 30;
/// Calls permitted per caller per window for high-frequency DevTools HTTP discovery.
const RATE_CDP_HTTP: u32 = 120;
/// Maximum tracked caller buckets before pruning stale entries.
const MAX_BUCKETS: usize = 256;

pub(crate) type PeerOut = mpsc::Sender<(u16, ServerMsg)>;

/// Structured reason a call could not be dispatched to an Owner app host.
#[derive(Debug)]
pub(crate) enum DispatchError {
    /// No live Owner app host is connected to this daemon.
    NoHost,
    /// Only a pre-`0.2.8` legacy browser host is connected (cannot serve generic bridge calls).
    LegacyHostOnly,
    /// Any other dispatch failure (queue full, too many pending calls, etc.).
    Other(anyhow::Error),
}

impl std::fmt::Display for DispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DispatchError::NoHost => f.write_str("no Yori app is currently connected to this machine"),
            DispatchError::LegacyHostOnly => {
                f.write_str("connected Yori app does not support app-bridge (update Yori to 0.2.8 or later)")
            }
            DispatchError::Other(e) => std::fmt::Display::fmt(e, f),
        }
    }
}

/// Wire mode spoken by a registered Owner app host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostMode {
    /// Generic `app-bridge` host (`0.2.8+`): handles all allowlisted commands and CDP streams.
    Bridge,
    /// Legacy `browser` host (`0.2.7`): handles only `browser.*` control calls and CDP streams.
    LegacyBrowser,
}

/// Host connection identity stored in the registry so trust and hangup are
/// revalidated atomically on every delivery.
#[derive(Clone)]
pub(crate) struct HostConn {
    pub(crate) conn_id: u64,
    pub(crate) out: PeerOut,
    pub(crate) peer: Peer,
    pub(crate) hangup: watch::Receiver<Option<Hangup>>,
}

#[derive(Clone)]
struct HostEntry {
    conn: HostConn,
    mode: HostMode,
}

impl HostEntry {
    fn is_live(&self, daemon: Option<&Daemon>) -> bool {
        !self.conn.out.is_closed()
            && self.conn.hangup.borrow().is_none()
            && daemon.is_none_or(|d| d.still_owns(self.conn.peer))
    }
}

struct PendingCall {
    host_conn: u64,
    caller_conn: u64,
    tx: oneshot::Sender<AppReply>,
}

/// Parameters for one brokered App Bridge call.
pub(crate) struct DispatchCall {
    pub(crate) caller_conn: u64,
    pub(crate) session: u64,
    pub(crate) terminal_id: Option<u64>,
    pub(crate) caller_terminal: String,
    pub(crate) command: String,
    pub(crate) target: String,
    pub(crate) params_json: String,
}

struct RateBucket {
    window_start: Instant,
    count: u32,
}

/// Single host registry and in-flight RPC table shared by `app-bridge` and `browser`.
/// Lock ordering invariant: always acquire `hosts` before `pending`, never the reverse.
#[derive(Default)]
pub(crate) struct AppBridgeBroker {
    daemon: Weak<Daemon>,
    hosts: Mutex<Vec<HostEntry>>,
    pending: Mutex<BTreeMap<u64, PendingCall>>,
    limits: Mutex<BTreeMap<(Option<u64>, bool), RateBucket>>,
    next_call: AtomicU64,
}

/// Construct the paired App Bridge and Browser CDP brokers sharing one host table.
pub(crate) fn brokers(daemon: Weak<Daemon>) -> (Arc<AppBridgeBroker>, Arc<crate::browser::BrowserBroker>) {
    let app_bridge = Arc::new(AppBridgeBroker { daemon, ..Default::default() });
    let browsers = Arc::new(crate::browser::BrowserBroker::new(app_bridge.clone()));
    (app_bridge, browsers)
}

impl AppBridgeBroker {
    /// Check per-caller rate limit. Returns `false` when the caller should receive `Refusal::Busy`.
    pub(crate) fn take_rate(&self, terminal_id: Option<u64>, is_cdp_http: bool, now: Instant) -> bool {
        let mut limits = self.limits.lock().unwrap();
        if limits.len() >= MAX_BUCKETS {
            limits.retain(|_, b| now.saturating_duration_since(b.window_start) < RATE_WINDOW);
        }
        let max = if is_cdp_http { RATE_CDP_HTTP } else { RATE_GENERAL };
        let bucket = limits.entry((terminal_id, is_cdp_http)).or_insert(RateBucket { window_start: now, count: 0 });
        if now.saturating_duration_since(bucket.window_start) >= RATE_WINDOW {
            bucket.window_start = now;
            bucket.count = 0;
        }
        if bucket.count >= max {
            return false;
        }
        bucket.count += 1;
        true
    }

    /// Register or unregister `conn` as an Owner app host.
    /// Returns `true` when `active == false` actually removed a host entry.
    pub(crate) fn set_host(&self, conn: HostConn, mode: HostMode, active: bool) -> bool {
        let conn_id = conn.conn_id;
        let mut hosts = self.hosts.lock().unwrap();
        if !active {
            let removed =
                hosts.iter().any(|h| h.conn.conn_id == conn_id && (mode == HostMode::Bridge || h.mode == mode));
            hosts.retain(|h| {
                h.conn.conn_id != conn_id || (mode == HostMode::LegacyBrowser && h.mode == HostMode::Bridge)
            });
            if removed {
                self.fail_host_pending_locked(conn_id, "connected Yori app host unregistered");
            }
            return removed;
        }
        if mode == HostMode::LegacyBrowser
            && hosts.iter().any(|h| h.conn.conn_id == conn_id && h.mode == HostMode::Bridge)
        {
            return false;
        }
        hosts.retain(|h| h.conn.conn_id != conn_id);
        hosts.push(HostEntry { conn, mode });
        false
    }

    /// Whether `conn_id` is currently a live registered Owner app host.
    pub(crate) fn has_host(&self, conn_id: u64) -> bool {
        let daemon = self.daemon.upgrade();
        let hosts = self.hosts.lock().unwrap();
        hosts.iter().any(|h| h.conn.conn_id == conn_id && h.is_live(daemon.as_deref()))
    }

    /// Drop `conn_id` when its connection closes: fail any pending calls it
    /// hosted, and silently cancel any pending calls it initiated so its
    /// reply waiters wake up and release `conn.out` immediately.
    pub(crate) fn unregister(&self, conn_id: u64) {
        let mut hosts = self.hosts.lock().unwrap();
        hosts.retain(|h| h.conn.conn_id != conn_id);
        self.fail_host_pending_locked(conn_id, "connected Yori app disconnected");
        self.cancel_caller_pending_locked(conn_id);
    }

    /// Complete an in-flight call answered by `conn_id`.
    pub(crate) fn respond(&self, conn_id: u64, call_id: u64, reply: AppReply) -> Result<()> {
        let entry = {
            let mut pending = self.pending.lock().unwrap();
            match pending.get(&call_id) {
                Some(call) if call.host_conn == conn_id => pending.remove(&call_id),
                Some(_) => bail!("app-bridge call {call_id} belongs to another connection"),
                None => None,
            }
        };
        if let Some(call) = entry {
            let _ = call.tx.send(reply);
        }
        Ok(())
    }

    /// Pick the most recently registered live host. When `require_bridge` is true,
    /// legacy `v0.2.7` browser-only hosts are skipped.
    pub(crate) fn pick_host(&self, require_bridge: bool) -> Result<(u64, PeerOut, HostMode), DispatchError> {
        let daemon = self.daemon.upgrade();
        let mut hosts = self.hosts.lock().unwrap();
        pick_from(&mut hosts, daemon.as_deref(), require_bridge)
    }

    /// Dispatch one request-response call to the active Owner app host atomically
    /// with respect to `unregister` and `set_host`.
    pub(crate) fn dispatch(
        &self,
        call: DispatchCall,
    ) -> Result<(u64, u64, oneshot::Receiver<AppReply>), DispatchError> {
        let require_bridge = !call.command.starts_with("browser.");
        let daemon = self.daemon.upgrade();
        let (host_id, host_out, mode, call_id, rx) = {
            let mut hosts = self.hosts.lock().unwrap();
            let (host_id, host_out, mode) = pick_from(&mut hosts, daemon.as_deref(), require_bridge)?;
            let call_id = self.next_call.fetch_add(1, Ordering::Relaxed) + 1;
            let (tx, rx) = oneshot::channel();
            let mut pending = self.pending.lock().unwrap();
            if pending.len() >= MAX_PENDING {
                return Err(DispatchError::Other(anyhow::anyhow!(
                    "too many app-bridge calls in flight, try again shortly"
                )));
            }
            pending.insert(call_id, PendingCall { host_conn: host_id, caller_conn: call.caller_conn, tx });
            (host_id, host_out, mode, call_id, rx)
        };
        let msg = build_ask_msg(mode, call_id, call);
        if host_out.try_send((0, msg)).is_err() {
            self.pending.lock().unwrap().remove(&call_id);
            return Err(DispatchError::Other(anyhow::anyhow!("connected Yori app queue is full or closed")));
        }
        Ok((host_id, call_id, rx))
    }

    /// Cancel an unanswered call (for example after timeout).
    pub(crate) fn cancel(&self, call_id: u64) {
        self.pending.lock().unwrap().remove(&call_id);
    }

    fn fail_host_pending_locked(&self, host_conn: u64, why: &str) {
        let mut pending = self.pending.lock().unwrap();
        let ids: Vec<u64> = pending.iter().filter(|(_, call)| call.host_conn == host_conn).map(|(k, _)| *k).collect();
        for id in ids {
            if let Some(call) = pending.remove(&id) {
                let _ = call.tx.send(AppReply { ok: false, result_json: String::new(), error: why.into() });
            }
        }
    }

    fn cancel_caller_pending_locked(&self, caller_conn: u64) {
        let mut pending = self.pending.lock().unwrap();
        pending.retain(|_, call| call.caller_conn != caller_conn);
    }
}

fn pick_from(
    hosts: &mut Vec<HostEntry>,
    daemon: Option<&Daemon>,
    require_bridge: bool,
) -> Result<(u64, PeerOut, HostMode), DispatchError> {
    hosts.retain(|h| h.is_live(daemon));
    if require_bridge {
        if let Some(h) = hosts.iter().rev().find(|h| h.mode == HostMode::Bridge) {
            return Ok((h.conn.conn_id, h.conn.out.clone(), h.mode));
        }
        if !hosts.is_empty() {
            return Err(DispatchError::LegacyHostOnly);
        }
        return Err(DispatchError::NoHost);
    }
    hosts.last().map(|h| (h.conn.conn_id, h.conn.out.clone(), h.mode)).ok_or(DispatchError::NoHost)
}

fn build_ask_msg(mode: HostMode, call_id: u64, call: DispatchCall) -> ServerMsg {
    match mode {
        HostMode::Bridge => ServerMsg::AppBridge(AppBridgeServerMsg::Ask(AppAsk {
            call_id,
            session: call.session,
            terminal_id: call.terminal_id,
            caller_terminal: call.caller_terminal,
            command: call.command,
            params_json: call.params_json,
        })),
        HostMode::LegacyBrowser => {
            let action = call.command.strip_prefix("browser.").expect("require_bridge excludes LegacyBrowser");
            ServerMsg::Browser(BrowserServerMsg::Ask(BrowserAsk {
                call_id,
                session: call.session,
                caller_terminal: call.caller_terminal,
                action: action.to_string(),
                target: call.target,
                params_json: call.params_json,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_host(conn_id: u64, out: PeerOut) -> HostConn {
        let (_tx, hangup) = watch::channel(None);
        HostConn { conn_id, out, peer: Peer::ThisMachine, hangup }
    }

    #[tokio::test]
    async fn dispatches_bridge_and_falls_back_to_legacy_for_browser() {
        let broker = AppBridgeBroker::default();
        let (legacy_tx, mut legacy_rx) = mpsc::channel(8);
        broker.set_host(test_host(1, legacy_tx), HostMode::LegacyBrowser, true);

        let err = broker
            .dispatch(DispatchCall {
                caller_conn: 10,
                session: 0,
                terminal_id: None,
                caller_terminal: String::new(),
                command: "layout.list".into(),
                target: String::new(),
                params_json: "{}".into(),
            })
            .unwrap_err();
        assert!(matches!(err, DispatchError::LegacyHostOnly), "{err}");

        let (host_id, call_id, rx) = broker
            .dispatch(DispatchCall {
                caller_conn: 10,
                session: 3,
                terminal_id: Some(9),
                caller_terminal: "work/1".into(),
                command: "browser.cdp_open".into(),
                target: "tab-1".into(),
                params_json: "{}".into(),
            })
            .unwrap();
        assert_eq!(host_id, 1);
        let (_, msg) = legacy_rx.recv().await.unwrap();
        assert!(
            matches!(msg, ServerMsg::Browser(BrowserServerMsg::Ask(a)) if a.action == "cdp_open" && a.target == "tab-1")
        );
        broker.respond(1, call_id, AppReply { ok: true, result_json: "{}".into(), error: String::new() }).unwrap();
        assert!(rx.await.unwrap().ok);

        let (bridge_tx, mut bridge_rx) = mpsc::channel(8);
        broker.set_host(test_host(2, bridge_tx.clone()), HostMode::Bridge, true);
        // Legacy unregister on a Bridge host must be a no-op and return false.
        assert!(!broker.set_host(test_host(2, bridge_tx), HostMode::LegacyBrowser, false));
        let (host_id, call_id, rx) = broker
            .dispatch(DispatchCall {
                caller_conn: 11,
                session: 0,
                terminal_id: Some(5),
                caller_terminal: "work/1".into(),
                command: "layout.list".into(),
                target: String::new(),
                params_json: "{}".into(),
            })
            .unwrap();
        assert_eq!(host_id, 2);
        let (_, msg) = bridge_rx.recv().await.unwrap();
        assert!(matches!(
            msg,
            ServerMsg::AppBridge(AppBridgeServerMsg::Ask(a))
                if a.call_id == call_id && a.terminal_id == Some(5) && a.command == "layout.list"
        ));
        // Caller disconnect cancels its pending slot immediately (drops sender).
        broker.unregister(11);
        assert!(rx.await.is_err());
        assert!(broker.has_host(2));
    }

    #[test]
    fn rate_limit_caps_bursts_and_resets_after_window() {
        let broker = AppBridgeBroker::default();
        let start = Instant::now();
        for _ in 0..RATE_GENERAL {
            assert!(broker.take_rate(Some(1), false, start));
        }
        assert!(!broker.take_rate(Some(1), false, start));
        assert!(broker.take_rate(Some(2), false, start));
        assert!(broker.take_rate(Some(1), false, start + RATE_WINDOW));
    }
}
