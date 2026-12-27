//! Daemon-hosted per-session loopback CDP HTTP + WebSocket bridge (Gate M8g, T8g.3).
//!
//! When an agent runs `yori browser open [url|port]`, the daemon binds an ephemeral
//! loopback port (`127.0.0.1:<port>`) tied to that solo session and returns the
//! ready-to-use `browser_url`, `ws_endpoint`, and `chrome-devtools-mcp` command so
//! the CLI can exit immediately while `yori-daemon` keeps the bridge alive until
//! the user clicks Stop, closes the browser pane, or `yori-app` disconnects.

use crate::browser::BrowserBroker;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use yori_proto::ServerMsg;
use yori_proto::browser::{BrowserCall, BrowserServerMsg};
use yori_proto::cdp_ws::{
    WsMsg, read_http_headers, read_msg, send_server_handshake, write_close, write_pong, write_text,
};

/// Metadata returned to the CLI when a session's loopback CDP bridge is active.
#[derive(Debug, Clone)]
pub(crate) struct ListenerSpec {
    pub(crate) session: u64,
    pub(crate) host_conn: u64,
    pub(crate) remote_port: u16,
    pub(crate) ws_path: String,
    pub(crate) url: String,
}

struct LiveListener {
    host_conn: u64,
    local_port: u16,
    remote_port: u16,
    ws_path: String,
    url: String,
    task: tokio::task::JoinHandle<()>,
}

/// Active loopback CDP listeners owned by the daemon, keyed by solo session id.
#[derive(Default)]
pub(crate) struct SessionListeners {
    by_session: Mutex<BTreeMap<u64, LiveListener>>,
}

impl SessionListeners {
    /// Start or reuse a loopback CDP listener for `spec.session` and return the
    /// enriched JSON payload containing `browser_url`, `ws_endpoint`, and `mcp` config.
    pub(crate) fn ensure(&self, broker: &Arc<BrowserBroker>, spec: ListenerSpec) -> Result<Value> {
        let mut map = self.by_session.lock().unwrap();
        if let Some(payload) = try_reuse(&mut map, &spec) {
            return Ok(payload);
        }
        if let Some(old) = map.remove(&spec.session) {
            old.task.abort();
        }
        let (local_port, task) = spawn_listener(broker.clone(), &spec)?;
        let payload = session_payload(spec.session, local_port, &spec.ws_path, &spec.url);
        map.insert(
            spec.session,
            LiveListener {
                host_conn: spec.host_conn,
                local_port,
                remote_port: spec.remote_port,
                ws_path: spec.ws_path,
                url: spec.url,
                task,
            },
        );
        Ok(payload)
    }

    /// Return current status JSON for `session` without opening or prompting.
    pub(crate) fn status(&self, session: u64) -> Value {
        let map = self.by_session.lock().unwrap();
        let Some(live) = map.get(&session).filter(|l| !l.task.is_finished()) else {
            return json!({ "open": false, "session": yori_proto::id_address(session) });
        };
        let mut val = session_payload(session, live.local_port, &live.ws_path, &live.url);
        if let Some(obj) = val.as_object_mut() {
            obj.insert("open".into(), Value::Bool(true));
        }
        val
    }

    /// Stop the listener for `session` if it belongs to `host_conn`.
    pub(crate) fn stop_session(&self, session: u64, host_conn: u64) {
        let mut map = self.by_session.lock().unwrap();
        if map.get(&session).is_some_and(|l| l.host_conn == host_conn)
            && let Some(old) = map.remove(&session)
        {
            old.task.abort();
        }
    }

    /// Stop every listener backed by `host_conn` (on host disconnect or unregister).
    pub(crate) fn stop_for_host(&self, host_conn: u64) {
        let mut map = self.by_session.lock().unwrap();
        let drop_ids: Vec<u64> = map.iter().filter(|(_, l)| l.host_conn == host_conn).map(|(k, _)| *k).collect();
        for id in drop_ids {
            if let Some(old) = map.remove(&id) {
                old.task.abort();
            }
        }
    }
}

#[derive(Clone)]
struct AcceptCtx {
    broker: Arc<BrowserBroker>,
    session: u64,
    local_port: u16,
    remote_port: u16,
}

fn try_reuse(map: &mut BTreeMap<u64, LiveListener>, spec: &ListenerSpec) -> Option<Value> {
    let live = map.get_mut(&spec.session)?;
    if live.host_conn != spec.host_conn || live.remote_port != spec.remote_port || live.task.is_finished() {
        return None;
    }
    if !spec.ws_path.is_empty() {
        live.ws_path = spec.ws_path.clone();
    }
    if !spec.url.is_empty() {
        live.url = spec.url.clone();
    }
    Some(session_payload(spec.session, live.local_port, &live.ws_path, &live.url))
}

fn spawn_listener(broker: Arc<BrowserBroker>, spec: &ListenerSpec) -> Result<(u16, tokio::task::JoinHandle<()>)> {
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).context("binding daemon CDP listener")?;
    std_listener.set_nonblocking(true)?;
    let local_port = std_listener.local_addr()?.port();
    let listener = TcpListener::from_std(std_listener)?;
    let ctx = AcceptCtx { broker, session: spec.session, local_port, remote_port: spec.remote_port };
    Ok((local_port, tokio::spawn(async move { accept_loop(listener, ctx).await })))
}

