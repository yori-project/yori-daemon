//! Cross-machine Browser Agent & isolated CDP tunnel protocol types (Gate M8g, T8g.3).

/// Maximum byte length of a `BrowserCall` parameter payload (64 KiB).
pub const MAX_BROWSER_PARAMS: usize = 64 * 1024;
/// Maximum byte length of a `BrowserReply` result payload (8 MiB).
pub const MAX_BROWSER_RESULT: usize = 8 * 1024 * 1024;
/// Maximum byte length of one streamed CDP JSON frame (12 MiB, fits within 16 MiB `MAX_FRAME`).
pub const MAX_BROWSER_CDP_FRAME: usize = 12 * 1024 * 1024;
/// Maximum byte length of a CDP WebSocket path (`/devtools/...`).
pub const MAX_BROWSER_CDP_PATH: usize = 512;
/// Maximum byte length of an error or close reason string (4 KiB).
pub const MAX_BROWSER_ERROR: usize = 4 * 1024;

/// Allowed control actions carried by `BrowserCall`.
pub const BROWSER_ACTIONS: &[&str] = &["cdp_open", "cdp_http", "cdp_status"];

/// Whether `action` is in the fixed control allowlist.
pub fn is_valid_action(action: &str) -> bool {
    BROWSER_ACTIONS.contains(&action)
}

/// Control request from `yori browser cdp` to open consent or fetch DevTools `/json/*`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCall {
    /// Target session id (0 = infer from calling terminal).
    pub session: u64,
    /// Action name (`cdp_open` or `cdp_http`).
    pub action: String,
    /// Optional target id.
    pub target: String,
    /// JSON parameters object (empty string treated as `{}`).
    pub params_json: String,
}

/// Result returned to `yori browser cdp` (and sent back by the browser host).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserReply {
    /// True when the call succeeded.
    pub ok: bool,
    /// JSON result payload when `ok` is true.
    pub result_json: String,
    /// Human-readable error or refusal when `ok` is false.
    pub error: String,
}

/// Control request forwarded by the daemon to a registered Owner browser host (`yori-app`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserAsk {
    /// Broker-assigned call id echoed in `BrowserRespond`.
    pub call_id: u64,
    /// Solo session id on this machine.
    pub session: u64,
    /// Calling terminal address (e.g. `work/1`), empty if outside a terminal.
    pub caller_terminal: String,
    /// Action name (validated by daemon).
    pub action: String,
    /// Optional target id.
    pub target: String,
    /// JSON parameters object.
    pub params_json: String,
}

/// Streaming CDP tunnel open notification forwarded to the Owner browser host (`yori-app`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCdpOpen {
    /// Broker-assigned stream id.
    pub cdp_id: u64,
    /// Solo session id on this machine.
    pub session: u64,
    /// Calling terminal address (e.g. `work/1`), empty if outside a terminal.
    pub caller_terminal: String,
    /// DevTools WebSocket path (`/devtools/...`).
    pub path: String,
}

/// Client-to-daemon browser messages grouped under one `ClientMsg::Browser` variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserClientMsg {
    /// Owner-only: register or unregister as a live embedded browser host.
    HostRegister {
        /// Request id.
        id: u64,
        /// Active flag.
        active: bool,
    },
    /// Run a control call (`cdp_open` / `cdp_http`) on an attached Owner app.
    Call {
        /// Request id.
        id: u64,
        /// Call payload.
        call: BrowserCall,
    },
    /// Owner browser host reply to a `BrowserServerMsg::Ask`.
    Respond {
        /// Request id.
        id: u64,
        /// Broker-assigned call id.
        call_id: u64,
        /// Reply payload.
        reply: BrowserReply,
    },
    /// Open a streaming CDP WebSocket tunnel to the Owner app's isolated Agent helper.
    CdpConnect {
        /// Request id.
        id: u64,
        /// Target session id (0 = infer from calling terminal).
        session: u64,
        /// DevTools WebSocket path (`/devtools/...`).
        path: String,
    },
    /// Stream one CDP JSON text frame on `cdp_id` (either direction; fire-and-forget).
    CdpFrame {
        /// Request id (0 for streaming).
        id: u64,
        /// Tunnel id.
        cdp_id: u64,
        /// UTF-8 CDP JSON frame.
        payload: String,
    },
    /// Tear down `cdp_id` (either direction; fire-and-forget).
    CdpClose {
        /// Request id (0 for streaming).
        id: u64,
        /// Tunnel id.
        cdp_id: u64,
        /// Human-readable close reason.
        reason: String,
    },
}

impl BrowserClientMsg {
    /// Request id of this browser message.
    pub fn id(&self) -> u64 {
        match self {
            BrowserClientMsg::HostRegister { id, .. }
            | BrowserClientMsg::Call { id, .. }
            | BrowserClientMsg::Respond { id, .. }
            | BrowserClientMsg::CdpConnect { id, .. }
            | BrowserClientMsg::CdpFrame { id, .. }
            | BrowserClientMsg::CdpClose { id, .. } => *id,
        }
    }
}

/// Daemon-to-client browser messages grouped under one `ServerMsg::Browser` variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserServerMsg {
    /// Answer to `BrowserClientMsg::Call`.
    Reply {
        /// Request id echoed from `BrowserCall`.
        id: u64,
        /// Reply payload.
        reply: BrowserReply,
    },
    /// Pushed by the daemon to a registered Owner browser host.
    Ask(BrowserAsk),
    /// Answer to `BrowserClientMsg::CdpConnect`.
    CdpConnected {
        /// Request id echoed from `CdpConnect`.
        id: u64,
        /// Broker-assigned tunnel id.
        cdp_id: u64,
    },
    /// Pushed by the daemon to the Owner browser host to attach a new CDP stream.
    CdpOpen(BrowserCdpOpen),
    /// Streamed CDP JSON text frame delivered to the peer of `cdp_id`.
    CdpFrame {
        /// Tunnel id.
        cdp_id: u64,
        /// UTF-8 CDP JSON frame.
        payload: String,
    },
    /// Teardown notification for `cdp_id`.
    CdpClose {
        /// Tunnel id.
        cdp_id: u64,
        /// Human-readable close reason.
        reason: String,
    },
}

impl BrowserServerMsg {
    /// Request id echoed by this message, if it answers one.
    pub fn id(&self) -> Option<u64> {
        match self {
            BrowserServerMsg::Reply { id, .. } | BrowserServerMsg::CdpConnected { id, .. } => Some(*id),
            BrowserServerMsg::Ask(_)
            | BrowserServerMsg::CdpOpen(_)
            | BrowserServerMsg::CdpFrame { .. }
            | BrowserServerMsg::CdpClose { .. } => None,
        }
    }
}
