//! What a story checks on a server and on the machine that reached it: no Yori
//! before, the build it runs, whom it lets in, that it is as it was after
//! removal, and each side's trust store.

use super::builds::sent_server_build;
use super::{Server, hex};
use crate::Machine;
use anyhow::{Context as _, Result, anyhow, bail};
use sha2::{Digest as _, Sha256};

impl Server {
    /// Nothing of Yori there: no binary, no key.
    pub async fn has_no_yori(&self) -> Result<()> {
        let result = async {
            let said = self.sh("ls -A .local/bin/yori .yori/device.key 2>/dev/null; true").await?;
            if !said.trim().is_empty() {
                bail!("{} already has Yori: {}", self.0.name, said.trim());
            }
            Ok(())
        }
        .await;
        self.record_now("has no Yori (no ~/.local/bin/yori, no device key)".into(), result)
    }

    /// `~/.local/bin/yori` there is exactly the static build `laptop` sends
    /// it (its SHA-256: its servers folder's under a local `yori`, its
    /// release's under a released one), and, where the end knows the daemon's name for
    /// a build, its daemon runs that build. An end that doesn't checks what
    /// the server's daemon says of its version in a step of its own,
    /// against [`super::server_build_version`].
    pub async fn runs_the_build_from(&self, laptop: &Machine) -> Result<()> {
        let result = async {
            let ours = sent_server_build(laptop).await?;
            let bytes = tokio::fs::read(&ours).await.with_context(|| format!("reading {}", ours.display()))?;
            let want = hex(&Sha256::digest(&bytes));
            let said = self.sh("sha256sum .local/bin/yori").await?;
            let have = said.split_whitespace().next().unwrap_or_default();
            if have != want {
                bail!("{}'s ~/.local/bin/yori has SHA-256 {have}, not the build's {want}", self.0.name);
            }
            match laptop.daemon_checks() {
                Some(checks) => self.runs_build(&checks.build_name(&ours)?).await,
                None => Ok(()),
            }
        }
        .await;
        self.record_now(
            format!("runs the static build {} has for it (~/.local/bin/yori, its daemon)", laptop.name()),
            result,
        )
    }

    /// Its daemon runs the build the daemon names `build`, as `yori
    /// holders` there says.
    async fn runs_build(&self, build: &str) -> Result<()> {
        let holders = self.sh(".local/bin/yori holders").await?;
        if !holders.contains(&format!("(build {build})")) {
            bail!("{}'s daemon isn't running build {build}: `yori holders` says\n{holders}", self.0.name);
        }
        Ok(())
    }

    /// Its `trust.json` lets in exactly `laptop`, as an owner added by SSH,
    /// no member, and it dials nobody (one way).
    pub async fn lets_in_exactly(&self, laptop: &Machine) -> Result<()> {
        let what =
            format!("lets in exactly {} as an owner, added by SSH, and dials nobody (its trust.json)", laptop.name());
        let result = async {
            let trust = self.trust_store().await?;
            let key = laptop.device_key()?.public();
            let devices: Vec<String> = trust.devices.iter().map(|d| format!("{} ({:?})", d.name, d.added)).collect();
            match trust.devices.as_slice() {
                [d] if d.key == key && d.added == yori_net::trust::Added::Ssh => {}
                _ => bail!("{}'s trust.json trusts as devices: [{}]", self.0.name, devices.join(", ")),
            }
            if !trust.members.is_empty() || !trust.machines.is_empty() {
                bail!(
                    "{}'s trust.json has {} members and dials {} machines",
                    self.0.name,
                    trust.members.len(),
                    trust.machines.len()
                );
            }
            Ok(())
        }
        .await;
        self.record_now(what, result)
    }

    async fn trust_store(&self) -> Result<yori_net::Trust> {
        let text = self.sh("cat .yori/trust.json").await?;
        match yori_net::Trust::decode(text.as_bytes())? {
            yori_net::trust::Decoded::Trust(t) => Ok(t),
            other => bail!("{}'s trust store can't be read here: {other:?}", self.0.name),
        }
    }

