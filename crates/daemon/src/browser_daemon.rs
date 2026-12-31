//! Daemon-level `ClientMsg::Browser(...)` request dispatch: delegates host
//! registration and control RPCs to the unified `app-bridge` broker (with full
//! local/owner/solo-session checks) and routes streaming CDP frames to [`BrowserBroker`].

use crate::Daemon;
use crate::app_bridge::HostMode;
use crate::app_bridge_daemon::{ReplyWire, host_conn};
use crate::conn::Conn;
use crate::grant::MadeFrom;
use anyhow::{Result, bail};
use std::time::Instant;
use yori_proto::ServerMsg;
use yori_proto::app_bridge::AppReply;
use yori_proto::browser::{BrowserCall, BrowserClientMsg, BrowserReply, BrowserServerMsg};

impl Daemon {
    /// Handle a `ClientMsg::Browser(...)` message; async calls and streaming frames return `Ok(None)`.
    pub(crate) fn browser_request(&self, conn: &Conn, msg: BrowserClientMsg) -> Result<Option<ServerMsg>> {
        match msg {
            BrowserClientMsg::HostRegister { id, active } => {
                self.browser_host_register(conn, active)?;
                Ok(Some(ServerMsg::Done { id }))
            }
            BrowserClientMsg::Call { id, call } => Ok(self.browser_call_request(conn, id, call)),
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

    fn browser_call_request(&self, conn: &Conn, id: u64, call: BrowserCall) -> Option<ServerMsg> {
        if self.local_bridge_owner(conn, false).is_err() {
            return Some(legacy_error_reply(
                id,
                "browser agent control is only available to a local machine owner in solo sessions",
            ));
        }
        if !self.app_bridge.take_rate(conn.caller.terminal(), call.action == "cdp_http", Instant::now()) {
            return Some(legacy_error_reply(id, "too many browser requests, try again shortly"));
        }
        let prepared = self.prepare_browser_call(conn, call);
        self.start_prepared(conn, id, ReplyWire::LegacyBrowser, prepared)
    }

    fn browser_cdp_connect(&self, conn: &Conn, session: u64, path: String) -> Result<u64> {
        if self.local_bridge_owner(conn, false).is_err() {
            bail!("browser CDP access is only available to a local machine owner in solo sessions");
        }
        let (sid, caller) = self.resolve_browser_session(conn, session)?;
        self.browsers.open_cdp((conn.id, conn.out.clone()), sid, caller, path)
    }

    pub(crate) fn browser_host_register(&self, conn: &Conn, active: bool) -> Result<()> {
        if self.bridge_owner(conn, false).is_err() {
            bail!("only an owner of this machine can host browser panes");
        }
        if self.app_bridge.set_host(host_conn(conn), HostMode::LegacyBrowser, active) {
            self.browsers.on_host_gone(conn.id, "browser host unregistered");
        }
        Ok(())
    }

    pub(crate) fn browser_respond(&self, conn: &Conn, call_id: u64, reply: BrowserReply) -> Result<()> {
        if self.bridge_owner(conn, false).is_err() {
            bail!("only an owner of this machine can answer browser calls");
        }
        self.app_bridge.respond(
            conn.id,
            call_id,
            AppReply { ok: reply.ok, result_json: reply.result_json, error: reply.error },
        )
    }

    pub(crate) fn resolve_browser_session(&self, conn: &Conn, requested: u64) -> Result<(u64, String)> {
        if let MadeFrom::Terminal(maybe_id) = conn.caller {
            return self.resolve_terminal_browser_session(maybe_id, requested);
        }
        let sid = if requested != 0 { requested } else { self.only_session_id()? };
        self.check_solo_session(sid)?;
        Ok((sid, String::new()))
    }

    fn resolve_terminal_browser_session(&self, maybe_id: Option<u64>, requested: u64) -> Result<(u64, String)> {
        let caller_id = maybe_id.ok_or_else(|| anyhow::anyhow!("calling terminal is unknown or has ended"))?;
        let term =
            self.terminal_by_id(caller_id).ok_or_else(|| anyhow::anyhow!("calling terminal no longer exists"))?;
        let sid = term.session();
        if requested != 0 && requested != sid {
            bail!("a terminal may only control browser panes in its own session");
        }
        self.check_solo_session(sid)?;
        Ok((sid, term.address()))
    }

    fn only_session_id(&self) -> Result<u64> {
        let sessions = self.sessions.lock().unwrap();
        let list: Vec<u64> = sessions.iter().map(|s| s.id).collect();
        match list.as_slice() {
            [only] => Ok(*only),
            [] => bail!("no open session on this machine"),
            _ => bail!("specify --session when running outside a Yori terminal with multiple sessions"),
        }
    }

    pub(crate) fn check_solo_session(&self, session_id: u64) -> Result<()> {
        let sessions = self.sessions.lock().unwrap();
        if sessions.get(session_id).is_none() {
            bail!("session #{session_id:016x} not found");
        }
        if sessions.is_shared(session_id) {
            bail!("this action is only allowed in solo sessions, never shared sessions");
        }
        Ok(())
    }
}

fn legacy_error_reply(id: u64, error: &str) -> ServerMsg {
    ServerMsg::Browser(BrowserServerMsg::Reply {
        id,
        reply: BrowserReply { ok: false, result_json: String::new(), error: error.into() },
    })
}
