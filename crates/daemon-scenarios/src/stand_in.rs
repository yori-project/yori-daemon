//! Interactive stand-ins run via symlinks in the scratch machine's bin directory.

use std::io::{BufRead, Write};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};

pub(super) fn requested() -> bool {
    let Some(path) = std::env::args_os().next() else { return false };
    let name = std::path::Path::new(&path).file_name().and_then(|s| s.to_str());
    matches!(name, Some("claude" | "codex" | "agy")) && std::env::var_os("YORI_TERMINAL_TOKEN").is_some()
}

pub(super) fn run() -> anyhow::Result<()> {
    println!("agent start [{}]", std::env::args().skip(1).collect::<Vec<_>>().join(" "));
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line == "quit" {
            break;
        }
        if let Some(id) = line.strip_prefix("remember ") {
            let mut hook = Command::new("yori").arg("remember-chat").process_group(0).stdin(Stdio::piped()).spawn()?;
            let mut input = hook.stdin.take().ok_or_else(|| anyhow::anyhow!("no hook input"))?;
            let key = if std::env::args().next().is_some_and(|p| p.ends_with("agy")) {
                "conversationId"
            } else {
                "session_id"
            };
            writeln!(input, "{{\"{key}\":\"{id}\"}}")?;
            drop(input);
            anyhow::ensure!(hook.wait()?.success(), "hook failed");
            println!("agent remembered {id}");
        }
    }
    Ok(())
}