    /// Its device key, as its `yori key` says.
    pub(crate) async fn key(&self) -> Result<yori_net::PublicKey> {
        let said = self.sh(".local/bin/yori key --json").await?;
        let json: serde_json::Value = serde_json::from_str(said.trim()).context("reading `yori key --json`")?;
        let key = json["key"].as_str().ok_or_else(|| anyhow!("`yori key --json` said no key: {said}"))?;
        yori_net::PublicKey::parse(key)
    }

    /// Alice's home is exactly as it was before Yori, nothing of hers runs
    /// there, and she owns nothing outside it.
    pub async fn is_as_it_was(&self) -> Result<()> {
        let result = async {
            let now = self.home_listing().await?;
            let before = self.0.before.lock().unwrap().clone();
            if now != before {
                let added: Vec<&str> = now.lines().filter(|l| !before.lines().any(|b| b == *l)).collect();
                let gone: Vec<&str> = before.lines().filter(|l| !now.lines().any(|n| n == *l)).collect();
                bail!("{}'s home isn't as it was: added {added:?}, gone {gone:?}", self.0.name);
            }
            let running = self.sh_as_root("ps -o user,args | grep '^alice '; true").await?;
            if !running.trim().is_empty() {
                bail!("alice still runs this on {}:\n{running}", self.0.name);
            }
            let outside = self.sh_as_root("find / -xdev -user alice ! -path '/home/alice*' 2>/dev/null; true").await?;
            if !outside.trim().is_empty() {
                bail!("alice owns this outside her home on {}:\n{outside}", self.0.name);
            }
            Ok(())
        }
        .await;
        self.record_now("is as it was: alice's home as before Yori, nothing of hers running".into(), result)
    }

    /// What `path` (from alice's home) holds there, if it is there.
    pub async fn file(&self, path: &str) -> Result<Option<String>> {
        if !path.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) || path.contains("..") {
            bail!("{path:?} isn't a plain path in alice's home");
        }
        let said = self.sh(&format!("if [ -f '{path}' ]; then echo yes; cat '{path}'; fi")).await?;
        Ok(said.strip_prefix("yes\n").map(str::to_string))
    }
}

impl Machine {
    /// This home opens `server`'s folders in an editor over ssh as
    /// `address`, with `port` (its trust.json).
    pub async fn opens_the_server_over_ssh_as(&self, server: &Server, address: &str, port: Option<u16>) -> Result<()> {
        let shown = match port {
            Some(p) => format!("{address}, port {p}"),
            None => address.to_string(),
        };
        let what = format!("opens {} in an editor over ssh as {shown} (its trust.json)", server.name());
        let result = async {
            let key = server.key().await?;
            let trust = self.trust_store()?;
            let want = Some(yori_net::trust::Ssh { address: address.into(), port });
            match trust.machines.iter().find(|m| m.key == key) {
                Some(m) if m.ssh == want => Ok(()),
                Some(m) => bail!("{}'s trust.json has {:?} as {}'s SSH address", self.name(), m.ssh, server.name()),
                None => bail!("{}'s trust.json doesn't dial {}", self.name(), server.name()),
            }
        }
        .await;
        self.record_now(what, result)
    }

    /// Its `trust.json` dials exactly `server`, as an owner of it, at the
    /// address its SSH host has, with the port its daemon said.
    pub async fn dials_exactly_the_server(&self, server: &Server) -> Result<()> {
        let what = format!(
            "dials exactly {}, as an owner of it, at 127.0.0.1:{} (its trust.json)",
            server.name(),
            server.port()
        );
        let result = async {
            let key = server.key().await?;
            let trust = self.trust_store()?;
            let want = format!("127.0.0.1:{}", server.port());
            match trust.machines.as_slice() {
                [m] if m.key == key && m.gives == yori_net::trust::Gives::Owner && m.addresses == [want.clone()] => {
                    Ok(())
                }
                all => {
                    let all: Vec<String> = all
                        .iter()
                        .map(|m| format!("{} ({}) at {:?}", m.name, m.key.fingerprint().short(), m.addresses))
                        .collect();
                    bail!("{}'s trust.json dials [{}], not {} at {want}", self.name(), all.join(", "), server.name())
                }
            }
        }
        .await;
        self.record_now(what, result)
    }
}
