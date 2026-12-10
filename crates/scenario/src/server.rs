//! A server reached by SSH: S-036's, a Docker
//! container running sshd, made for one run and removed at its end.
//!
//! `w.server("studio").reached_from(&laptop)` starts it: the image (built
//! once per host from `fixtures/sshd`, a small Alpine with OpenSSH's server,
//! one user `alice`, no systemd and no glibc) runs on a Docker network of
//! its own that reaches nothing outside the host (no masquerading), with
//! `--memory 1g`, `--pids-limit 512`, `--cpus 2` and an init that reaps
//! orphans as a real server's does (`--init`), its SSH port and its
//! daemon's UDP port published on `127.0.0.1` only. Its host key and
//! alice's authorized key are made for the run in the scratch root, and
//! copied in before it starts; so is the `config.toml` her daemon will read
//! there: its port, the run's link's front for studio, and no LAN.
//! The watchdog removes the container and its network if the harness dies.
//!
//! People reach it with the real `ssh`, through the run's own wrapper
//! (`<root>/ssh/ssh`, which `yori connect` runs as `YORI_SSH`): it reads
//! only the run's config (`-F`), whose known-hosts file and key are the
//! run's, with no agent, never `~/.ssh`. Host keys are checked as ssh does
//! by default: the person answers its prompt. The laptop's QUIC
//! reaches studio's daemon only through the run's link (`laptop ↔ studio`),
//! whose front for studio passes on to the container's published port.
//!
//! Where there is no Docker, the scenario is skipped, saying so
//! ([`crate::Skipped`]). Images, containers and networks are named with
//! [`DOCKER_PREFIX_VAR`]'s prefix (`yori-scenario-` otherwise); the image
//! stays, for the next run, under a tag naming what it was built from.

mod builds;
mod checks;
mod container;
mod image;
mod ssh_setup;
mod user_manager;

pub use builds::SERVER_BUILD_VAR;
pub use builds::{reaches_servers, says_version, server_build_version, server_build_wanted, use_server_build};
pub(crate) use container::docker_answers;

use container::{docker, make, prefix, remove};
use image::image;
pub use ssh_setup::SshSetup;
use ssh_setup::{fingerprint, keygen};

use crate::Machine;
use crate::net::Link;
use crate::run::Skipped;
use crate::transcript::Steps;
use crate::watchdog::Tracker;
use anyhow::{Context as _, Result, bail};
use std::net::SocketAddr;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Set this to name the harness's Docker images, containers and networks
/// with another prefix.
pub const DOCKER_PREFIX_VAR: &str = "YORI_SCENARIO_DOCKER_PREFIX";

/// Set this (to anything) where Docker must be there, the dev server: a
/// scenario that finds none fails instead of being skipped, so S-036 can't
/// pass by not running.
pub const NEED_DOCKER_VAR: &str = "YORI_SCENARIO_NEED_DOCKER";

/// The one account on the server.
pub const ACCOUNT: &str = "alice";

/// Its home there.
const HOME: &str = "/home/alice";

/// How long one Docker command (creating, starting, copying into a
/// container) may take; building the image, longer. Each waits for the
/// command to finish; the deadline is generous, as a loaded machine makes
/// Docker slow to create and start a container.
const DOCKER_WAIT: Duration = Duration::from_secs(90);

/// `w.server("studio")`: then `.reached_from(&laptop)`.
pub struct ServerBuilder<'w> {
    world: &'w mut crate::World,
    name: String,
}

impl<'w> ServerBuilder<'w> {
    pub(crate) fn new(world: &'w mut crate::World, name: &str) -> Self {
        ServerBuilder { world, name: name.into() }
    }

    /// A server that `from` reaches by SSH, and its daemon over the run's
    /// link between them. Skipped where there is no Docker.
    pub async fn reached_from(self, from: &Machine) -> Result<Server> {
        let ServerBuilder { world, name } = self;
        world.add_server(&name, from).await
    }
}

/// A run's SSH server. Cheap to clone.
#[derive(Clone)]
pub struct Server(Arc<Inner>);

struct Inner {
    name: String,
    container: String,
    network: String,
    /// Where its sshd is published, on loopback.
    ssh: SocketAddr,
    /// The port its daemon listens on there, which is also where the run's
    /// link has its front for it (on this host's loopback).
    port: u16,
    /// Its host key's fingerprint, as ssh shows it (`SHA256:…`).
    host_key: String,
    /// Every path in alice's home when it started, before Yori.
    before: Mutex<String>,
    steps: Arc<Steps>,
    tracker: Tracker,
    gone: Mutex<bool>,
}

