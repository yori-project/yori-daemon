//! A server's Docker container and the network of its own: made with its
//! limits, its ports published on loopback only, waited for until sshd
//! listens, and removed.

use super::{DOCKER_PREFIX_VAR, DOCKER_WAIT};
use crate::watchdog::{Docker, Tracker};
use anyhow::{Context as _, Result, anyhow, bail};
use std::net::SocketAddr;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncBufReadExt as _;
use tokio::process::Command;

/// Their prefix when [`DOCKER_PREFIX_VAR`] isn't set.
const DOCKER_PREFIX: &str = "yori-scenario-";

/// The container's limits.
const MEMORY: &str = "1g";

const PIDS: &str = "512";

const CPUS: &str = "2";

/// How long removing a container or network may take: longer, as a busy
/// Docker is slow to stop one.
const REMOVE_WAIT: Duration = Duration::from_secs(90);

/// How long sshd may take to start listening in a new container (read
/// from its log as it comes), on a machine that may be loaded.
const SSHD_WAIT: Duration = Duration::from_secs(60);

/// What the harness puts in a container before it starts (`fixtures/sshd/start`).
const INBOX: &str = "/run/yori-in";

/// The prefix of the harness's Docker names.
pub(super) fn prefix() -> String {
    std::env::var(DOCKER_PREFIX_VAR).ok().filter(|p| !p.is_empty()).unwrap_or_else(|| DOCKER_PREFIX.into())
}

/// Make the server's network and container, put the run's files in it,
/// start it and wait for its sshd: where its SSH and UDP ports are
/// published. Each is listed with the watchdog before it is made.
pub(super) async fn make(
    tracker: &Tracker,
    name: &str,
    container: &str,
    network: &str,
    image: &str,
    port: u16,
    inbox: &Path,
) -> Result<(SocketAddr, SocketAddr)> {
    tracker.guard_docker(Docker::Network, network)?;
    let masquerade = "com.docker.network.bridge.enable_ip_masquerade=false";
    docker(&["network", "create", "--driver", "bridge", "--opt", masquerade, network], DOCKER_WAIT).await?;
    tracker.guard_docker(Docker::Container, container)?;
    let udp = format!("127.0.0.1::{port}/udp");
    #[rustfmt::skip]
    let create = [
        "create", "--name", container, "--hostname", name, "--network", network,
        "--memory", MEMORY, "--memory-swap", MEMORY, "--pids-limit", PIDS, "--cpus", CPUS,
        "--security-opt", "no-new-privileges", "--init",
        "--publish", "127.0.0.1::22/tcp", "--publish", &udp,
        image,
    ];
    docker(&create, DOCKER_WAIT).await?;
    let into = format!("{container}:{INBOX}");
    docker(&["cp", &format!("{}/.", inbox.display()), &into], DOCKER_WAIT).await?;
    tokio::fs::remove_dir_all(inbox).await?;
    docker(&["start", container], DOCKER_WAIT).await?;
    sshd_listens(container).await?;
    let ssh_at = published(container, "22/tcp").await?;
    let udp_at = published(container, &format!("{port}/udp")).await?;
    Ok((ssh_at, udp_at))
}

/// Remove a server's container and network, and tell the watchdog.
/// What fails stays on the watchdog's list, which removes it when the run
/// ends; a network still in use is tried once more after the container.
pub(super) async fn remove(tracker: &Tracker, container: &str, network: &str) -> Result<()> {
    let removed = docker(&["rm", "--force", container], REMOVE_WAIT).await;
    if removed.is_ok() {
        tracker.release_docker(Docker::Container, container);
    }
    let mut net = docker(&["network", "rm", network], REMOVE_WAIT).await;
    if net.is_err() {
        net = docker(&["network", "rm", network], REMOVE_WAIT).await;
    }
    if net.is_ok() {
        tracker.release_docker(Docker::Network, network);
    }
    removed.and(net).map(drop)
}

/// Docker answers here: its client runs and its daemon says its version.
pub(crate) async fn docker_answers() -> Result<()> {
    docker(&["version", "--format", "{{.Server.Version}}"], Duration::from_secs(10)).await.map(drop)
}

/// Run `docker <args>` and return its stdout; its stderr is the error.
pub(super) async fn docker(args: &[&str], within: Duration) -> Result<String> {
    let mut cmd = Command::new("docker");
    cmd.args(args)
        .env_remove("SSH_AUTH_SOCK")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let what = || format!("docker {}", args.first().copied().unwrap_or_default());
    let out = match tokio::time::timeout(within, cmd.output()).await {
        Ok(out) => out.with_context(|| format!("running {}", what()))?,
        Err(_) => bail!("{} took longer than {} s", what(), within.as_secs()),
    };
    if !out.status.success() {
        bail!("{} failed ({}): {}", what(), out.status, String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Wait until the container's sshd says it listens, reading its log as it
/// comes (no polling).
async fn sshd_listens(container: &str) -> Result<()> {
    let mut logs = Command::new("docker")
        .args(["logs", "--follow", container])
        .env_remove("SSH_AUTH_SOCK")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("reading the server's log")?;
    let stderr = logs.stderr.take().context("reading the server's log")?;
    let mut lines = tokio::io::BufReader::new(stderr).lines();
    let mut seen = Vec::new();
    let found = tokio::time::timeout(SSHD_WAIT, async {
        while let Some(line) = lines.next_line().await? {
            if line.contains("Server listening on") {
                return Ok(true);
            }
            seen.push(line);
        }
        Ok::<_, std::io::Error>(false)
    })
    .await;
    let _ = logs.kill().await;
    match found {
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => bail!("the server's sshd stopped before it listened:\n{}", seen.join("\n")),
        Ok(Err(e)) => Err(e).context("reading the server's log"),
        Err(_) => bail!("the server's sshd didn't listen within {} s:\n{}", SSHD_WAIT.as_secs(), seen.join("\n")),
    }
}

/// Where Docker published `port` (`22/tcp`) of the container: on loopback.
async fn published(container: &str, port: &str) -> Result<SocketAddr> {
    let said = docker(&["port", container, port], DOCKER_WAIT).await?;
    let at: SocketAddr = said
        .lines()
        .next()
        .and_then(|l| l.trim().parse().ok())
        .ok_or_else(|| anyhow!("docker port {port} said {said:?}"))?;
    crate::net::loopback(at)?;
    Ok(at)
}
