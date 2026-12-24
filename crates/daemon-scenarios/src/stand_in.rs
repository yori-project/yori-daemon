//! Interactive stand-ins run via symlinks in the scratch machine's bin directory.

use std::ffi::OsStr;
use std::io::{BufRead, Write};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};

/// Only an agent symlink launched inside a terminal selects the stand-in.
pub(super) fn requested() -> bool {
    let Some(path) = std::env::args_os().next() else { return false };
    let name = std::path::Path::new(&path).file_name().and_then(|s| s.to_str());
    matches!(name, Some("claude" | "codex" | "agy")) && std::env::var_os("YORI_TERMINAL_TOKEN").is_some()
}

/// Serve interactive agent commands until the terminal closes or sends `quit`.
pub(super) fn run() -> anyhow::Result<()> {
    anyhow::ensure!(std::env::var_os("YORI_CHAT_EXCLUSION").is_none(), "private exclusion reached the agent");
    let mut args = std::env::args();
    let path = std::path::PathBuf::from(args.next().ok_or_else(|| anyhow::anyhow!("missing argv[0]"))?);
    let name = path.file_name().ok_or_else(|| anyhow::anyhow!("no agent name"))?;
    let args = args.collect::<Vec<_>>();
    let pid = std::process::id();
    println!("agent pid {pid}");
    println!("agent start [{}]", args.join(" "));
    for (index, line) in std::io::stdin().lock().lines().enumerate() {
        let line = line?;
        if line == "quit" {
            break;
        }
        if line == "inspect" {
            inspect(name, index + 1, &args)?;
        }
        if let Some(id) = line.strip_prefix("remember ") {
            remember(name, id)?;
        }
    }
    Ok(())
}

fn inspect(name: &OsStr, input: usize, args: &[String]) -> anyhow::Result<()> {
    println!("agent {name:?} input {input} from {}", std::process::id());
    println!("folder [{}]", std::env::current_dir()?.display());
    println!("argv {args:?}");
    Ok(())
}

fn remember(name: &OsStr, id: &str) -> anyhow::Result<()> {
    let mut hook = Command::new("yori").arg("remember-chat").process_group(0).stdin(Stdio::piped()).spawn()?;
    let mut input = hook.stdin.take().ok_or_else(|| anyhow::anyhow!("no hook input"))?;
    let key = if name == "agy" { "conversationId" } else { "session_id" };
    writeln!(input, "{{\"{key}\":\"{id}\"}}")?;
    drop(input);
    anyhow::ensure!(hook.wait()?.success(), "hook failed");
    println!("agent remembered {id}");
    Ok(())
}