async fn accept_loop(listener: TcpListener, ctx: AcceptCtx) {
    while let Ok((stream, _)) = listener.accept().await {
        let _ = stream.set_nodelay(true);
        let c = ctx.clone();
        tokio::spawn(async move {
            let _ = handle_conn(stream, c).await;
        });
    }
}

async fn handle_conn(mut stream: TcpStream, ctx: AcceptCtx) -> Result<()> {
    let raw_headers = read_http_headers(&mut stream).await?;
    let req_line = raw_headers.lines().next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");
    let ws_key = find_header(&raw_headers, "sec-websocket-key");

    if let Some(key) = ws_key
        && path.starts_with("/devtools/")
    {
        return handle_websocket(stream, ctx, path, key).await;
    }
    if method != "GET" && method != "PUT" {
        return write_http(&mut stream, 405, "text/plain", "Method Not Allowed").await;
    }
    handle_http(stream, ctx, path).await
}

async fn handle_http(mut stream: TcpStream, ctx: AcceptCtx, path: &str) -> Result<()> {
    let call = BrowserCall {
        session: ctx.session,
        action: "cdp_http".into(),
        target: String::new(),
        params_json: json!({ "path": path }).to_string(),
    };
    let reply = ctx.broker.call_internal(ctx.session, call).await;
    if !reply.ok {
        return write_http(&mut stream, 502, "application/json", &json!({ "error": reply.error }).to_string()).await;
    }
    let parsed: Value = serde_json::from_str(&reply.result_json).unwrap_or_else(|_| json!({}));
    let status = parsed.get("status").and_then(Value::as_u64).unwrap_or(200) as u16;
    let ctype = parsed.get("content_type").and_then(Value::as_str).unwrap_or("application/json; charset=UTF-8");
    let body = parsed.get("body").and_then(Value::as_str).unwrap_or("");
    let rewritten = body
        .replace(&format!("127.0.0.1:{}", ctx.remote_port), &format!("127.0.0.1:{}", ctx.local_port))
        .replace(&format!("localhost:{}", ctx.remote_port), &format!("127.0.0.1:{}", ctx.local_port));
    write_http(&mut stream, status, ctype, &rewritten).await
}

async fn handle_websocket(mut stream: TcpStream, ctx: AcceptCtx, path: &str, ws_key: String) -> Result<()> {
    let internal = ctx.broker.open_cdp_internal(ctx.session, path.to_string())?;
    let (cdp_id, conn_id, mut rx) = (internal.cdp_id, internal.conn_id, internal.rx);
    send_server_handshake(&mut stream, &ws_key).await?;

    let (mut rd, mut wr) = stream.into_split();
    let broker_rd = ctx.broker.clone();
    let (pong_tx, mut pong_rx) = mpsc::unbounded_channel::<Vec<u8>>();

    let read_task = tokio::spawn(async move {
        loop {
            match read_msg(&mut rd).await {
                Ok(WsMsg::Text(text)) => broker_rd.forward_cdp_frame(conn_id, cdp_id, text),
                Ok(WsMsg::Ping(data)) => {
                    let _ = pong_tx.send(data);
                }
                Ok(WsMsg::Close) | Err(_) => break,
            }
        }
        broker_rd.close_cdp(conn_id, cdp_id, "CDP client closed WebSocket".into());
    });

    loop {
        tokio::select! {
            Some(data) = pong_rx.recv() => {
                if write_pong(&mut wr, &data, false).await.is_err() { break; }
            }
            ev = rx.recv() => match ev {
                Some((_, ServerMsg::Browser(BrowserServerMsg::CdpFrame { payload, .. }))) => {
                    if write_text(&mut wr, &payload, false).await.is_err() { break; }
                }
                Some((_, ServerMsg::Browser(BrowserServerMsg::CdpClose { .. }))) | None => {
                    let _ = write_close(&mut wr, false).await;
                    break;
                }
                _ => {}
            }
        }
    }
    read_task.abort();
    Ok(())
}

fn session_payload(session: u64, local_port: u16, ws_path: &str, url: &str) -> Value {
    let session_hex = yori_proto::id_address(session);
    let browser_url = format!("http://127.0.0.1:{local_port}");
    let ws_endpoint = if ws_path.is_empty() { String::new() } else { format!("ws://127.0.0.1:{local_port}{ws_path}") };
    let mcp_args = vec![
        "-y".to_string(),
        "chrome-devtools-mcp@latest".to_string(),
        "--browserUrl".to_string(),
        browser_url.clone(),
    ];
    let yori_mcp_args = vec!["browser".to_string(), "mcp".to_string(), "--session".to_string(), session_hex.clone()];
    json!({
        "session": session_hex,
        "url": url,
        "browser_url": browser_url,
        "ws_endpoint": ws_endpoint,
        "cdp_port": local_port,
        "mcp_command": format!("npx -y chrome-devtools-mcp@latest --browserUrl http://127.0.0.1:{local_port}"),
        "mcp": { "command": "npx", "args": mcp_args },
        "yori_mcp_command": format!("yori browser mcp --session {session_hex}"),
        "yori_mcp": { "command": "yori", "args": yori_mcp_args },
    })
}

fn find_header(raw: &str, name_lower: &str) -> Option<String> {
    raw.lines().skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name_lower).then(|| v.trim().to_string())
    })
}

async fn write_http(stream: &mut TcpStream, status: u16, content_type: &str, body: &str) -> Result<()> {
    let reason = match status {
        200 => "OK",
        405 => "Method Not Allowed",
        502 => "Bad Gateway",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}