impl crate::World {
    /// A server reached by SSH from `from`. Skipped where
    /// there is no Docker.
    pub fn server(&mut self, name: &str) -> ServerBuilder<'_> {
        ServerBuilder::new(self, name)
    }
}

/// Start the run's server called `name`, reached from `from`.
pub(crate) async fn start(
    name: &str,
    from: &Machine,
    root: &Path,
    ssh: &mut Option<SshSetup>,
    link: Link,
    steps: Arc<Steps>,
    tracker: Tracker,
) -> Result<Server> {
    if !name.chars().all(|c| c.is_ascii_lowercase()) || name.is_empty() {
        bail!("a server's name is lower case letters, not {name:?}");
    }
    if let Err(why) = docker_answers().await {
        if std::env::var_os(NEED_DOCKER_VAR).is_some() {
            bail!("there is no Docker here ({why:#}), and {NEED_DOCKER_VAR} says there must be");
        }
        return Err(Skipped::new(&format!("no Docker ({why})")).into());
    }
    let what = format!(
        "is a server {} reaches by SSH as {ACCOUNT}@{name}: a container of a small Linux with no glibc and \
         no user manager, its daemon's port reached through the run's network",
        from.name()
    );
    let steps2 = steps.clone();
    steps
        .record(name, what, async move {
            let setup = match ssh {
                Some(s) => s,
                None => ssh.insert(SshSetup::make(root).await?),
            };
            let image = image().await?;
            let port = link.address_of(name)?.port();
            let prefix = prefix();
            let run = root.file_name().and_then(|n| n.to_str()).unwrap_or("run").trim_start_matches("yori-");
            let container = format!("{prefix}{run}-{name}").to_ascii_lowercase();
            let network = format!("{container}-net");

            // What goes in before it starts: its host key, alice's key, and
            // the config.toml her daemon reads there.
            let inbox = root.join(format!("in-{name}"));
            tokio::fs::DirBuilder::new().mode(0o700).create(&inbox).await?;
            keygen(&inbox.join("ssh_host_ed25519_key"), &format!("{name}'s host key")).await?;
            let host_key = fingerprint(&inbox.join("ssh_host_ed25519_key.pub")).await?;
            tokio::fs::remove_file(inbox.join("ssh_host_ed25519_key.pub")).await?;
            tokio::fs::copy(setup.public_key(), inbox.join("authorized_keys")).await?;
            tokio::fs::write(inbox.join("config.toml"), config_toml(port)).await?;

            // Whatever fails from here, nothing made is left behind.
            let made = make(&tracker, name, &container, &network, &image, port, &inbox).await;
            let made = match made {
                Ok((ssh_at, udp_at)) => link.listens_at(name, udp_at).map(|()| ssh_at),
                Err(e) => Err(e),
            };
            let made = match made {
                Ok(at) => setup.add(name, at).await.map(|()| at),
                Err(e) => Err(e),
            };
            let ssh_at = match made {
                Ok(at) => at,
                Err(e) => {
                    let _ = remove(&tracker, &container, &network).await;
                    return Err(e);
                }
            };
            let server = Server(Arc::new(Inner {
                name: name.into(),
                container,
                network,
                ssh: ssh_at,
                port,
                host_key,
                before: Mutex::new(String::new()),
                steps: steps2,
                tracker,
                gone: Mutex::new(false),
            }));
            let looked = async {
                server.has_no_fetcher().await?;
                server.home_listing().await
            };
            match looked.await {
                Ok(before) => *server.0.before.lock().unwrap() = before,
                Err(e) => {
                    let _ = server.stop().await;
                    return Err(e);
                }
            }
            Ok(server)
        })
        .await
}

impl Server {
    /// Its name: the SSH host people connect to, and its host name.
    pub fn name(&self) -> &str {
        &self.0.name
    }

    /// What people type to reach it: `alice@studio`.
    pub fn destination(&self) -> String {
        format!("{ACCOUNT}@{}", self.0.name)
    }

    /// Its host key's fingerprint, as ssh shows it (`SHA256:…`).
    pub fn host_key(&self) -> &str {
        &self.0.host_key
    }

    /// Where its sshd is, on loopback.
    pub fn ssh_address(&self) -> SocketAddr {
        self.0.ssh
    }

    /// The port its daemon listens on, and the laptop dials.
    pub fn port(&self) -> u16 {
        self.0.port
    }

