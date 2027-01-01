//! Generic request-response App Bridge messages in major 1 (`app_bridge.proto`).

use super::areas::{Area, Taken};
use crate::app_bridge::{
    AppAsk, AppBridgeClientMsg, AppBridgeServerMsg, AppCall, AppReply, MAX_APP_BRIDGE_ERROR, MAX_APP_BRIDGE_PARAMS,
    MAX_APP_BRIDGE_RESULT, is_valid_command,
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
    carries: super::areas::Carries { requests: &["AppBridge"], to_clients: &["AppBridge"] },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::AppBridgeRegister(r) => {
            Taken::Mine(Ok(ClientMsg::AppBridge(AppBridgeClientMsg::Register { id, active: r.active })))
        }
        ToDaemon::AppCall(c) => Taken::Mine(read_call(id, c)),
        ToDaemon::AppRespond(r) => Taken::Mine(read_respond(id, r)),
        other => Taken::Not(other),
    }
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    let ClientMsg::AppBridge(b) = msg else { return None };
    Some(match b {
        AppBridgeClientMsg::Register { active, .. } => {
            ToDaemon::AppBridgeRegister(wire::AppBridgeRegister { active: *active })
        }
        AppBridgeClientMsg::Call { call, .. } => ToDaemon::AppCall(wire::AppCall {
            session: call.session,
            command: call.command.clone(),
            params_json: call.params_json.clone(),
        }),
        AppBridgeClientMsg::Respond { call_id, reply, .. } => ToDaemon::AppRespond(wire::AppRespond {
            call_id: *call_id,
            ok: reply.ok,
            result_json: reply.result_json.clone(),
            error: reply.error.clone(),
        }),
    })
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    match case {
        FromDaemon::AppReply(r) => Taken::Mine(read_reply(id, r)),
        FromDaemon::AppAsk(a) => Taken::Mine(read_ask(a)),
        other => Taken::Not(other),
    }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    let ServerMsg::AppBridge(b) = msg else { return None };
    Some(match b {
        AppBridgeServerMsg::Reply { reply, .. } => FromDaemon::AppReply(wire::AppReply {
            ok: reply.ok,
            result_json: reply.result_json.clone(),
            error: reply.error.clone(),
        }),
        AppBridgeServerMsg::Ask(a) => FromDaemon::AppAsk(wire::AppAsk {
            call_id: a.call_id,
            session: a.session,
            terminal_id: a.terminal_id,
            caller_terminal: a.caller_terminal.clone(),
            command: a.command.clone(),
            params_json: a.params_json.clone(),
        }),
    })
}

fn read_call(id: u64, c: wire::AppCall) -> Result<ClientMsg> {
    check_command(&c.command)?;
    check_params(&c.params_json)?;
    Ok(ClientMsg::AppBridge(AppBridgeClientMsg::Call {
        id,
        call: AppCall { session: c.session, command: c.command, params_json: c.params_json },
    }))
}

fn read_respond(id: u64, r: wire::AppRespond) -> Result<ClientMsg> {
    check_reply_bounds(&r.result_json, &r.error)?;
    Ok(ClientMsg::AppBridge(AppBridgeClientMsg::Respond {
        id,
        call_id: r.call_id,
        reply: AppReply { ok: r.ok, result_json: r.result_json, error: r.error },
    }))
}

fn read_reply(id: u64, r: wire::AppReply) -> Result<ServerMsg> {
    check_reply_bounds(&r.result_json, &r.error)?;
    Ok(ServerMsg::AppBridge(AppBridgeServerMsg::Reply {
        id,
        reply: AppReply { ok: r.ok, result_json: r.result_json, error: r.error },
    }))
}

fn read_ask(a: wire::AppAsk) -> Result<ServerMsg> {
    check_command(&a.command)?;
    check_params(&a.params_json)?;
    Ok(ServerMsg::AppBridge(AppBridgeServerMsg::Ask(AppAsk {
        call_id: a.call_id,
        session: a.session,
        terminal_id: a.terminal_id,
        caller_terminal: a.caller_terminal,
        command: a.command,
        params_json: a.params_json,
    })))
}

fn check_command(command: &str) -> Result<()> {
    if !is_valid_command(command) {
        bail!("invalid app-bridge command {command:?}");
    }
    Ok(())
}

fn check_params(params_json: &str) -> Result<()> {
    if params_json.len() > MAX_APP_BRIDGE_PARAMS {
        bail!("app-bridge params exceed {MAX_APP_BRIDGE_PARAMS} bytes");
    }
    Ok(())
}

fn check_reply_bounds(result_json: &str, error: &str) -> Result<()> {
    if result_json.len() > MAX_APP_BRIDGE_RESULT {
        bail!("app-bridge result exceeds {MAX_APP_BRIDGE_RESULT} bytes");
    }
    if error.len() > MAX_APP_BRIDGE_ERROR {
        bail!("app-bridge error exceeds {MAX_APP_BRIDGE_ERROR} bytes");
    }
    Ok(())
}
