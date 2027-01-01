//! Daemon-level `ClientMsg::AppBridge(...)` request dispatch, Owner and
//! solo-session enforcement, non-blocking reply waits, and `browser.*`
//! loopback CDP enrichment.

use crate::Daemon;
use crate::app_bridge::{CALL_TIMEOUT, CONSENT_TIMEOUT, DispatchCall, DispatchError, HostConn, HostMode};
use crate::browser_cdp::ListenerSpec;
use crate::conn::Conn;
use crate::grant::MadeFrom;
use anyhow::{Result, bail};
use serde_json::Value;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use yori_proto::app_bridge::{AppBridgeClientMsg, AppBridgeServerMsg, AppCall, AppReply, is_allowed_command};
use yori_proto::browser::{BrowserCall, BrowserReply, BrowserServerMsg, MAX_BROWSER_PARAMS, is_valid_action};
use yori_proto::{Refusal, ServerMsg, capability};

/// How an asynchronous bridge call formats its reply on `conn.out`.
#[derive(Clone, Copy)]
pub(crate) enum ReplyWire {
    AppBridge,
    LegacyBrowser,
}

pub(crate) struct PendingWait {
    id: u64,
    wire: ReplyWire,
    call_id: u64,
    host_conn: u64,
    enrich_session: Option<u64>,
    timeout: Duration,
    timeout_msg: &'static str,
}

pub(crate) enum PreparedCall {
    Immediate(AppReply),
    Refuse(Refusal, String),
    Pending(PendingWait, oneshot::Receiver<AppReply>),
}

impl Daemon {
    /// Handle a `ClientMsg::AppBridge(...)` message on channel 0.
    /// `Call` spawns its response waiter so `request_worker` never blocks.
    pub(crate) fn app_bridge_request(&self, conn: &Conn, msg: AppBridgeClientMsg) -> Result<Option<ServerMsg>> {
        match msg {
            AppBridgeClientMsg::Register { id, active } => {
                if let Err(refusal) = self.bridge_owner(conn, true) {
                    return Ok(Some(ServerMsg::Refused { id, refusal }));
                }
                if self.app_bridge.set_host(host_conn(conn), HostMode::Bridge, active) {
                    self.browsers.on_host_gone(conn.id, "connected Yori app host unregistered");
                }
                Ok(Some(ServerMsg::Done { id }))
            }
            AppBridgeClientMsg::Respond { id, call_id, reply } => {
                if let Err(refusal) = self.bridge_owner(conn, true) {
                    return Ok(Some(ServerMsg::Refused { id, refusal }));
                }
                self.app_bridge.respond(conn.id, call_id, reply)?;
                Ok(Some(ServerMsg::Done { id }))
            }
            AppBridgeClientMsg::Call { id, call } => {
                if let Err(refusal) = self.local_bridge_owner(conn, true) {
                    return Ok(Some(ServerMsg::Refused { id, refusal }));
                }
                let is_cdp_http = call.command == "browser.cdp_http";
                if !self.app_bridge.take_rate(conn.caller.terminal(), is_cdp_http, Instant::now()) {
                    return Ok(Some(ServerMsg::Refused { id, refusal: Refusal::Busy }));
                }
                Ok(self.start_app_call(conn, id, call, ReplyWire::AppBridge))
            }
        }
    }

    /// Dispatch a call synchronously and spawn the reply waiter, returning
    /// `Some(immediate)` when answered locally or rejected before dispatch.
    pub(crate) fn start_app_call(&self, conn: &Conn, id: u64, call: AppCall, wire: ReplyWire) -> Option<ServerMsg> {
        let prepared = self.prepare_app_call(conn, call);
        self.start_prepared(conn, id, wire, prepared)
    }

