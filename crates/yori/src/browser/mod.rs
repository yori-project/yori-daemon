//! `yori browser open | status | cdp | mcp` (Gate M8g, T8g.3).
//!
//! `yori browser open [url|port]` opens a consented Agent/Preview browser pane
//! in the attached Yori app, starts a daemon-hosted loopback CDP listener tied
//! to the solo session, and prints the live CDP URL, WebSocket URL, and ready-
//! to-use `chrome-devtools-mcp` command for that browser session before exiting.

mod cdp_server;
mod tool_server;
mod tools;

use crate::attach;
use crate::cli::{BrowserArgs, BrowserSubcommand};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::process::Command;
use yori_client::{BrowserCall, Client, Dials};

const NEED_TERMINAL: &str = "yori browser mcp requires a live Yori terminal (YORI_TERMINAL_TOKEN missing or invalid)";

/// Run `yori browser <open|status|cdp|mcp|tools>`.
pub async fn run(cmd: BrowserArgs, dials: &Dials) -> Result<()> {
    match cmd.action {
        BrowserSubcommand::Mcp { mcp_cmd } => return run_mcp_entry(cmd.session.as_deref(), mcp_cmd, dials).await,
        BrowserSubcommand::Tools { get, from } => return tools::run(get, from, cmd.json).await,
        _ => {}
    }
    let options = attach::options(dials)?;
    let client = Arc::new(Client::connect_with(options).await?);
    let session = resolve_session(&client, cmd.session.as_deref()).await?;
    run_connected(client, session, cmd.action, cmd.json).await
}

async fn run_connected(client: Arc<Client>, session: u64, action: BrowserSubcommand, as_json: bool) -> Result<()> {
    match action {
        BrowserSubcommand::Open { target } => run_open(&client, session, target.as_deref(), as_json).await,
        BrowserSubcommand::Status => run_status(&client, session, as_json).await,
        BrowserSubcommand::Cdp { port } => {
            let (bound_port, task) = cdp_server::start(client, session, port).await?;
            println!("http://127.0.0.1:{bound_port}");
            task.await??;
            Ok(())
        }
        BrowserSubcommand::Mcp { .. } | BrowserSubcommand::Tools { .. } => unreachable!(),
    }
}

async fn run_mcp_entry(explicit_session: Option<&str>, mcp_cmd: Option<String>, dials: &Dials) -> Result<()> {
    if let Some(spec) = explicit_session {
        let client = Arc::new(Client::connect_with(attach::options(dials)?).await?);
        let session = resolve_session(&client, Some(spec)).await?;
        return run_mcp(client, session, mcp_cmd).await;
    }
    let caller = crate::mcp::Caller::new(dials)?;
    match caller.verified().await {
        Ok(client) => run_mcp(client, 0, mcp_cmd).await,
        Err(_) => crate::mcp::serve_unavailable("yori-browser", NEED_TERMINAL).await,
    }
}

async fn run_open(client: &Client, session: u64, target: Option<&str>, as_json: bool) -> Result<()> {
    let already_open = existing_browser_url(client, session).await.is_some();
    if !already_open {
        eprintln!("Waiting for approval in the Yori browser pane (click Allow to grant agent CDP access)...");
    }
    let params = open_params(target);
    let call =
        BrowserCall { session, action: "cdp_open".into(), target: String::new(), params_json: params.to_string() };
    let reply = client.browser_call(call).await?;
    if !reply.ok {
        bail!("{}", reply.error);
    }
    if as_json {
        println!("{}", reply.result_json);
    } else {
        print_session_info(&reply.result_json);
    }
    Ok(())
}

async fn run_status(client: &Client, session: u64, as_json: bool) -> Result<()> {
    let call = BrowserCall { session, action: "cdp_status".into(), target: String::new(), params_json: "{}".into() };
    let reply = client.browser_call(call).await?;
    if !reply.ok {
        bail!("{}", reply.error);
    }
    if as_json {
        println!("{}", reply.result_json);
        return Ok(());
    }
    let val: Value = serde_json::from_str(&reply.result_json).unwrap_or(Value::Null);
    if val.get("open").and_then(Value::as_bool) != Some(true) {
        let sid = val.get("session").and_then(Value::as_str).unwrap_or("");
        println!("No active browser CDP session for {sid} (run `yori browser open` to start one).");
        return Ok(());
    }
    print_session_info(&reply.result_json);
    Ok(())
}

