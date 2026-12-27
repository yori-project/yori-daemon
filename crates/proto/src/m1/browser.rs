//! Browser agent control & CDP tunnel messages in major 1 (`browser.proto`).

use super::areas::{Area, Taken};
use crate::browser::{
    BrowserAsk, BrowserCall, BrowserCdpOpen, BrowserClientMsg, BrowserReply, BrowserServerMsg, MAX_BROWSER_CDP_FRAME,
    MAX_BROWSER_CDP_PATH, MAX_BROWSER_ERROR, MAX_BROWSER_PARAMS, MAX_BROWSER_RESULT, is_valid_action,
};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::{Result, bail};
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries { requests: &["Browser"], to_clients: &["Browser"] },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::BrowserHostRegister(r) => {
            Taken::Mine(Ok(ClientMsg::Browser(BrowserClientMsg::HostRegister { id, active: r.active })))
        }
        ToDaemon::BrowserCall(c) => Taken::Mine(read_call(id, c)),
        ToDaemon::BrowserRespond(r) => Taken::Mine(read_respond(id, r)),
        ToDaemon::BrowserCdpConnect(c) => Taken::Mine(read_cdp_connect(id, c)),
        ToDaemon::BrowserCdpFrame(f) => Taken::Mine(read_client_cdp_frame(id, f)),
        ToDaemon::BrowserCdpClose(c) => Taken::Mine(read_client_cdp_close(id, c)),
        other => Taken::Not(other),
    }
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    let ClientMsg::Browser(b) = msg else { return None };
    Some(match b {
        BrowserClientMsg::HostRegister { active, .. } => {
            ToDaemon::BrowserHostRegister(wire::BrowserHostRegister { active: *active })
        }
        BrowserClientMsg::Call { call, .. } => ToDaemon::BrowserCall(wire::BrowserCall {
            session: call.session,
            action: call.action.clone(),
            target: call.target.clone(),
            params_json: call.params_json.clone(),
        }),
        BrowserClientMsg::Respond { call_id, reply, .. } => ToDaemon::BrowserRespond(wire::BrowserRespond {
            call_id: *call_id,
            ok: reply.ok,
            result_json: reply.result_json.clone(),
            error: reply.error.clone(),
        }),
        BrowserClientMsg::CdpConnect { session, path, .. } => {
            ToDaemon::BrowserCdpConnect(wire::BrowserCdpConnect { session: *session, path: path.clone() })
        }
        BrowserClientMsg::CdpFrame { cdp_id, payload, .. } => {
            ToDaemon::BrowserCdpFrame(wire::BrowserCdpFrame { cdp_id: *cdp_id, payload: payload.clone() })
        }
        BrowserClientMsg::CdpClose { cdp_id, reason, .. } => {
            ToDaemon::BrowserCdpClose(wire::BrowserCdpClose { cdp_id: *cdp_id, reason: reason.clone() })
        }
    })
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    match case {
        FromDaemon::BrowserReply(r) => Taken::Mine(read_reply(id, r)),
        FromDaemon::BrowserAsk(a) => Taken::Mine(read_ask(a)),
        FromDaemon::BrowserCdpConnected(c) => {
            Taken::Mine(Ok(ServerMsg::Browser(BrowserServerMsg::CdpConnected { id, cdp_id: c.cdp_id })))
        }
        FromDaemon::BrowserCdpOpen(o) => Taken::Mine(read_cdp_open(o)),
        FromDaemon::BrowserCdpFrame(f) => Taken::Mine(read_server_cdp_frame(f)),
        FromDaemon::BrowserCdpClose(c) => Taken::Mine(read_server_cdp_close(c)),
        other => Taken::Not(other),
    }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    let ServerMsg::Browser(b) = msg else { return None };
    Some(match b {
        BrowserServerMsg::Reply { reply, .. } => FromDaemon::BrowserReply(wire::BrowserReply {
            ok: reply.ok,
            result_json: reply.result_json.clone(),
            error: reply.error.clone(),
        }),
        BrowserServerMsg::Ask(a) => FromDaemon::BrowserAsk(wire::BrowserAsk {
            call_id: a.call_id,
            session: a.session,
            caller_terminal: a.caller_terminal.clone(),
            action: a.action.clone(),
            target: a.target.clone(),
            params_json: a.params_json.clone(),
        }),
        BrowserServerMsg::CdpConnected { cdp_id, .. } => {
            FromDaemon::BrowserCdpConnected(wire::BrowserCdpConnected { cdp_id: *cdp_id })
        }
        BrowserServerMsg::CdpOpen(o) => FromDaemon::BrowserCdpOpen(wire::BrowserCdpOpen {
            cdp_id: o.cdp_id,
            session: o.session,
            caller_terminal: o.caller_terminal.clone(),
            path: o.path.clone(),
        }),
        BrowserServerMsg::CdpFrame { cdp_id, payload } => {
            FromDaemon::BrowserCdpFrame(wire::BrowserCdpFrame { cdp_id: *cdp_id, payload: payload.clone() })
        }
        BrowserServerMsg::CdpClose { cdp_id, reason } => {
            FromDaemon::BrowserCdpClose(wire::BrowserCdpClose { cdp_id: *cdp_id, reason: reason.clone() })
        }
    })
}

