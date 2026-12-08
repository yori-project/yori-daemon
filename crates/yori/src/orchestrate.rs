//! `yori run`, `send`, `keys`, `read`, `wait` and `agents`: an agent's
//! orchestration of the terminals around it, and the Agents view's list at the
//! command line. Built on the client crate (D27): the connection, refusals as
//! values, key names, when a wait is over and the agents' words and order are
//! its, the same for the app. What is here is the command line's: its flags,
//! words and exit codes.
//!
//! Exit codes and `--json`: 0 done as asked (`wait`: the
//! turn ended `done` or `idle`); 1 refused or couldn't ask (`outcome:
//! "refused"`, with `why` and `message`); 2 bad usage (a flag, `run`
//! outside a terminal, `--on` inside one), no JSON; and for `wait` 3 needs
//! you, 4 failed, 5 exited, 124 timed out (also `run --task` not ready in
//! time). `--json` prints one object on stdout when the command ends;
//! words for people go to stderr.

mod agents;
mod wait;

pub use agents::agents;
pub use wait::wait;

use crate::machines::Target;
use anyhow::Result;
use serde_json::{Value, json};
use std::time::Duration;
use yori_client::orchestrate::{self, Keys, Refusal};
use yori_client::{Client, Error, Terminal, TerminalId};

/// How long `yori wait` waits when it isn't told.
pub const WAIT_TIMEOUT: u64 = 600;

/// The longest `--timeout` may be, in seconds.
pub const MOST_WAIT: u64 = 86_400;

/// How long `yori run --task` waits for the helper to be ready when it
/// isn't told.
pub const READY_TIMEOUT: u64 = 60;

/// What a command came to, for its exit code and `--json`.
pub struct Ended {
    pub code: i32,
    /// Its object, for `--json`.
    pub json: Value,
}

/// Bad usage: exit 2, words on stderr, no JSON.
pub(crate) fn usage(words: impl std::fmt::Display) -> Ended {
    eprintln!("yori: {words}");
    Ended { code: 2, json: Value::Null }
}

/// Refused, or the daemon couldn't be asked: exit 1.
fn refused(why: &str, message: String, address: &str, id: Option<&TerminalId>) -> Ended {
    eprintln!("yori: {message}");
    Ended {
        code: 1,
        json: json!({
            "outcome": "refused",
            "why": why,
            "message": message,
            "address": address,
            "id": id.map(TerminalId::as_str),
        }),
    }
}

/// A refusal the daemon gave, about `address`.
fn refusal(r: &Refusal, address: &str, id: Option<&TerminalId>) -> Ended {
    refused(r.why(), r.words(address), address, id)
}

/// The client crate's error: the daemon couldn't be reached or asked.
fn failed(e: &Error, address: &str) -> Ended {
    refused(crate::failed_why::failed_why(e), e.to_string(), address, None)
}

/// Whether this process runs inside a terminal of this machine, as its
/// daemon says, on `here`; a daemon that can't say (an
/// older build) by whether this process carries a terminal's token.
async fn inside(here: &Client) -> bool {
    match here.caller().await {
        Ok(caller) => caller.is_some(),
        Err(_) => std::env::var_os("YORI_TERMINAL_TOKEN").is_some_and(|t| !t.is_empty()),
    }
}

/// A client of `on`'s daemon (`None`: this machine's), or how it ended:
/// `--on` from inside a terminal is refused (an agent
/// orchestrates its own machine).
async fn client(on: Option<&str>, dials: &yori_client::Dials) -> Result<Client, Ended> {
    let options = crate::attach::options(dials).map_err(|e| refused("no_daemon", format!("{e:#}"), "", None))?;
    let here = Client::connect_with(options.clone()).await.map_err(|e| failed(&e, ""))?;
    let Some(machine) = on else { return Ok(here) };
    if inside(&here).await {
        return Err(usage("an agent orchestrates its own machine: --on isn't taken from inside a terminal"));
    }
    drop(here);
    let target = Target::of(Some(machine)).await.map_err(|e| usage(format!("{e:#}")))?;
    let Target::On(m) = target else { return Err(usage("no such machine")) };
    Client::connect_to_with(options, &m.fingerprint.hex()).await.map_err(|e| failed(&e, ""))
}