    fn prepare_app_call(&self, conn: &Conn, call: AppCall) -> Result<PreparedCall> {
        if !is_allowed_command(&call.command) {
            bail!("unsupported app-bridge command {:?}", call.command);
        }
        if let Some(action) = call.command.strip_prefix("browser.") {
            return self.prepare_browser_call(
                conn,
                BrowserCall {
                    session: call.session,
                    action: action.to_owned(),
                    target: String::new(),
                    params_json: call.params_json,
                },
            );
        }
        let (session, terminal_id, caller_terminal) = self.resolve_bridge_caller(conn, call.session)?;
        let params_json = if call.params_json.is_empty() { "{}".into() } else { call.params_json };
        let dispatched = self.app_bridge.dispatch(DispatchCall {
            caller_conn: conn.id,
            session,
            terminal_id,
            caller_terminal,
            command: call.command,
            target: String::new(),
            params_json,
        });
        match dispatched {
            Ok((host_conn, call_id, rx)) => Ok(PreparedCall::Pending(
                PendingWait {
                    id: 0,
                    wire: ReplyWire::AppBridge,
                    call_id,
                    host_conn,
                    enrich_session: None,
                    timeout: CALL_TIMEOUT,
                    timeout_msg: "app-bridge call timed out",
                },
                rx,
            )),
            Err(err) => dispatch_err_to_prepared(err),
        }
    }

    /// Unified preparation for `browser.*` calls (both `AppCall` and legacy `BrowserCall`).
    pub(crate) fn prepare_browser_call(&self, conn: &Conn, call: BrowserCall) -> Result<PreparedCall> {
        if !is_valid_action(&call.action) {
            bail!("unknown browser action {:?}", call.action);
        }
        if call.params_json.len() > MAX_BROWSER_PARAMS {
            bail!("browser params exceed {MAX_BROWSER_PARAMS} bytes");
        }
        let (session, caller_terminal) = self.resolve_browser_session(conn, call.session)?;
        if call.action == "cdp_status" {
            let status = self.browsers.status(session);
            return Ok(PreparedCall::Immediate(AppReply {
                ok: true,
                result_json: status.to_string(),
                error: String::new(),
            }));
        }
        let is_open = call.action == "cdp_open";
        let dispatched = self.app_bridge.dispatch(DispatchCall {
            caller_conn: conn.id,
            session,
            terminal_id: conn.caller.terminal(),
            caller_terminal,
            command: format!("browser.{}", call.action),
            target: call.target,
            params_json: call.params_json,
        });
        match dispatched {
            Ok((host_conn, call_id, rx)) => Ok(PreparedCall::Pending(
                PendingWait {
                    id: 0,
                    wire: ReplyWire::AppBridge,
                    call_id,
                    host_conn,
                    enrich_session: is_open.then_some(session),
                    timeout: if is_open { CONSENT_TIMEOUT } else { CALL_TIMEOUT },
                    timeout_msg: "browser action timed out waiting for response or approval",
                },
                rx,
            )),
            Err(err) => dispatch_err_to_prepared(err),
        }
    }

    pub(crate) fn start_prepared(
        &self,
        conn: &Conn,
        id: u64,
        wire: ReplyWire,
        prepared: Result<PreparedCall>,
    ) -> Option<ServerMsg> {
        match prepared {
            Ok(PreparedCall::Immediate(reply)) => Some(wrap_reply(wire, id, reply)),
            Ok(PreparedCall::Refuse(refusal, text)) => Some(match wire {
                ReplyWire::AppBridge => ServerMsg::Refused { id, refusal },
                ReplyWire::LegacyBrowser => {
                    wrap_reply(wire, id, AppReply { ok: false, result_json: String::new(), error: text })
                }
            }),
            Ok(PreparedCall::Pending(mut wait, rx)) => {
                wait.id = id;
                wait.wire = wire;
                let me = self.me.clone();
                let out = conn.out.clone();
                tokio::spawn(async move {
                    if let Some(reply) = wait_for_reply(me, &wait, rx).await {
                        let _ = out.send((0, wrap_reply(wait.wire, wait.id, reply))).await;
                    }
                });
                None
            }
            Err(why) => {
                Some(wrap_reply(wire, id, AppReply { ok: false, result_json: String::new(), error: why.to_string() }))
            }
        }
    }

    fn enrich_cdp_open(&self, session: u64, host_conn: u64, reply: AppReply) -> Result<AppReply> {
        if !self.app_bridge.has_host(host_conn) {
            bail!("connected Yori app disconnected");
        }
        let val: Value = serde_json::from_str(&reply.result_json).unwrap_or(Value::Null);
        let Some(remote_port) = val.get("cdp_port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()) else {
            return Ok(reply);
        };
        let ws_path = val.get("ws_path").and_then(Value::as_str).unwrap_or("").to_string();
        let url = val.get("url").and_then(Value::as_str).unwrap_or("").to_string();
        let spec = ListenerSpec { session, host_conn, remote_port, ws_path, url };
        let mut enriched = self.browsers.ensure_listener(spec)?;
        if !self.app_bridge.has_host(host_conn) {
            self.browsers.on_host_gone(host_conn, "connected Yori app disconnected");
            bail!("connected Yori app disconnected");
        }
        if let Some(obj) = enriched.as_object_mut() {
            obj.insert("remote_cdp_port".into(), Value::Number(remote_port.into()));
        }
        Ok(AppReply { ok: true, result_json: enriched.to_string(), error: String::new() })
    }

