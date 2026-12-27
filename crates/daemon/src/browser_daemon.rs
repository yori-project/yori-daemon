//! Daemon-level `ClientMsg::Browser(...)` request dispatch, solo-session
//! enforcement, and `cdp_open` response enrichment with the daemon's live
//! loopback CDP URL and Chrome DevTools MCP command (Gate M8g, T8g.3).

use crate::Daemon;
use crate::browser::CALL_TIMEOUT;
use crate::browser_cdp::ListenerSpec;
use crate::conn::Conn;
use anyhow::{Result, bail};
use serde_json::Value;
use yori_proto::ServerMsg;
use yori_proto::browser::{BrowserCall, BrowserClientMsg, BrowserReply, BrowserServerMsg, is_valid_action};

impl Daemon {
    /// Handle a `ClientMsg::Browser(...)` message; streaming frames return `Ok(None)`.
    pub(crate) async fn browser_request(&self, conn: &Conn, msg: BrowserClientMsg) -> Result<Option<ServerMsg>> {
        match msg {
            BrowserClientMsg::HostRegister { id, active } => {
                self.browser_host_register(conn, active)?;
                Ok(Some(ServerMsg::Done { id }))
            }
            BrowserClientMsg::Call { id, call } => {
                let reply = self.browser_call(conn, call).await;
                Ok(Some(ServerMsg::Browser(BrowserServerMsg::Reply { id, reply })))
            }
            BrowserClientMsg::Respond { id, call_id, reply } => {
                self.browser_respond(conn, call_id, reply)?;
                Ok(Some(ServerMsg::Done { id }))
            }
            BrowserClientMsg::CdpConnect { id, session, path } => {
                let cdp_id = self.browser_cdp_connect(conn, session, path)?;
                Ok(Some(ServerMsg::Browser(BrowserServerMsg::CdpConnected { id, cdp_id })))
            }
            BrowserClientMsg::CdpFrame { cdp_id, payload, .. } => {
                self.browsers.forward_cdp_frame(conn.id, cdp_id, payload);
                Ok(None)
            }
            BrowserClientMsg::CdpClose { cdp_id, reason, .. } => {
                self.browsers.close_cdp(conn.id, cdp_id, reason);
                Ok(None)
            }
        }
    }

    fn browser_cdp_connect(&self, conn: &Conn, session: u64, path: String) -> Result<u64> {
        if !conn.grant.owns_machine() {
            bail!("browser CDP access is only available to the machine owner in solo sessions");
        }
        let (sid, caller) = self.resolve_browser_session(conn, session)?;
        self.browsers.open_cdp((conn.id, conn.out.clone()), sid, caller, path)
    }

    pub(crate) fn browser_host_register(&self, conn: &Conn, active: bool) -> Result<()> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can host browser panes");
        }
        self.browsers.set_host(conn.id, conn.out.clone(), active);
        Ok(())
    }

    pub(crate) fn browser_respond(&self, conn: &Conn, call_id: u64, reply: BrowserReply) -> Result<()> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can answer browser calls");
        }
        self.browsers.respond(conn.id, call_id, reply)
    }

    pub(crate) async fn browser_call(&self, conn: &Conn, call: BrowserCall) -> BrowserReply {
        match self.browser_call_checked(conn, call).await {
            Ok(reply) => reply,
            Err(why) => BrowserReply { ok: false, result_json: String::new(), error: why.to_string() },
        }
    }

    async fn browser_call_checked(&self, conn: &Conn, call: BrowserCall) -> Result<BrowserReply> {
        if !conn.grant.owns_machine() {
            bail!("browser agent control is only available to the machine owner in solo sessions");
        }
        if !is_valid_action(&call.action) {
            bail!("unknown browser action {:?}", call.action);
        }
        let (session, caller_terminal) = self.resolve_browser_session(conn, call.session)?;
        if call.action == "cdp_status" {
            let status = self.browsers.status(session);
            return Ok(BrowserReply { ok: true, result_json: status.to_string(), error: String::new() });
        }
        let is_open = call.action == "cdp_open";
        let (host_conn, call_id, rx) = self.browsers.dispatch(session, caller_terminal, call)?;
        let reply = match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => bail!("browser host dropped the request"),
            Err(_) => {
                self.browsers.cancel(call_id);
                bail!("browser action timed out waiting for response or approval")
            }
        };
        if is_open && reply.ok {
            return self.enrich_cdp_open(session, host_conn, reply);
        }
        Ok(reply)
    }

    fn enrich_cdp_open(&self, session: u64, host_conn: u64, reply: BrowserReply) -> Result<BrowserReply> {
        let val: Value = serde_json::from_str(&reply.result_json).unwrap_or(Value::Null);
        let Some(remote_port) = val.get("cdp_port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()) else {
            return Ok(reply);
        };
        let ws_path = val.get("ws_path").and_then(Value::as_str).unwrap_or("").to_string();
        let url = val.get("url").and_then(Value::as_str).unwrap_or("").to_string();
        let spec = ListenerSpec { session, host_conn, remote_port, ws_path, url };
        let mut enriched = self.browsers.ensure_listener(spec)?;
        if let Some(obj) = enriched.as_object_mut() {
            obj.insert("remote_cdp_port".into(), Value::Number(remote_port.into()));
        }
        Ok(BrowserReply { ok: true, result_json: enriched.to_string(), error: String::new() })
    }

    fn resolve_browser_session(&self, conn: &Conn, requested: u64) -> Result<(u64, String)> {
        if let Some(caller_id) = conn.caller.terminal() {
            let term =
                self.terminal_by_id(caller_id).ok_or_else(|| anyhow::anyhow!("calling terminal no longer exists"))?;
            let sid = term.session();
            if requested != 0 && requested != sid {
                bail!("a terminal may only control browser panes in its own session");
            }
            self.check_solo_session(sid)?;
            return Ok((sid, term.address()));
        }
        let sid = if requested != 0 {
            requested
        } else {
            let sessions = self.sessions.lock().unwrap();
            let list: Vec<u64> = sessions.iter().map(|s| s.id).collect();
            match list.as_slice() {
                [only] => *only,
                [] => bail!("no open session on this machine"),
                _ => bail!("specify --session when running outside a Yori terminal with multiple sessions"),
            }
        };
        self.check_solo_session(sid)?;
        Ok((sid, String::new()))
    }

    fn check_solo_session(&self, session_id: u64) -> Result<()> {
        let sessions = self.sessions.lock().unwrap();
        if sessions.get(session_id).is_none() {
            bail!("session #{session_id:016x} not found");
        }
        if sessions.is_shared(session_id) {
            bail!("browser agent control is only allowed in solo sessions, never shared sessions");
        }
        Ok(())
    }
}