/// The terminal at `address` as the list has it, and its address as its
/// machine writes it (`session/name`).
fn listed(c: &Client, address: &str) -> Option<(Terminal, String)> {
    let t = c.terminal(address)?;
    let session = c.session_name(&t.session).unwrap_or_default();
    let shown = format!("{session}/{}", t.name);
    Some((t, shown))
}

/// `yori run`.
pub struct Run {
    pub name: Option<String>,
    pub cwd: Option<std::path::PathBuf>,
    pub outlive: bool,
    pub task: Option<String>,
    pub ready_timeout: u64,
    pub command: Vec<String>,
}

pub async fn run(ask: Run, dials: &yori_client::Dials) -> Ended {
    if ask.command.is_empty() {
        return usage("say what the helper runs: yori run [--task TEXT] -- <command>…");
    }
    let c = match client(None, dials).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    // In the caller's folder unless told: this process's is it.
    let folder = match ask.cwd {
        Some(f) => Some(f),
        None => std::env::current_dir().ok(),
    };
    let ran = c.run(orchestrate::Run { name: ask.name, command: ask.command, folder, outlive: ask.outlive }).await;
    let ran = match ran {
        Ok(Ok(ran)) => ran,
        Ok(Err(Refusal::NotInTerminal)) => return usage(Refusal::NotInTerminal.words("")),
        Ok(Err(r)) => return refusal(&r, "", None),
        Err(e) => return failed(&e, ""),
    };
    let (address, id) = (ran.helper.address.clone(), ran.helper.id.clone());
    let mut object = json!({
        "outcome": "ok",
        "address": address,
        "id": id.as_str(),
        "parent": { "address": ran.parent.address, "id": ran.parent.id.as_str() },
    });
    if let Some(task) = ask.task {
        // Sent once it is ready: it first reports a state other than working.
        match c.until_ready(&id, Duration::from_secs(ask.ready_timeout)).await {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => {
                eprintln!(
                    "yori: {address} didn't say it was ready within {} s: its task wasn't sent",
                    ask.ready_timeout
                );
                object["outcome"] = json!("timed_out");
                return Ended { code: 124, json: object };
            }
            Ok(Err(r)) => return refusal(&r, &address, Some(&id)),
            Err(e) => return failed(&e, &address),
        }
        match c.send(id.as_str(), task, true).await {
            Ok(Ok(())) => {}
            Ok(Err(r)) => return refusal(&r, &address, Some(&id)),
            Err(e) => return failed(&e, &address),
        }
    }
    println_unless_json(&format!("started {address}, a helper of {}", ran.parent.address));
    Ended { code: 0, json: object }
}

/// Words on stdout, unless `--json` asked for one object there.
pub(crate) fn println_unless_json(words: &str) {
    if !JSON.load(std::sync::atomic::Ordering::Relaxed) {
        println!("{words}");
    } else {
        eprintln!("{words}");
    }
}

/// `--json` was asked for: words go to stderr.
pub static JSON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `yori send`: `text`, or stdin for `-`.
pub async fn send(on: Option<&str>, address: &str, text: &str, enter: bool, dials: &yori_client::Dials) -> Ended {
    let text = match text {
        "-" => {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            let limit = yori_proto::MAX_SEND as u64 + 1;
            if let Err(e) = std::io::stdin().take(limit).read_to_end(&mut bytes) {
                return usage(format!("reading the text from stdin: {e}"));
            }
            match String::from_utf8(bytes) {
                Ok(t) => t,
                Err(_) => return usage("the text isn't UTF-8"),
            }
        }
        t => t.to_string(),
    };
    if text.len() > yori_proto::MAX_SEND {
        return usage(format!("at most {} bytes are sent at once", yori_proto::MAX_SEND));
    }
    let c = match client(on, dials).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    let (id, shown) = match listed(&c, address) {
        Some((t, shown)) => (Some(t.id), shown),
        None => (None, address.to_string()),
    };
    match c.send(address, text, enter).await {
        Ok(Ok(())) => {
            println_unless_json(&format!("sent to {shown}"));
            Ended {
                code: 0,
                json: json!({ "outcome": "ok", "address": shown, "id": id.as_ref().map(TerminalId::as_str) }),
            }
        }
        Ok(Err(r)) => refusal(&r, &shown, id.as_ref()),
        Err(e) => failed(&e, &shown),
    }
}

