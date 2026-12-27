//! Newline-delimited JSON-RPC. Only this loop writes stdout.

mod calls;
mod tools;

use anyhow::{Context as _, Result};
use futures_util::{
    FutureExt as _, StreamExt as _,
    future::{AbortHandle, Abortable, LocalBoxFuture},
    stream::FuturesUnordered,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use yori_client::{Client, Dials, TerminalId, TerminalState};

const MAX_CALLS: usize = 32;
const MAX_LINE: usize = 1 << 20;
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const NEED_TERMINAL: &str = "yori mcp requires a live Yori terminal (YORI_TERMINAL_TOKEN missing or invalid)";

struct Server {
    caller: Option<(Client, TerminalId)>,
    tools: Vec<Value>,
}

pub(crate) async fn serve(dials: &Dials, orchestrate: bool) -> Result<()> {
    let caller = match caller(dials).await {
        Ok(caller) => Some(caller),
        Err(e) => {
            eprintln!("yori: {NEED_TERMINAL} ({e})");
            None
        }
    };
    let server = Server { caller, tools: tools::list(orchestrate) };
    let mut pending = Pending::default();
    let mut input = BufReader::new(tokio::io::stdin());
    let mut output = tokio::io::stdout();
    let mut line = Vec::new();
    let mut eof = false;
    while !eof || !pending.replies.is_empty() {
        let response = tokio::select! {
            request = read_request(&mut input, &mut line), if !eof => match request? {
                Some(request) => pending.accept(&server, request),
                None => {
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

// A completed call can interrupt input at any await. Keep partial lines
// in the caller so the next read resumes exactly where it left off.
async fn read_request(
    input: &mut (impl tokio::io::AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
) -> Result<Option<serde_json::Result<Value>>> {
    loop {
        let bytes = input.fill_buf().await?;
        if bytes.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            break;
        }
        let end = bytes.iter().position(|b| *b == b'\n');
        let n = end.map_or(bytes.len(), |i| i + 1);
        anyhow::ensure!(line.len() + n <= MAX_LINE, "MCP input exceeds one MiB");
        line.extend_from_slice(&bytes[..n]);
        input.consume(n);
        if end.is_some() {
            break;
        }
    }
    let request = serde_json::from_slice(line);
    line.clear();
    Ok(Some(request))
}

async fn write_response(output: &mut tokio::io::Stdout, value: Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    output.write_all(&bytes).await?;
    output.flush().await?;
    Ok(())
}

async fn caller(dials: &Dials) -> Result<(Client, TerminalId)> {
    let client = Client::connect_once(crate::attach::options(dials)?).await?;
    let id = client.caller().await?.context(NEED_TERMINAL)?.id;
    anyhow::ensure!(std::env::var_os("YORI_TERMINAL_TOKEN").is_some_and(|v| !v.is_empty()), "{NEED_TERMINAL}");
    Ok((client, id))
}

#[derive(Default)]
struct Pending<'a> {
    calls: HashMap<Value, AbortHandle>,
    replies: FuturesUnordered<LocalBoxFuture<'a, (Value, Option<Value>)>>,
}

impl<'a> Pending<'a> {
    fn accept(&mut self, server: &'a Server, request: serde_json::Result<Value>) -> Option<Value> {
        let Ok(request) = request else { return Some(error(Value::Null, -32700, "parse error")) };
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
            Some("initialize") => initialize(params),
            Some("ping") => json!({}),
            Some("tools/list") => {
                if self.verified().await.is_some() {
                    json!({"tools":self.tools})
                } else {
                    json!({"tools":[]})
                }
            }
            Some("tools/call") => self.call(params).await,
            _ => return error(id.clone(), -32601, "method not found"),
        };
        json!({"jsonrpc":"2.0","id":id,"result":result})
    }

    async fn verified(&self) -> Option<&Client> {
        let (client, id) = self.caller.as_ref()?;
        let current = client.caller().await.ok()??;
        let terminal = client.terminal(id.as_str())?;
        (current.id == *id && matches!(terminal.state, TerminalState::Running)).then_some(client)
    }

    async fn call(&self, params: &Value) -> Value {
        let Some(client) = self.verified().await else { return tool_error(NEED_TERMINAL) };
        if !self.tools.iter().any(|t| t["name"] == params["name"]) {
            return tool_error("unknown or disabled tool");
        }
        match calls::call(client, params).await {
            Ok(value) => {
                json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value,"isError":false})
            }
            Err(e) => tool_error(&e.to_string()),
        }
    }
}

fn initialize(params: &Value) -> Value {
    let version = params["protocolVersion"].as_str().filter(|v| VERSIONS.contains(v)).unwrap_or(VERSIONS[0]);
    json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"yori","version":env!("CARGO_PKG_VERSION")}})
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn tool_error(message: &str) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":message}]})
}
