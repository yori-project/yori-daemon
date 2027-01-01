//! Pure-Rust local loopback Chrome DevTools Protocol (CDP) HTTP + WebSocket
//! server that tunnels requests over Yori's authenticated daemon connection to
//! the attached Owner `yori-app`'s process-isolated Agent browser helper.

use crate::app_bridge;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use yori_client::cdp_ws::{
    WsMsg, read_http_headers, read_msg, send_server_handshake, write_close, write_pong, write_text,
};
use yori_client::{BrowserCdpEvent, Client};

struct BridgeState {
    client: Arc<Client>,
    session: u64,
    local_port: u16,
    remote_cdp_port: Mutex<Option<u16>>,
}

/// Bind `127.0.0.1:<port>` and spawn the CDP HTTP/WebSocket bridge accept loop.
pub(super) async fn start(
    client: Arc<Client>,
    session: u64,
    port: u16,
) -> Result<(u16, tokio::task::JoinHandle<Result<()>>)> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .with_context(|| format!("binding loopback CDP bridge on 127.0.0.1:{port}"))?;
    let local_port = listener.local_addr()?.port();
    let state = Arc::new(BridgeState { client, session, local_port, remote_cdp_port: Mutex::new(None) });
    let handle = tokio::spawn(async move { accept_loop(listener, state).await });
    Ok((local_port, handle))
}

async fn accept_loop(listener: TcpListener, state: Arc<BridgeState>) -> Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        let _ = stream.set_nodelay(true);
        let st = state.clone();
        tokio::spawn(async move {
            let _ = handle_conn(stream, st).await;
        });
    }
}

async fn handle_conn(mut stream: TcpStream, state: Arc<BridgeState>) -> Result<()> {
    let raw_headers = read_http_headers(&mut stream).await?;
    let mut lines = raw_headers.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");
    let ws_key = find_header(&raw_headers, "sec-websocket-key");

    if let Some(key) = ws_key
        && path.starts_with("/devtools/")
    {
        return handle_websocket(stream, state, path, key).await;
    }
    if method != "GET" && method != "PUT" {
        return write_http(&mut stream, 405, "text/plain", "Method Not Allowed").await;
    }
    handle_http(stream, state, path).await
}

async fn handle_http(mut stream: TcpStream, state: Arc<BridgeState>, path: &str) -> Result<()> {
    let remote_port = match ensure_consented(&state).await {
        Ok(p) => p,
        Err(why) => {
            return write_http(&mut stream, 403, "application/json", &json!({ "error": why.to_string() }).to_string())
                .await;
        }
    };
    let reply = match app_bridge::browser_call(&state.client, state.session, "cdp_http", &json!({ "path": path })).await
    {
        Ok(reply) => reply,
        Err(why) => {
            let status =
                if why.downcast_ref::<yori_client::Error>() == Some(&yori_client::Error::Busy) { 429 } else { 502 };
            return write_http(
                &mut stream,
                status,
                "application/json",
                &json!({ "error": why.to_string() }).to_string(),
            )
            .await;
        }
    };
    if !reply.ok {
        *state.remote_cdp_port.lock().await = None;
        return write_http(&mut stream, 502, "application/json", &json!({ "error": reply.error }).to_string()).await;
    }
    let parsed: Value = serde_json::from_str(&reply.result_json).unwrap_or_else(|_| json!({}));
    let status = parsed.get("status").and_then(Value::as_u64).unwrap_or(200) as u16;
    let ctype = parsed.get("content_type").and_then(Value::as_str).unwrap_or("application/json; charset=UTF-8");
    let body = parsed.get("body").and_then(Value::as_str).unwrap_or("");
    let rewritten = rewrite_debugger_urls(body, remote_port, state.local_port);
    write_http(&mut stream, status, ctype, &rewritten).await
}

async fn handle_websocket(mut stream: TcpStream, state: Arc<BridgeState>, path: &str, ws_key: String) -> Result<()> {
    if let Err(why) = ensure_consented(&state).await {
        let _ = write_http(&mut stream, 403, "text/plain", &why.to_string()).await;
        return Ok(());
    }
    let (cdp_id, mut from_host) = state.client.open_browser_cdp(state.session, path.to_string()).await?;
    send_server_handshake(&mut stream, &ws_key).await?;

    let (mut rd, mut wr) = stream.into_split();
    let client_for_read = state.client.clone();
    let client_for_close = state.client.clone();
    let (pong_tx, mut pong_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();

    let read_task = tokio::spawn(async move {
        loop {
            match read_msg(&mut rd).await {
                Ok(WsMsg::Text(text)) => {
                    if client_for_read.send_browser_cdp_frame(cdp_id, text).await.is_err() {
                        break;
                    }
                }
                Ok(WsMsg::Ping(data)) => {
                    let _ = pong_tx.send(data);
                }
                Ok(WsMsg::Close) | Err(_) => break,
            }
        }
        let _ = client_for_close.close_browser_cdp(cdp_id, "client closed WebSocket".into()).await;
    });

    loop {
        tokio::select! {
            Some(data) = pong_rx.recv() => {
                if write_pong(&mut wr, &data, false).await.is_err() { break; }
            }
            ev = from_host.recv() => match ev {
                Some(BrowserCdpEvent::Frame(text)) => {
                    if write_text(&mut wr, &text, false).await.is_err() { break; }
                }
                Some(BrowserCdpEvent::Close(_)) | None => {
                    *state.remote_cdp_port.lock().await = None;
                    let _ = write_close(&mut wr, false).await;
                    break;
                }
            }
        }
    }
    read_task.abort();
    Ok(())
}

async fn ensure_consented(state: &BridgeState) -> Result<u16> {
    let mut guard = state.remote_cdp_port.lock().await;
    if let Some(p) = *guard {
        return Ok(p);
    }
    let reply = app_bridge::browser_call(&state.client, state.session, "cdp_open", &json!({})).await?;
    if !reply.ok {
        bail!("{}", reply.error);
    }
    let val: Value = serde_json::from_str(&reply.result_json).context("parsing cdp_open reply")?;
    let port = val
        .get("remote_cdp_port")
        .or_else(|| val.get("cdp_port"))
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .ok_or_else(|| anyhow::anyhow!("cdp_open reply missing cdp_port"))?;
    *guard = Some(port);
    Ok(port)
}

fn rewrite_debugger_urls(body: &str, remote_port: u16, local_port: u16) -> String {
    body.replace(&format!("127.0.0.1:{remote_port}"), &format!("127.0.0.1:{local_port}"))
        .replace(&format!("localhost:{remote_port}"), &format!("127.0.0.1:{local_port}"))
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
        403 => "Forbidden",
        405 => "Method Not Allowed",
        429 => "Too Many Requests",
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