/// `yori keys`.
pub async fn keys(on: Option<&str>, address: &str, names: &[String], dials: &yori_client::Dials) -> Ended {
    if names.is_empty() {
        return usage("say which keys to press: yori keys <terminal> enter esc ctrl-c");
    }
    let keys = match Keys::parse(names) {
        Ok(k) => k,
        Err(e) => return usage(e),
    };
    let c = match client(on, dials).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    let (id, shown) = match listed(&c, address) {
        Some((t, shown)) => (Some(t.id), shown),
        None => (None, address.to_string()),
    };
    match c.keys(address, keys).await {
        Ok(Ok(())) => {
            println_unless_json(&format!("pressed {} in {shown}", names.join(" ")));
            Ended {
                code: 0,
                json: json!({ "outcome": "ok", "address": shown, "id": id.as_ref().map(TerminalId::as_str) }),
            }
        }
        Ok(Err(r)) => refusal(&r, &shown, id.as_ref()),
        Err(e) => failed(&e, &shown),
    }
}

/// `yori read`.
pub async fn read(on: Option<&str>, address: &str, history: u32, dials: &yori_client::Dials) -> Ended {
    let c = match client(on, dials).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    let (id, shown) = match listed(&c, address) {
        Some((t, shown)) => (Some(t.id), shown),
        None => (None, address.to_string()),
    };
    let text = match c.read(address, history.min(yori_proto::MAX_HISTORY_LINES)).await {
        Ok(Ok(text)) => text,
        Ok(Err(r)) => return refusal(&r, &shown, id.as_ref()),
        Err(e) => return failed(&e, &shown),
    };
    if !JSON.load(std::sync::atomic::Ordering::Relaxed) {
        for line in text.history.iter().chain(&text.lines) {
            println!("{line}");
        }
    }
    let agent = text.agent.as_ref().map(agent_json);
    Ended {
        code: 0,
        json: json!({
            "outcome": "ok",
            "address": shown,
            "id": id.as_ref().map(TerminalId::as_str),
            "lines": text.lines,
            "history": text.history,
            "cursor": [text.cursor.0, text.cursor.1],
            "cols": text.cols,
            "rows": text.rows,
            "title": text.title,
            "folder": text.folder,
            "alternate": text.alternate,
            "agent": agent,
        }),
    }
}

/// An agent's status in `--json`.
fn agent_json(a: &yori_client::Agent) -> Value {
    json!({
        "state": state_word(a.state),
        "needs": a.needs.map(needs_word),
        "app": a.app,
        "title": a.title,
        "msg": a.msg,
        "progress": a.progress,
        "turn": a.turn,
        "since": a.held().as_secs(),
        "asked_at": a.asked_at,
    })
}

fn state_word(s: yori_client::AgentState) -> &'static str {
    match s {
        yori_client::AgentState::Idle => "idle",
        yori_client::AgentState::Working => "working",
        yori_client::AgentState::Done => "done",
        yori_client::AgentState::Blocked => "blocked",
        yori_client::AgentState::Error => "error",
    }
}

fn needs_word(n: yori_client::AgentNeeds) -> &'static str {
    match n {
        yori_client::AgentNeeds::Permission => "permission",
        yori_client::AgentNeeds::Question => "question",
        yori_client::AgentNeeds::Auth => "auth",
    }
}

/// End the process with what the command came to: its `--json` object
/// first if asked.
pub fn finish(ended: Ended) -> i32 {
    if JSON.load(std::sync::atomic::Ordering::Relaxed) && !ended.json.is_null() {
        println!("{}", ended.json);
    }
    ended.code
}

#[cfg(test)]
mod tests;
