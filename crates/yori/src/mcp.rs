//! Newline-delimited JSON-RPC. Only this loop writes stdout.

mod caller;
mod calls;
mod tools;

use anyhow::Result;
pub(crate) use caller::Caller;
use futures_util::{
    FutureExt as _, StreamExt as _,
    future::{AbortHandle, Abortable, LocalBoxFuture},
    stream::FuturesUnordered,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use yori_client::Dials;

const MAX_CALLS: usize = 32;
const MAX_LINE: usize = 1 << 20;
// 2025-03-26 requires batch support. This server accepts one object per line.
const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2024-11-05"];

struct Server {
    name: &'static str,
    caller: Option<Caller>,
    unavailable: String,
    tools: Vec<Value>,
}

pub(crate) async fn serve(dials: &Dials, orchestrate: bool) -> Result<()> {
    let server = Server {
        name: "yori",
        caller: Some(Caller::new(dials)?),
        unavailable: String::new(),
        tools: tools::list(orchestrate),
    };
    run_loop(server).await
}

pub(crate) async fn serve_unavailable(name: &'static str, reason: &'static str) -> Result<()> {
    serve_unavailable_owned(name, reason.to_string()).await
}

pub(crate) async fn serve_unavailable_owned(name: &'static str, reason: String) -> Result<()> {
    let server = Server { name, caller: None, unavailable: reason, tools: Vec::new() };
    run_loop(server).await
}

async fn verify_startup(caller: Option<&Caller>) {
    if let Some(caller) = caller {
        let _ = caller.verified().await;
    }
}

async fn run_loop(server: Server) -> Result<()> {
    // Start verifying in parallel with stdin. Initialize and ping never wait for the daemon.
    let startup = verify_startup(server.caller.as_ref()).fuse();
    tokio::pin!(startup);
    let mut pending = Pending::default();
    let mut input = BufReader::new(tokio::io::stdin());
    let mut output = tokio::io::stdout();
    let mut line = Line::default();
    let mut eof = false;
    while !eof || !pending.replies.is_empty() {
        let response = tokio::select! {
            _ = &mut startup => continue,
            request = line.read(&mut input), if !eof => match request? {
                Input::Invalid(response) => Some(response),
                Input::Request(request) => pending.accept(&server, request),
                Input::End => {
                    eof = true;
                    continue;
                }
            },
            Some((id, response)) = pending.replies.next(), if !pending.replies.is_empty() => {
                pending.calls.remove(&id);
                response
            }
        };
        if let Some(value) = response {
            write_response(&mut output, value).await?;
        }
    }
    Ok(())
}

enum Input {
    Request(Value),
    Invalid(Value),
    End,
}

#[derive(Default)]
struct Line {
    bytes: Vec<u8>,
    oversized: bool,
}

impl Line {
    // Cancel-safe: a reply can interrupt a partial read, including while draining.
    async fn read(&mut self, input: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Result<Input> {
        loop {
            let bytes = input.fill_buf().await?;
            if bytes.is_empty() {
                if self.bytes.is_empty() && !self.oversized {
                    return Ok(Input::End);
                }
                break;
            }
            let end = bytes.iter().position(|b| *b == b'\n');
            let n = end.unwrap_or(bytes.len());
            self.oversized |= self.bytes.len() + n > MAX_LINE;
            if !self.oversized {
                self.bytes.extend_from_slice(&bytes[..n]);
            }
            input.consume(n + usize::from(end.is_some()));
            if end.is_some() {
                break;
            }
        }
        let request = if self.oversized {
            Input::Invalid(error(Value::Null, -32600, "MCP input exceeds one MiB"))
        } else {
            match serde_json::from_slice(&self.bytes) {
                Ok(request) => Input::Request(request),
                Err(_) => Input::Invalid(error(Value::Null, -32700, "parse error")),
            }
        };
        self.bytes.clear();
        self.oversized = false;
        Ok(request)
    }
}

async fn write_response(output: &mut tokio::io::Stdout, value: Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    output.write_all(&bytes).await?;
    output.flush().await?;
    Ok(())
}

#[derive(Default)]
struct Pending<'a> {
    calls: HashMap<Value, AbortHandle>,
    replies: FuturesUnordered<LocalBoxFuture<'a, (Value, Option<Value>)>>,
}

impl<'a> Pending<'a> {
    fn accept(&mut self, server: &'a Server, request: Value) -> Option<Value> {
        if request["jsonrpc"] != "2.0" || !request["method"].is_string() {
            return Some(error(Value::Null, -32600, "invalid request"));
        }
        let Some(id) = request.get("id") else {
            self.notify(&request);
            return None;
        };
        if !self.available(id) {
            return Some(error(Value::Null, -32600, "invalid or duplicate request id"));
        }
        if self.calls.len() >= MAX_CALLS {
            return Some(error(id.clone(), -32000, "too many pending requests"));
        }
        let (abort, registration) = AbortHandle::new_pair();
        let id = id.clone();
        self.calls.insert(id.clone(), abort);
        self.replies.push(
            async move {
                let reply = Abortable::new(server.reply(request), registration).await.ok();
                (id, reply)
            }
            .boxed_local(),
        );
        None
    }

    fn notify(&self, request: &Value) {
        // notifications/initialized and unknown notifications have no answer.
        if request["method"] == "notifications/cancelled"
            && let Some(call) = self.calls.get(&request["params"]["requestId"])
        {
            call.abort();
        }
    }

    fn available(&self, id: &Value) -> bool {
        (id.is_string() || id.is_i64() || id.is_u64()) && !self.calls.contains_key(id)
    }
}

impl Server {
    async fn reply(&self, request: Value) -> Value {
        let id = &request["id"];
        let params = &request["params"];
        let result = match request["method"].as_str() {
            Some("initialize") => initialize(self.name, params, &self.unavailable),
            Some("ping") => json!({}),
            Some("tools/list") => {
                let verified = match &self.caller {
                    Some(caller) => caller.verified().await.is_ok(),
                    None => false,
                };
                if verified { json!({"tools":self.tools}) } else { json!({"tools":[]}) }
            }
            Some("tools/call") => self.call(params).await,
            _ => return error(id.clone(), -32601, "method not found"),
        };
        json!({"jsonrpc":"2.0","id":id,"result":result})
    }

    async fn call(&self, params: &Value) -> Value {
        let Some(caller) = &self.caller else {
            return tool_error(&self.unavailable);
        };
        let client = match caller.verified().await {
            Ok(client) => client,
            Err(e) => return tool_error(&e.to_string()),
        };
        if !self.tools.iter().any(|t| t["name"] == params["name"]) {
            return tool_error("unknown or disabled tool");
        }
        match calls::call(&client, params).await {
            Ok(value) => {
                let failed = value["ok"] == false;
                json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value,"isError":failed})
            }
            Err(e) => tool_error(&format!("{e:#}")),
        }
    }
}

fn initialize(name: &str, params: &Value, unavailable: &str) -> Value {
    let version = params["protocolVersion"].as_str().filter(|v| VERSIONS.contains(v)).unwrap_or(VERSIONS[0]);
    let mut reply = json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": name, "version": env!("CARGO_PKG_VERSION")}
    });
    if !unavailable.is_empty() {
        reply["instructions"] = json!(unavailable);
    }
    reply
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn tool_error(message: &str) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":message}]})
}
