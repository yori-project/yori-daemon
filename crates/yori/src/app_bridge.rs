//! Shared generic App Bridge client for `yori` CLI and MCP commands.
//!
//! Routes commands through the local daemon's `app-bridge` to whichever Owner
//! desktop app (local, remote Mac/Linux/Windows, or Yori Dev) is attached.

use crate::attach;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::time::Duration;
use yori_client::{AppCall, AppReply, BrowserCall, Client, Dials, Error};

/// Bound the initial local daemon probe so a wedged or silent `daemon.sock`
/// never stalls local layout fallback indefinitely.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// How a CLI or MCP command reaches the daemon's App Bridge.
#[derive(Clone, Copy)]
pub(crate) enum Via<'a> {
    /// Reuse an already-connected, caller-verified client (MCP, `yori browser`).
    Client(&'a Client),
    /// Connect once to an existing local daemon without starting one (CLI).
    Dials(&'a Dials),
}

/// Outcome of attempting an `app-bridge` call.
pub(crate) enum BridgeOutcome {
    /// The daemon or attached `app-bridge` host produced a definitive JSON reply.
    Answered(Value),
    /// Bridge unavailable (no daemon, older daemon, no app connected, or only a
    /// `0.2.7` legacy app connected). Callers may fall back to legacy local
    /// paths and surface `legacy_error` if none answers.
    Fallback(Option<String>),
}

/// Call `browser.<action>` through the generic `app-bridge` when supported,
/// falling back to legacy `BrowserCall` on pre-`0.2.8` daemons.
pub(crate) async fn browser_call(client: &Client, session: u64, action: &str, params: &Value) -> Result<AppReply> {
    if client.supports_app_bridge() {
        let call = AppCall { session, command: format!("browser.{action}"), params_json: params.to_string() };
        return Ok(client.app_call(call).await?);
    }
    let legacy = BrowserCall { session, action: action.into(), target: String::new(), params_json: params.to_string() };
    let reply = client.browser_call(legacy).await?;
    Ok(AppReply { ok: reply.ok, result_json: reply.result_json, error: reply.error })
}

/// Try calling `command` via the daemon's `app-bridge`.
pub(crate) async fn try_call(via: Via<'_>, command: &str, params: &Value) -> Result<BridgeOutcome> {
    let owned;
    let client = match via {
        Via::Client(c) => c,
        Via::Dials(dials) => {
            let Ok(options) = attach::options(dials) else { return Ok(BridgeOutcome::Fallback(None)) };
            match tokio::time::timeout(PROBE_TIMEOUT, Client::connect_once(options)).await {
                Ok(Ok(c)) => {
                    owned = c;
                    &owned
                }
                Ok(Err(
                    Error::NoDaemon(_)
                    | Error::NoAnswer(_)
                    | Error::NoLocalDaemon
                    | Error::NotInstalled
                    | Error::Disconnected,
                ))
                | Err(_) => return Ok(BridgeOutcome::Fallback(None)),
                Ok(Err(e)) => return Err(e.into()),
            }
        }
    };
    if !client.supports_app_bridge() {
        return Ok(BridgeOutcome::Fallback(None));
    }
    let call = AppCall { session: 0, command: command.into(), params_json: params.to_string() };
    match client.app_call(call).await {
        Ok(reply) => Ok(BridgeOutcome::Answered(reply_to_json(reply)?)),
        Err(Error::NoAnswer(_)) => Ok(BridgeOutcome::Fallback(None)),
        Err(Error::Unsupported(why)) => Ok(BridgeOutcome::Fallback(Some(why))),
        Err(e) => Err(e.into()),
    }
}

/// Convert a wire [`AppReply`] into the JSON reply shape used by CLI and MCP,
/// rejecting malformed `ok: true` payloads and preserving diagnostics on error.
pub(crate) fn reply_to_json(reply: AppReply) -> Result<Value> {
    if reply.ok {
        let mut value: Value = serde_json::from_str(&reply.result_json)
            .map_err(|e| anyhow::anyhow!("malformed JSON in Yori app reply: {e}"))?;
        let Some(obj) = value.as_object_mut() else {
            bail!("expected JSON object in Yori app reply");
        };
        if obj.get("ok") == Some(&Value::Bool(false)) {
            bail!("inconsistent ok=false inside successful Yori app reply");
        }
        obj.entry("ok").or_insert(Value::Bool(true));
        return Ok(value);
    }
    let mut value = match serde_json::from_str::<Value>(&reply.result_json).ok() {
        Some(Value::Object(map)) => Value::Object(map),
        _ => json!({}),
    };
    if let Some(obj) = value.as_object_mut() {
        obj.insert("ok".into(), Value::Bool(false));
        obj.insert("error".into(), Value::String(reply.error));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_diagnostics_and_rejects_malformed_ok_replies() {
        let reply = AppReply {
            ok: false,
            result_json: r#"{"path":"root.id","line":2,"column":10,"notices":["n1"]}"#.into(),
            error: "duplicate id".into(),
        };
        let value = reply_to_json(reply).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"], "duplicate id");
        assert_eq!(value["path"], "root.id");
        assert_eq!(value["line"], 2);
        assert_eq!(value["notices"], json!(["n1"]));

        for bad in ["", "not json", "[]", "true", r#"{"ok":false}"#] {
            let res = reply_to_json(AppReply { ok: true, result_json: bad.into(), error: String::new() });
            assert!(res.is_err(), "expected error for {bad:?}");
        }
    }
}