async fn run_mcp(client: Arc<Client>, session: u64, mcp_cmd: Option<String>) -> Result<()> {
    let custom = mcp_cmd.as_deref().map(parse_custom_mcp_command).transpose()?;
    let pinned = match &custom {
        Some(_) => None,
        None => match tool_server::ensure_ready().await? {
            tool_server::Ready::Tools(inst) => Some(inst),
            tool_server::Ready::Unavailable(reason) => {
                eprintln!("yori: {reason}");
                return crate::mcp::serve_unavailable_owned("yori-browser", reason).await;
            }
        },
    };
    let (browser_url, fallback_task) = resolve_browser_url(client, session).await?;
    let result = match (pinned, custom) {
        (Some(inst), None) => tool_server::run_pinned(inst, &browser_url).await,
        (None, Some((prog, args))) => run_custom_mcp(&prog, args, browser_url).await,
        _ => unreachable!(),
    };
    if let Some(task) = fallback_task {
        task.abort();
    }
    result
}

async fn resolve_browser_url(
    client: Arc<Client>,
    session: u64,
) -> Result<(String, Option<tokio::task::JoinHandle<Result<()>>>)> {
    if let Some(url) = existing_browser_url(&client, session).await {
        return Ok((url, None));
    }
    let (bound_port, task) = cdp_server::start(client, session, 0).await?;
    Ok((format!("http://127.0.0.1:{bound_port}"), Some(task)))
}

async fn run_custom_mcp(prog: &str, mut args: Vec<String>, browser_url: String) -> Result<()> {
    args.push("--browserUrl".into());
    args.push(browser_url);
    let status = Command::from(yori_daemon::platform::command::new(prog))
        .args(&args)
        .status()
        .await
        .with_context(|| format!("launching MCP server `{prog}`"))?;
    if status.success() { Ok(()) } else { bail!("MCP server `{prog}` exited with {status}") }
}

async fn existing_browser_url(client: &Client, session: u64) -> Option<String> {
    let call = BrowserCall { session, action: "cdp_status".into(), target: String::new(), params_json: "{}".into() };
    let reply = client.browser_call(call).await.ok()?;
    if !reply.ok {
        return None;
    }
    let val: Value = serde_json::from_str(&reply.result_json).ok()?;
    (val.get("open").and_then(Value::as_bool) == Some(true))
        .then(|| val.get("browser_url").and_then(Value::as_str).map(str::to_string))
        .flatten()
}

fn open_params(target: Option<&str>) -> Value {
    let Some(raw) = target.map(str::trim).filter(|s| !s.is_empty()) else {
        return json!({});
    };
    if let Ok(port) = raw.parse::<u16>() {
        return json!({ "port": port });
    }
    json!({ "url": raw })
}

fn print_session_info(result_json: &str) {
    let Ok(val) = serde_json::from_str::<Value>(result_json) else {
        println!("{result_json}");
        return;
    };
    let s = |k: &str| val.get(k).and_then(Value::as_str).unwrap_or("");
    println!("Browser session: {}", s("session"));
    if !s("url").is_empty() {
        println!("URL:             {}", s("url"));
    }
    println!("CDP URL:         {}", s("browser_url"));
    if !s("ws_endpoint").is_empty() {
        println!("WebSocket:       {}", s("ws_endpoint"));
    }
    println!("DevTools MCP:    {}", s("mcp_command"));
    println!("Yori MCP:        {}", s("yori_mcp_command"));
    println!("Claude Code MCP: claude mcp add yori-browser -- yori browser mcp");
}

fn parse_custom_mcp_command(raw: &str) -> Result<(String, Vec<String>)> {
    let parts: Vec<String> = raw.split_whitespace().map(str::to_string).collect();
    let Some((first, rest)) = parts.split_first() else {
        bail!("--mcp-cmd must not be empty");
    };
    Ok((first.clone(), rest.to_vec()))
}

async fn resolve_session(client: &Client, explicit: Option<&str>) -> Result<u64> {
    let Some(spec) = explicit else { return Ok(0) };
    if let Some(hex) = spec.strip_prefix('#') {
        return u64::from_str_radix(hex, 16).with_context(|| format!("invalid session id {spec}"));
    }
    let sessions = client.sessions().await?.now();
    let Some(session) = sessions.iter().find(|s| s.name == spec || s.id.as_str() == spec) else {
        bail!("no session named {spec:?}");
    };
    let hex = session.id.as_str().strip_prefix('#').unwrap_or(session.id.as_str());
    u64::from_str_radix(hex, 16).with_context(|| format!("parsing session id {}", session.id))
}
