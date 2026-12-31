//! Generic request-response App Bridge protocol types.

/// Maximum byte length of an `AppCall` command name (e.g. `layout.write`, `browser.cdp_open`).
pub const MAX_APP_BRIDGE_COMMAND: usize = 64;
/// Maximum byte length of an `AppCall` parameter payload (8 MiB, fits max 4 MiB layouts).
pub const MAX_APP_BRIDGE_PARAMS: usize = 8 * 1024 * 1024;
/// Maximum byte length of an `AppReply` result payload (8 MiB).
pub const MAX_APP_BRIDGE_RESULT: usize = 8 * 1024 * 1024;
/// Maximum byte length of an error string (4 KiB).
pub const MAX_APP_BRIDGE_ERROR: usize = 4 * 1024;

/// Whether `command` is a valid namespaced ASCII bridge command (`<namespace>.<action>`).
pub fn is_valid_command(command: &str) -> bool {
    if command.is_empty() || command.len() > MAX_APP_BRIDGE_COMMAND {
        return false;
    }
    let Some((ns, rest)) = command.split_once('.') else {
        return false;
    };
    !ns.is_empty()
        && !rest.is_empty()
        && command.split('.').all(|part| {
            !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        })
}

/// Whether `command` is one of the allowlisted App Bridge commands accepted by
/// the daemon (`layout.*` and `browser.*`).
pub fn is_allowed_command(command: &str) -> bool {
    matches!(
        command,
        "layout.list"
            | "layout.guide"
            | "layout.read"
            | "layout.write"
            | "layout.check"
            | "layout.switch"
            | "browser.cdp_open"
            | "browser.cdp_http"
            | "browser.cdp_status"
    )
}

/// Request from a local Owner CLI/MCP command to an attached Owner desktop app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppCall {
    /// Optional target session id (0 = infer from calling terminal or unscoped).
    pub session: u64,
    /// Namespaced ASCII command name (e.g. `layout.list`, `browser.cdp_open`).
    pub command: String,
    /// JSON parameters object (empty string treated as `{}`).
    pub params_json: String,
}

/// Answer returned to the calling CLI/MCP command (and sent back by the app host).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppReply {
    /// True when the call succeeded.
    pub ok: bool,
    /// JSON result payload when `ok` is true.
    pub result_json: String,
    /// Plain-text refusal or error when `ok` is false.
    pub error: String,
}

/// Request pushed by the daemon to the registered Owner app host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppAsk {
    /// Broker-assigned call id echoed in `AppRespond`.
    pub call_id: u64,
    /// Resolved session id (0 when unscoped).
    pub session: u64,
    /// Calling terminal id supplied only by the daemon.
    pub terminal_id: Option<u64>,
    /// Calling terminal address (e.g. `work/1`), empty if outside a terminal.
    pub caller_terminal: String,
    /// Namespaced command name (validated by the daemon).
    pub command: String,
    /// JSON parameters object.
    pub params_json: String,
}

/// Client-to-daemon App Bridge messages grouped under one `ClientMsg::AppBridge` variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppBridgeClientMsg {
    /// Owner-only: register or unregister this connection as a live app-bridge host.
    Register {
        /// Request id.
        id: u64,
        /// Active flag.
        active: bool,
    },
    /// Call an allowlisted command on an attached Owner app.
    Call {
        /// Request id.
        id: u64,
        /// Call payload.
        call: AppCall,
    },
    /// Owner app host reply to an `AppBridgeServerMsg::Ask`.
    Respond {
        /// Request id.
        id: u64,
        /// Broker-assigned call id.
        call_id: u64,
        /// Reply payload.
        reply: AppReply,
    },
}

impl AppBridgeClientMsg {
    /// Request id of this App Bridge message.
    pub fn id(&self) -> u64 {
        match self {
            AppBridgeClientMsg::Register { id, .. }
            | AppBridgeClientMsg::Call { id, .. }
            | AppBridgeClientMsg::Respond { id, .. } => *id,
        }
    }
}

/// Daemon-to-client App Bridge messages grouped under one `ServerMsg::AppBridge` variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppBridgeServerMsg {
    /// Answer to `AppBridgeClientMsg::Call`.
    Reply {
        /// Request id echoed from `AppCall`.
        id: u64,
        /// Reply payload.
        reply: AppReply,
    },
    /// Pushed by the daemon to the registered Owner app host.
    Ask(AppAsk),
}

impl AppBridgeServerMsg {
    /// Request id echoed by this message, if it answers one.
    pub fn id(&self) -> Option<u64> {
        match self {
            AppBridgeServerMsg::Reply { id, .. } => Some(*id),
            AppBridgeServerMsg::Ask(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_names_require_lowercase_dotted_segments() {
        for ok in ["layout.list", "layout.write", "browser.cdp_open", "browser.cdp-http", "a.b.c"] {
            assert!(is_valid_command(ok), "{ok}");
        }
        for allowed in [
            "layout.list",
            "layout.guide",
            "layout.read",
            "layout.write",
            "layout.check",
            "layout.switch",
            "browser.cdp_open",
            "browser.cdp_http",
            "browser.cdp_status",
        ] {
            assert!(is_allowed_command(allowed), "{allowed}");
        }
        for forbidden in ["layout.slow", "layout.delete", "app.quit", "browser.eval", "input.send"] {
            assert!(!is_allowed_command(forbidden), "{forbidden}");
        }
        for bad in ["", "layout", ".list", "layout.", "layout..list", "Layout.list", "layout.list ", "layout/list"] {
            assert!(!is_valid_command(bad), "{bad:?}");
        }
        assert!(!is_valid_command(&format!("a.{}", "x".repeat(MAX_APP_BRIDGE_COMMAND))));
    }
}