    fn resolve_bridge_caller(&self, conn: &Conn, requested: u64) -> Result<(u64, Option<u64>, String)> {
        if let MadeFrom::Terminal(maybe_id) = conn.caller {
            let caller_id = maybe_id.ok_or_else(|| anyhow::anyhow!("calling terminal is unknown or has ended"))?;
            let term =
                self.terminal_by_id(caller_id).ok_or_else(|| anyhow::anyhow!("calling terminal no longer exists"))?;
            let sid = term.session();
            if requested != 0 && requested != sid {
                bail!("a terminal may only call app-bridge for its own session");
            }
            self.check_solo_session(sid)?;
            return Ok((sid, Some(caller_id), term.address()));
        }
        if requested != 0 {
            self.check_solo_session(requested)?;
        }
        Ok((requested, None, String::new()))
    }

    pub(crate) fn local_bridge_owner(&self, conn: &Conn, require_cap: bool) -> Result<(), Refusal> {
        if conn.peer.is_network() {
            return Err(Refusal::NotAllowed);
        }
        self.bridge_owner(conn, require_cap)
    }

    pub(crate) fn bridge_owner(&self, conn: &Conn, require_cap: bool) -> Result<(), Refusal> {
        if !conn.grant.owns_machine()
            || (require_cap && !conn.listed(capability::APP_BRIDGE))
            || conn.hangup.borrow().is_some()
            || !self.still_owns(conn.peer)
        {
            return Err(Refusal::NotAllowed);
        }
        if let MadeFrom::Terminal(id) = conn.caller
            && !id.and_then(|id| self.terminal_by_id(id)).is_some_and(|t| t.is_running())
        {
            return Err(Refusal::Ended);
        }
        Ok(())
    }
}

pub(crate) fn host_conn(conn: &Conn) -> HostConn {
    HostConn { conn_id: conn.id, out: conn.out.clone(), peer: conn.peer, hangup: conn.hangup.subscribe() }
}

fn dispatch_err_to_prepared(err: DispatchError) -> Result<PreparedCall> {
    match err {
        DispatchError::NoHost => Ok(PreparedCall::Refuse(Refusal::Unreachable, err.to_string())),
        DispatchError::LegacyHostOnly => Ok(PreparedCall::Refuse(Refusal::NotFound, err.to_string())),
        DispatchError::Other(e) => Err(e),
    }
}

async fn wait_for_reply(
    me: std::sync::Weak<Daemon>,
    wait: &PendingWait,
    rx: oneshot::Receiver<AppReply>,
) -> Option<AppReply> {
    let reply = match tokio::time::timeout(wait.timeout, rx).await {
        Ok(Ok(reply)) => reply,
        // `unregister(caller_conn)` drops `tx` when the caller disconnects; exit
        // immediately so our cloned `conn.out` sender drops without stalling writer teardown.
        Ok(Err(_)) => return None,
        Err(_) => {
            if let Some(d) = me.upgrade() {
                d.app_bridge.cancel(wait.call_id);
            }
            AppReply { ok: false, result_json: String::new(), error: wait.timeout_msg.into() }
        }
    };
    if let Some(session) = wait.enrich_session
        && reply.ok
        && let Some(d) = me.upgrade()
    {
        return Some(match d.enrich_cdp_open(session, wait.host_conn, reply) {
            Ok(enriched) => enriched,
            Err(why) => AppReply { ok: false, result_json: String::new(), error: why.to_string() },
        });
    }
    Some(reply)
}

fn wrap_reply(wire: ReplyWire, id: u64, reply: AppReply) -> ServerMsg {
    match wire {
        ReplyWire::AppBridge => ServerMsg::AppBridge(AppBridgeServerMsg::Reply { id, reply }),
        ReplyWire::LegacyBrowser => ServerMsg::Browser(BrowserServerMsg::Reply {
            id,
            reply: BrowserReply { ok: reply.ok, result_json: reply.result_json, error: reply.error },
        }),
    }
}