fn read_call(id: u64, c: wire::BrowserCall) -> Result<ClientMsg> {
    if !is_valid_action(&c.action) {
        bail!("unknown browser action {:?}", c.action);
    }
    if c.params_json.len() > MAX_BROWSER_PARAMS {
        bail!("browser params exceed {MAX_BROWSER_PARAMS} bytes");
    }
    if c.target.len() > 64 {
        bail!("browser target id too long");
    }
    Ok(ClientMsg::Browser(BrowserClientMsg::Call {
        id,
        call: BrowserCall { session: c.session, action: c.action, target: c.target, params_json: c.params_json },
    }))
}

fn read_respond(id: u64, r: wire::BrowserRespond) -> Result<ClientMsg> {
    check_reply_bounds(&r.result_json, &r.error)?;
    Ok(ClientMsg::Browser(BrowserClientMsg::Respond {
        id,
        call_id: r.call_id,
        reply: BrowserReply { ok: r.ok, result_json: r.result_json, error: r.error },
    }))
}

fn read_cdp_connect(id: u64, c: wire::BrowserCdpConnect) -> Result<ClientMsg> {
    check_cdp_path(&c.path)?;
    Ok(ClientMsg::Browser(BrowserClientMsg::CdpConnect { id, session: c.session, path: c.path }))
}

fn read_client_cdp_frame(id: u64, f: wire::BrowserCdpFrame) -> Result<ClientMsg> {
    if f.payload.len() > MAX_BROWSER_CDP_FRAME {
        bail!("CDP frame exceeds {MAX_BROWSER_CDP_FRAME} bytes");
    }
    Ok(ClientMsg::Browser(BrowserClientMsg::CdpFrame { id, cdp_id: f.cdp_id, payload: f.payload }))
}

fn read_client_cdp_close(id: u64, c: wire::BrowserCdpClose) -> Result<ClientMsg> {
    if c.reason.len() > MAX_BROWSER_ERROR {
        bail!("CDP close reason exceeds {MAX_BROWSER_ERROR} bytes");
    }
    Ok(ClientMsg::Browser(BrowserClientMsg::CdpClose { id, cdp_id: c.cdp_id, reason: c.reason }))
}

fn read_reply(id: u64, r: wire::BrowserReply) -> Result<ServerMsg> {
    check_reply_bounds(&r.result_json, &r.error)?;
    Ok(ServerMsg::Browser(BrowserServerMsg::Reply {
        id,
        reply: BrowserReply { ok: r.ok, result_json: r.result_json, error: r.error },
    }))
}

fn read_ask(a: wire::BrowserAsk) -> Result<ServerMsg> {
    if !is_valid_action(&a.action) {
        bail!("unknown browser action {:?}", a.action);
    }
    if a.params_json.len() > MAX_BROWSER_PARAMS {
        bail!("browser params exceed {MAX_BROWSER_PARAMS} bytes");
    }
    Ok(ServerMsg::Browser(BrowserServerMsg::Ask(BrowserAsk {
        call_id: a.call_id,
        session: a.session,
        caller_terminal: a.caller_terminal,
        action: a.action,
        target: a.target,
        params_json: a.params_json,
    })))
}

fn read_cdp_open(o: wire::BrowserCdpOpen) -> Result<ServerMsg> {
    check_cdp_path(&o.path)?;
    Ok(ServerMsg::Browser(BrowserServerMsg::CdpOpen(BrowserCdpOpen {
        cdp_id: o.cdp_id,
        session: o.session,
        caller_terminal: o.caller_terminal,
        path: o.path,
    })))
}

fn read_server_cdp_frame(f: wire::BrowserCdpFrame) -> Result<ServerMsg> {
    if f.payload.len() > MAX_BROWSER_CDP_FRAME {
        bail!("CDP frame exceeds {MAX_BROWSER_CDP_FRAME} bytes");
    }
    Ok(ServerMsg::Browser(BrowserServerMsg::CdpFrame { cdp_id: f.cdp_id, payload: f.payload }))
}

fn read_server_cdp_close(c: wire::BrowserCdpClose) -> Result<ServerMsg> {
    if c.reason.len() > MAX_BROWSER_ERROR {
        bail!("CDP close reason exceeds {MAX_BROWSER_ERROR} bytes");
    }
    Ok(ServerMsg::Browser(BrowserServerMsg::CdpClose { cdp_id: c.cdp_id, reason: c.reason }))
}

fn check_cdp_path(path: &str) -> Result<()> {
    if path.is_empty() || path.len() > MAX_BROWSER_CDP_PATH || !path.starts_with("/devtools/") {
        bail!("invalid CDP path {path:?}");
    }
    Ok(())
}

fn check_reply_bounds(result_json: &str, error: &str) -> Result<()> {
    if result_json.len() > MAX_BROWSER_RESULT {
        bail!("browser result exceeds {MAX_BROWSER_RESULT} bytes");
    }
    if error.len() > MAX_BROWSER_ERROR {
        bail!("browser error exceeds {MAX_BROWSER_ERROR} bytes");
    }
    Ok(())
}