    /// The name of the session a terminal started there without a folder
    /// is in: its home's.
    pub(crate) fn home_session(&self) -> &'static str {
        ACCOUNT
    }

    /// Run `script` there as alice, in her home, and return what it printed.
    async fn sh(&self, script: &str) -> Result<String> {
        let home = format!("HOME={HOME}");
        docker(&["exec", "-u", ACCOUNT, "-w", HOME, "-e", &home, &self.0.container, "sh", "-c", script], DOCKER_WAIT)
            .await
    }

    /// Run `script` there as root (to look at everyone's processes and files).
    async fn sh_as_root(&self, script: &str) -> Result<String> {
        docker(&["exec", &self.0.container, "sh", "-c", script], DOCKER_WAIT).await
    }

    /// There is no `curl` or `wget` there (the image
    /// leaves both out), so a released `yori connect` fetches the server's
    /// build itself and copies it over SSH: with one, it would have the
    /// server fetch it from the run's release host, on the laptop's
    /// loopback, which the server can't reach.
    async fn has_no_fetcher(&self) -> Result<()> {
        // One name a call, and its output, not its status: busybox's ash
        // stops at the first name it doesn't find, so `command -v curl
        // wget` never looks for `wget` where there is no `curl`.
        let found = self.sh("for name in curl wget; do command -v \"$name\"; done; true").await?;
        no_fetcher_in(&found).with_context(|| format!("{}'s image", self.0.name))
    }

    /// Every path in alice's home, sorted; the `.yori` the harness made for
    /// its config.toml left out, so this is what the image had, and her
    /// shell's history too: what she typed in her own terminals is hers.
    async fn home_listing(&self) -> Result<String> {
        let listed = self.sh("find . | sort").await?;
        let ours = ["./.yori", "./.yori/config.toml", "./.ash_history", "./.sh_history"];
        let kept: Vec<&str> = listed.lines().filter(|l| !ours.contains(l)).collect();
        Ok(kept.join("\n"))
    }

    fn record_now<T>(&self, what: String, result: Result<T>) -> Result<T> {
        self.0.steps.record_now(&self.0.name, what, result)
    }

    /// Its Docker container's and network's names (harness tests).
    pub fn docker_names(&self) -> (&str, &str) {
        (&self.0.container, &self.0.network)
    }

    /// Remove the container and its network (at the end of the run).
    pub(crate) async fn stop(&self) -> Result<()> {
        if std::mem::replace(&mut *self.0.gone.lock().unwrap(), true) {
            return Ok(());
        }
        remove(&self.0.tracker, &self.0.container, &self.0.network).await
    }

    /// Remove them now, without waiting for an answer (a world dropped
    /// unfinished); the watchdog removes whatever this misses.
    /// Never panics on a lock a panicking thread left poisoned: it runs from
    /// destructors.
    pub(crate) fn kill_now(&self) {
        if std::mem::replace(&mut *self.0.gone.lock().unwrap_or_else(PoisonError::into_inner), true) {
            return;
        }
        for args in [vec!["rm", "--force", &self.0.container], vec!["network", "rm", &self.0.network]] {
            let _ = std::process::Command::new("docker")
                .args(&args)
                .env_remove("SSH_AUTH_SOCK")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

/// The `config.toml` a server's daemon reads: it listens on `port`, where
/// the run's network reaches it, never looks for or announces itself on a
/// LAN, and never asks the releases' host.
fn config_toml(port: u16) -> String {
    let never_checks = crate::machine::NEVER_CHECKS;
    format!("# Written by the scenario harness.\n{never_checks}\n[network]\nport = {port}\nlan = false\n")
}

async fn write_mode(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    tokio::fs::write(path, bytes).await.with_context(|| format!("writing {}", path.display()))?;
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).await?;
    Ok(())
}

/// Refused unless `found`, what `command -v` printed for each fetcher, is
/// nothing: a fetcher a new base image brought back.
fn no_fetcher_in(found: &str) -> Result<()> {
    match found.trim() {
        "" => Ok(()),
        found => bail!(
            "has a fetcher ({}), so a released `yori connect` would hand it an address on the laptop's loopback \
             it can't reach: the image leaves out curl and wget",
            found.lines().collect::<Vec<_>>().join(", ")
        ),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::no_fetcher_in;

    #[test]
    fn a_server_with_curl_or_wget_is_refused_naming_what_it_found() {
        no_fetcher_in("").unwrap();
        no_fetcher_in("\n").unwrap();
        let found = no_fetcher_in("/usr/bin/wget\n").unwrap_err().to_string();
        assert!(found.starts_with("has a fetcher (/usr/bin/wget)"), "{found}");
        let both = no_fetcher_in("/usr/bin/curl\n/usr/bin/wget\n").unwrap_err().to_string();
        assert!(both.starts_with("has a fetcher (/usr/bin/curl, /usr/bin/wget)"), "{both}");
    }
}
