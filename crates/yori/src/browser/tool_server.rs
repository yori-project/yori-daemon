//! Running the pinned `chrome-devtools-mcp` with the pinned Node.js runtime,
//! clean environment, and stdin piping so the server exits as soon as the agent
//! or `yori` dies.

use super::tools::{local_package, unpack_file};
use anyhow::{Context as _, Result};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;
use yori_browser_tools::pins::{self, Platform};
use yori_browser_tools::runs_here::{Compat, check_platform};
use yori_browser_tools::store::{Installed, InstalledState, Store};

const FETCHING_MSG: &str = "Yori is fetching the browser tools on this machine. Start this agent again in a minute.";
const MISSING_MSG: &str =
    "The browser tools aren't on this machine. Run `yori browser tools --get`, then start this agent again.";
const DAMAGED_MSG: &str =
    "The browser tools are damaged on this machine. Run `yori browser tools --get`, then start this agent again.";
const CANT_RUN_MSG: &str =
    "The browser tools need glibc 2.28 or later (or macOS 13.5), which this machine doesn't have.";
const UNPACK_WAIT: Duration = Duration::from_secs(10);

/// Why the pinned server cannot start now (served as MCP `instructions` and
/// printed on stderr).
pub(crate) enum Ready {
    Tools(Installed),
    Unavailable(String),
}

/// Verify installed tools, unpacking from a local package beside `yori` (or
/// dev cache) when missing or damaged. Never downloads over the network.
pub(crate) async fn ensure_ready() -> Result<Ready> {
    if matches!(check_platform(), Compat::Unsupported(_)) {
        return Ok(Ready::Unavailable(CANT_RUN_MSG.into()));
    }
    let Some(platform) = Platform::current() else {
        return Ok(Ready::Unavailable(CANT_RUN_MSG.into()));
    };
    let Some(id) = pins::wanted_id(platform) else {
        return Ok(Ready::Unavailable(MISSING_MSG.into()));
    };
    let store = Store::in_home(&crate::home::path()?);
    if let InstalledState::Ready(inst) = store.check_installed(&id)? {
        return Ok(Ready::Tools(inst));
    }
    if let Some(pkg) = local_package(platform) {
        return unpack_local(&store, &id, &pkg).await;
    }
    if store.is_work_in_progress() {
        return Ok(Ready::Unavailable(FETCHING_MSG.into()));
    }
    Ok(ready_from_state(store.check_installed(&id)?))
}

async fn unpack_local(store: &Store, id: &str, pkg: &std::path::Path) -> Result<Ready> {
    if unpack_with_wait(store, id, pkg).await.is_ok()
        && let InstalledState::Ready(inst) = store.check_installed(id)?
    {
        return Ok(Ready::Tools(inst));
    }
    Ok(Ready::Unavailable(DAMAGED_MSG.into()))
}

fn ready_from_state(state: InstalledState) -> Ready {
    match state {
        InstalledState::Ready(inst) => Ready::Tools(inst),
        InstalledState::Missing => Ready::Unavailable(MISSING_MSG.into()),
        InstalledState::Damaged(_) => Ready::Unavailable(DAMAGED_MSG.into()),
    }
}

async fn unpack_with_wait(store: &Store, id: &str, pkg: &std::path::Path) -> Result<()> {
    let deadline = Instant::now() + UNPACK_WAIT;
    while store.is_work_in_progress() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if let InstalledState::Ready(_) = store.check_installed(id)? {
        return Ok(());
    }
    let _ = tokio::time::timeout(UNPACK_WAIT, unpack_file(store, id, pkg)).await??;
    Ok(())
}

/// Spawn the verified `node` + `chrome-devtools-mcp` with the isolated
/// environment and proxy stdin through a pipe so child exit tracks parent/agent
/// lifetime cleanly.
pub(crate) async fn run_pinned(installed: Installed, browser_url: &str) -> Result<()> {
    let mut cmd = Command::from(yori_daemon::platform::command::new(installed.node()));
    cmd.args(["--permission", "--allow-fs-read=*", "--allow-fs-write=*", "--allow-worker", "--no-global-search-paths"])
        .arg(installed.server_entry())
        .args(["--browserUrl", browser_url, "--no-usage-statistics", "--no-performance-crux"])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    apply_clean_env(&mut cmd);

    let mut child = cmd.spawn().context("starting pinned browser tools server")?;
    let mut child_stdin = child.stdin.take().context("child stdin pipe")?;
    let pump = tokio::spawn(async move {
        let mut stdin = tokio::io::stdin();
        let mut buf = [0u8; 8192];
        loop {
            match stdin.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if child_stdin.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    let _ = child_stdin.flush().await;
                }
            }
        }
        let _ = child_stdin.shutdown().await;
    });

    let status = child.wait().await.context("waiting for browser tools server")?;
    pump.abort();
    drop(installed);
    if !status.success() {
        anyhow::bail!("browser tools server exited with {status}");
    }
    Ok(())
}

fn apply_clean_env(cmd: &mut Command) {
    cmd.env_clear();
    for key in ["HOME", "TMPDIR", "LANG"] {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    for (key, val) in std::env::vars_os() {
        if key.to_str().is_some_and(|k| k.starts_with("LC_")) {
            cmd.env(key, val);
        }
    }
    cmd.env("PATH", "/usr/bin:/bin")
        .env("CHROME_DEVTOOLS_MCP_NO_USAGE_STATISTICS", "1")
        .env("CHROME_DEVTOOLS_MCP_NO_UPDATE_CHECKS", "1")
        .env("CHROME_DEVTOOLS_MCP_NO_CONFIG_DISCOVERY", "1")
        .env("WS_NO_BUFFER_UTIL", "1")
        .env("WS_NO_UTF_8_VALIDATE", "1");
}
