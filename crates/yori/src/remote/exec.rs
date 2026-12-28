//! `yori exec`: running a command on a machine without a terminal, its
//! output written out as it comes, and the exit code it passes on.

use super::{ask_here, grant, next_on, placed, read_at_most};
use crate::Conn;
use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use std::io::Write as _;
use std::path::PathBuf;
use yori_proto::{self as proto, ClientMsg, ExecEnd, MAX_EXEC_INPUT, ServerMsg, Stream};

/// What `yori exec` was asked.
pub struct Exec {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<String>,
    pub timeout: Option<u32>,
    pub stdin: bool,
    pub json: bool,
}

/// The exit code `yori exec` passes on: the command's own, 128 and the
/// signal that ended it, or 124 if it ran past its timeout (as `timeout`
/// says it).
pub(super) fn exit_code(end: &ExecEnd) -> i32 {
    if end.timed_out {
        return 124;
    }
    match (end.code, end.signal) {
        (Some(code), _) => i32::try_from(code).unwrap_or(1),
        (None, Some(signal)) => 128 + i32::try_from(signal).unwrap_or(0),
        (None, None) => 1,
    }
}

/// `yori exec`: run the command, its output written out as it comes (all
/// of it at once, with `--json`); returns the exit code to pass on.
pub async fn exec(mut conn: Conn, ask: Exec) -> Result<i32> {
    let env = env_pairs(&ask.env)?;
    let stdin = match ask.stdin {
        false => None,
        true => Some(Bytes::from(read_at_most(std::io::stdin(), MAX_EXEC_INPUT as u64, "the input")?)),
    };
    let cwd = folder(ask.cwd, ask_here(&conn))?;
    let what = ask.argv.join(" ");
    let (argv, timeout) = (ask.argv, ask.timeout);
    let (channel, _) = conn
        .ask(|id| ClientMsg::Exec { id, argv, cwd, env, stdin, timeout })
        .await
        .with_context(|| format!("couldn't run `{what}`"))?;
    let mut output = Output { json: ask.json, out: Vec::new(), err: Vec::new() };
    let end = follow(&mut conn, channel, &mut output).await?;
    let _ = conn.send(channel, ClientMsg::Close).await;
    if ask.json {
        print_json(&end, &output);
    } else {
        say_ended(&end, &what);
    }
    Ok(exit_code(&end))
}

/// `--env`'s pairs, each NAME=VALUE.
fn env_pairs(asked: &[String]) -> Result<Vec<(String, String)>> {
    let mut env = Vec::new();
    for pair in asked {
        let (k, v) = pair.split_once('=').with_context(|| format!("--env takes NAME=VALUE, not {pair:?}"))?;
        env.push((k.to_string(), v.to_string()));
    }
    Ok(env)
}

/// The folder the command runs in, as the daemon is sent it: `cwd`, or
/// the folder you're in on this machine, or (`None`) that machine's home.
fn folder(cwd: Option<PathBuf>, here: bool) -> Result<Option<String>> {
    let cwd = match (cwd, here) {
        (Some(cwd), here) => Some(placed(cwd, here)?),
        (None, true) => Some(placed(PathBuf::from("."), true)?),
        // That machine's home.
        (None, false) => None,
    };
    Ok(cwd)
}

/// Follow the command's channel until it ends: its output taken as it
/// comes, and granted back.
async fn follow(conn: &mut Conn, channel: u16, output: &mut Output) -> Result<ExecEnd> {
    loop {
        // The daemon going away ends the command (its holder ends it).
        let next = next_on(conn, channel).await;
        let next = next.map_err(|e| lost(conn.on.as_deref(), e))?;
        match next {
            ServerMsg::ExecOutput { stream, bytes } => {
                output.take(stream, &bytes)?;
                grant(conn, channel, proto::credit_for(bytes.len())).await?;
            }
            ServerMsg::ExecEnded(end) => return Ok(end),
            ServerMsg::Failed { message, .. } => bail!("{message}"),
            _ => {}
        }
    }
}

/// What is said when the connection to the daemon (`on` another machine)
/// ends while the command runs.
fn lost(on: Option<&str>, e: anyhow::Error) -> anyhow::Error {
    match (on, format!("{e:#}").contains("closed the connection")) {
        // The other machine went away, or the link did: either way it
        // ended the command once its idle timeout passed.
        (Some(on), _) => anyhow::anyhow!("the connection to {on} was lost; the command was ended"),
        (None, true) => anyhow::anyhow!("the daemon went away (it may have restarted); the command was ended"),
        (None, false) => e,
    }
}

/// What the command writes: kept for `--json`, otherwise written out as it
/// comes.
struct Output {
    json: bool,
    out: Vec<u8>,
    err: Vec<u8>,
}

impl Output {
    fn take(&mut self, stream: Stream, bytes: &[u8]) -> Result<()> {
        if self.json {
            match stream {
                Stream::Stdout => self.out.extend_from_slice(bytes),
                Stream::Stderr => self.err.extend_from_slice(bytes),
            }
        } else {
            let written = match stream {
                Stream::Stdout => std::io::stdout().write_all(bytes).and_then(|()| std::io::stdout().flush()),
                Stream::Stderr => std::io::stderr().write_all(bytes),
            };
            written.context("writing the command's output")?;
        }
        Ok(())
    }
}

/// `--json`'s one object: how the command ended and all it wrote.
fn print_json(end: &ExecEnd, output: &Output) {
    let json = serde_json::json!({
        "code": end.code,
        "signal": end.signal,
        "timed_out": end.timed_out,
        "stdout": String::from_utf8_lossy(&output.out),
        "stderr": String::from_utf8_lossy(&output.err),
        "stdout_cut": end.stdout_cut,
        "stderr_cut": end.stderr_cut,
    });
    println!("{json}");
}

/// What is said after the command's output: what of it was cut, and
/// whether it ran past its timeout.
fn say_ended(end: &ExecEnd, what: &str) {
    for (cut, which) in [(end.stdout_cut, "stdout"), (end.stderr_cut, "stderr")] {
        if cut {
            eprintln!(
                "yori: `{what}` wrote more than {} MiB to {which}; the rest was cut",
                proto::MAX_EXEC_OUTPUT >> 20
            );
        }
    }
    if end.timed_out {
        eprintln!("yori: `{what}` ran past its timeout and was ended");
    }
}
