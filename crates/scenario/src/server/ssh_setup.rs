//! The run's own ssh: the wrapper `yori connect` runs, the config it reads
//! with the run's known-hosts file and key and no agent, and the keys made for
//! the run.

use super::write_mode;
use anyhow::{Context as _, Result, anyhow, bail};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

/// The run's ssh: a wrapper that runs the real one with the run's config
/// only, its key and known hosts in the run's scratch root.
pub struct SshSetup {
    dir: PathBuf,
    hosts: Vec<(String, SocketAddr)>,
}

impl SshSetup {
    /// `<root>/ssh`, with a key for alice made for this run.
    pub(super) async fn make(root: &Path) -> Result<SshSetup> {
        let dir = root.join("ssh");
        tokio::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .await
            .with_context(|| format!("making {}", dir.display()))?;
        keygen(&dir.join("id_ed25519"), "alice's key for this run").await?;
        tokio::fs::write(dir.join("known_hosts"), b"").await?;
        let ssh = system_ssh()?;
        let wrapper = format!(
            "#!/bin/sh\n# The run's ssh: its own config only, never ~/.ssh.\nexec {} -F {} \"$@\"\n",
            ssh.display(),
            dir.join("config").display()
        );
        write_mode(&dir.join("ssh"), wrapper.as_bytes(), 0o700).await?;
        let setup = SshSetup { dir, hosts: Vec::new() };
        setup.write_config().await?;
        Ok(setup)
    }

    /// The wrapper `yori connect` runs (`YORI_SSH`), in the run whose
    /// scratch root is `root`.
    pub fn wrapper(root: &Path) -> PathBuf {
        root.join("ssh").join("ssh")
    }

    pub(super) async fn add(&mut self, name: &str, at: SocketAddr) -> Result<()> {
        self.hosts.push((name.into(), at));
        self.write_config().await
    }

    /// Host blocks for the run's servers, then the settings for every host:
    /// the run's key and known hosts only, no agent, nothing forwarded,
    /// and host keys checked as ssh does by default (asking at first
    /// contact). `ssh -F` reads this file and no other.
    async fn write_config(&self) -> Result<()> {
        let dir = self.dir.display();
        let mut config = String::from("# The harness's ssh settings for one run.\n");
        for (name, at) in &self.hosts {
            config.push_str(&format!("Host {name}\n  HostName {}\n  Port {}\n", at.ip(), at.port()));
        }
        config.push_str(&format!(
            "Host *\n  IdentityFile {dir}/id_ed25519\n  IdentitiesOnly yes\n  IdentityAgent none\n  \
             AddKeysToAgent no\n  ForwardAgent no\n  ForwardX11 no\n  UserKnownHostsFile {dir}/known_hosts\n  \
             GlobalKnownHostsFile /dev/null\n  StrictHostKeyChecking ask\n  UpdateHostKeys no\n  \
             VerifyHostKeyDNS no\n  CanonicalizeHostname no\n  ProxyCommand none\n  ProxyJump none\n  \
             PasswordAuthentication no\n  KbdInteractiveAuthentication no\n  ConnectTimeout 10\n"
        ));
        tokio::fs::write(self.dir.join("config"), config).await.context("writing the run's ssh config")
    }

    pub(super) fn public_key(&self) -> PathBuf {
        self.dir.join("id_ed25519.pub")
    }
}

/// An Ed25519 key pair at `path` (and `path.pub`), with no passphrase.
pub(super) async fn keygen(path: &Path, comment: &str) -> Result<()> {
    let out = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", comment, "-f"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .await
        .context("running ssh-keygen")?;
    if !out.status.success() {
        bail!("ssh-keygen failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// A public key's SHA-256 fingerprint as ssh shows it (`SHA256:…`).
pub(super) async fn fingerprint(public: &Path) -> Result<String> {
    let out = Command::new("ssh-keygen").args(["-l", "-E", "sha256", "-f"]).arg(public).output().await?;
    let said = String::from_utf8_lossy(&out.stdout);
    said.split_whitespace()
        .nth(1)
        .filter(|f| f.starts_with("SHA256:"))
        .map(str::to_string)
        .ok_or_else(|| anyhow!("ssh-keygen -l said {said:?}"))
}

/// The system's `ssh` client.
fn system_ssh() -> Result<PathBuf> {
    ["/usr/bin/ssh", "/bin/ssh"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .ok_or_else(|| anyhow!("there is no ssh client here (/usr/bin/ssh)"))
}

#[cfg(test)]
mod tests;
