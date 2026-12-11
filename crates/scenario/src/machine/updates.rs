//! Updating a machine: a stand-in release to update to, a build installed
//! as an update installs one, the commands that install or update it, and
//! waiting until it has.

use super::Machine;
use super::builds::{copy_build, write_executable};
use super::starting::INSTALL_DIR;
use super::taking_on::RestartedFrom;
use crate::builds_said::{BuildLine, build_line};
use crate::daemon_checks::DaemonChecks;
use crate::paths;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How long an update may take: a debug build is big to fetch, check and
/// hand over to.
const UPDATE_TIME: Duration = Duration::from_secs(120);

impl Machine {
    /// The update its daemon started to release `to` has ended, within
    /// 2 minutes (a debug build is big to fetch, check and hand over to):
    /// as its record (`update.json`) says, where its end knows that file,
    /// else once its restarted daemon answers as release `to`.
    pub async fn finishes_updating(&self, to: &str) -> Result<()> {
        match &self.0.checks {
            Some(checks) => {
                let what = "finishes updating (its update.json says how it ended)".to_string();
                self.0.steps.record(&self.0.name, what, self.update_recorded(checks.as_ref())).await
            }
            None => {
                let what = format!("finishes updating (its restarted daemon says {to})");
                self.0.steps.record(&self.0.name, what, self.answers_as(to)).await
            }
        }
    }

    /// The update's record says it ended.
    async fn update_recorded(&self, checks: &dyn DaemonChecks) -> Result<()> {
        let ended = || async { checks.update_ended(&self.0.home).then_some(()).ok_or(()) };
        crate::wait::poll(UPDATE_TIME, ended).await.map_err(|()| {
            let log = checks.update_log(&self.0.home);
            anyhow::anyhow!("its update didn't end within 2 minutes; update.log says:\n{log}")
        })
    }

    /// Its daemon answers as release `to`.
    async fn answers_as(&self, to: &str) -> Result<()> {
        let answers = || async {
            let status = self.status().await.map_err(|e| format!("{e:#}"))?;
            match status.build.release == to {
                true => Ok(()),
                false => Err(format!("it answers as {}", status.build)),
            }
        };
        crate::wait::poll(UPDATE_TIME, answers)
            .await
            .map_err(|why| anyhow::anyhow!("it didn't update within 2 minutes: {why}"))
    }

    /// Its daemon restarts onto a new build of its own (a copy an update
    /// may replace), told of a stand-in release of this version to update
    /// to: a `file://` folder whose build
    /// is another new build, signed by a key made here (`YORI_RELEASES`,
    /// `YORI_RELEASE_KEY`, which only a debug build takes). Its version.
    pub async fn knows_a_release_to_update_to(&self) -> Result<String> {
        let what = "has a release of this version to update to, and its daemon a binary of its own".to_string();
        let step = async {
            let build = self.new_build().await?;
            let p = self.process()?;
            let (builds, from) = (p.builds_dir.clone(), p.binary.lock().unwrap().path.clone());
            let n = p.builds.fetch_add(1, Ordering::Relaxed) + 1;
            let made = tokio::task::spawn_blocking(move || stand_in_release(&builds, &from, &build, n, true)).await??;
            let (_, releases, key, version) = made;
            let releases = format!("file://{}", releases.display());
            self.restart_onto_new_build(&[("YORI_RELEASES", releases.as_str()), ("YORI_RELEASE_KEY", key.as_str())])
                .await?;
            self.listened_only_on_loopback().await?;
            Ok(version)
        };
        self.0.steps.record(&self.0.name, what, step).await
    }

    /// Install `yori` here as `yori update` installs a release it has
    /// fetched and checked: a copy beside the installed `yori` (the
    /// machine's scratch install folder, `MachineBuilder::running`) is
    /// asked `yori --version`, whose first line must read as an earlier
    /// release's update reads it, then `yori restart --check`, then
    /// renamed over it, and the
    /// installed `yori restart` run; both must succeed. The harness then
    /// takes on the daemon: in place (the same pid, running `yori` now)
    /// where its service manager started it, else the new process the
    /// restart started.
    pub async fn installs_as_an_update(&self, yori: &Path) -> Result<()> {
        let what = format!("installs {} as `yori update` does, and restarts onto it", yori.display());
        let step = async {
            self.install_as_an_update(yori).await?;
            self.listened_only_on_loopback().await?;
            self.reached_again().await
        };
        self.0.steps.record(&self.0.name, what, step).await
    }

    /// The `yori` a person at this machine's command line runs: the one
    /// installed in its scratch install folder (`MachineBuilder::running`,
    /// or what an update or `just install` put there since), else this
    /// build's.
    pub(crate) async fn command_line_yori(&self) -> Result<PathBuf> {
        match self.installed_yori() {
            Some(installed) => Ok(installed),
            None => paths::yori_binary().await,
        }
    }

    /// The `yori` installed in its scratch install folder, if its daemon
    /// runs that one.
    fn installed_yori(&self) -> Option<PathBuf> {
        let p = self.process().ok()?;
        let installed = p.builds_dir.join(INSTALL_DIR).join("yori");
        (p.binary.lock().unwrap().path == installed).then_some(installed)
    }

    async fn install_as_an_update(&self, yori: &Path) -> Result<()> {
        let p = self.process()?;
        let Some(installed) = self.installed_yori() else {
            bail!("{}'s daemon doesn't run a yori installed in its scratch install folder (`running`)", self.0.name);
        };
        let before = self.status().await?;
        // Fetched into a folder of its own beside the installed `yori`, as
        // `yori update` fetches, so the rename stays on one file system.
        let n = p.builds.fetch_add(1, Ordering::Relaxed) + 1;
        let fetched_dir = installed.with_file_name(format!(".yori-update-{n}"));
        let fetched = fetched_dir.join("yori");
        copy_build(yori, &fetched).await?;
        let version = version_said_as_a_release_reads_it(&fetched).await?;
        self.runs_yori_restart(&fetched, &["--check"], &[]).await?;
        std::fs::rename(&fetched, &installed).with_context(|| format!("putting {} in place", yori.display()))?;
        std::fs::remove_dir(&fetched_dir)?;
        self.runs_yori_restart(&installed, &[], &[]).await?;
        let now = self.take_on_restarted_daemon(RestartedFrom::status(&before), Some(&installed)).await?;
        let BuildLine::Said(build) = build_line(&version) else {
            bail!("{} --version says no build:\n{version}", installed.display());
        };
        if now.build.build != build {
            bail!("{}'s daemon runs build {}, not the build installed ({build})", self.0.name, now.build.build);
        }
        Ok(())
    }

    /// What `just install` runs, as a shell command line for a person to
    /// type into one of their terminals: `script`, the daemon's
    /// `scripts/install.sh` (its end knows where), installing a new build
    /// into a scratch install dir.
    pub async fn install_command_running(&self, script: &Path) -> Result<String> {
        let bin = self.new_build().await?;
        let dir = self.process()?.builds_dir.join(INSTALL_DIR);
        Ok(format!("YORI_INSTALL_FROM={} {} {}", bin.display(), script.display(), dir.display()))
    }

    /// What updating to a release runs, as a shell
    /// command line for a person to type into one of their terminals:
    /// `yori update <version>` of a `yori` in a scratch install dir,
    /// fetching from a stand-in release (a `file://` folder laid out as
    /// the releases repository's downloads) whose build is a new build of
    /// this one, signed as this version by a key made here (`YORI_RELEASE_KEY`,
    /// which only a debug build takes). With `honest` false, the list is
    /// signed by another key than the one `yori` is given: refused.
    pub async fn update_command(&self, honest: bool) -> Result<String> {
        let build = self.new_build().await?;
        let p = self.process()?;
        let (builds, from) = (p.builds_dir.clone(), p.binary.lock().unwrap().path.clone());
        let n = p.builds.fetch_add(1, Ordering::Relaxed) + 1;
        let made = tokio::task::spawn_blocking(move || stand_in_release(&builds, &from, &build, n, honest)).await??;
        let (bin, releases, key, version) = made;
        Ok(format!(
            "YORI_RELEASES=file://{} YORI_RELEASE_KEY={key} {} update {version}",
            releases.display(),
            bin.display()
        ))
    }
}

/// A copy of `bin` in the machine's builds folder (`builds`) with its salt
/// set to `n`: a new build. On macOS the copy is signed again (ad hoc), as
/// the linker signs every build there.
/// A stand-in release of this version in `builds/release-<n>`, holding
/// `build` for this system, a stand-in for each other file of a joint
/// release (the app's a zip that installs as a real one does), and their
/// signed list, and a copy of `from` (this
/// machine's `yori`) in `builds/update-<n>/` to run `yori update` with:
/// that copy, the releases folder, the public key `yori` is given (the
/// signing key's unless `honest` is false) and the version.
fn stand_in_release(
    builds: &Path,
    from: &Path,
    build: &Path,
    n: u32,
    honest: bool,
) -> Result<(PathBuf, PathBuf, String, String)> {
    // The release `build` says it is, as `yori update` reads it from the
    // build it fetches, never this harness's own (the checkout may have
    // moved since the harness was built).
    let said = paths::version_of(build)?;
    let version = yori_version::Version::parse(&said).release.to_string();
    let releases = builds.join(format!("release-{n}"));
    let at = releases.join("download").join(format!("v{version}"));
    std::fs::create_dir_all(&at)?;
    let sums = stand_in_files(&at, build, &version)?;
    std::fs::write(at.join("SHA256SUMS"), &sums)?;
    let signer = minisign::KeyPair::generate_unencrypted_keypair().map_err(|e| anyhow::anyhow!("{e}"))?;
    let comment = format!("yori {version} 0000000");
    let sig = minisign::sign(None, &signer.sk, sums.as_bytes(), Some(&comment), None)
        .map_err(|e| anyhow::anyhow!("signing: {e}"))?;
    std::fs::write(at.join("SHA256SUMS.minisig"), sig.into_string())?;
    let given = if honest {
        signer.pk
    } else {
        minisign::KeyPair::generate_unencrypted_keypair().map_err(|e| anyhow::anyhow!("{e}"))?.pk
    };
    let key = given.to_box().map_err(|e| anyhow::anyhow!("{e}"))?.into_string();
    let key = key.lines().nth(1).context("a public key's second line")?.to_string();
    let bin_dir = builds.join(format!("update-{n}"));
    std::fs::create_dir_all(&bin_dir)?;
    let bin = bin_dir.join("yori");
    let ours = std::fs::read(from).with_context(|| format!("reading {}", from.display()))?;
    write_executable(&bin, &ours)?;
    Ok((bin, releases, key, version))
}

/// Every file of a joint release in `at`: `build` as this system's, a
/// stand-in app of `version` that installs as a real one does, and a
/// stand-in of `version` for each other build; the list of their SHA-256s.
fn stand_in_files(at: &Path, build: &Path, version: &str) -> Result<String> {
    use sha2::Digest as _;
    let ours = yori_release::build_name(std::env::consts::OS, std::env::consts::ARCH).map_err(anyhow::Error::msg)?;
    let bytes = std::fs::read(build).with_context(|| format!("reading {}", build.display()))?;
    let mut sums = String::new();
    for name in yori_release::JOINT {
        let path = at.join(name);
        if name == ours {
            write_executable(&path, &bytes)?;
        } else if name == yori_release::APP_MACOS {
            std::fs::write(&path, super::stand_in_app::zipped_app(version))?;
        } else {
            std::fs::write(&path, format!("{name} of {version}"))?;
        }
        // As written: on macOS writing one signs it again, which changes it.
        let written = std::fs::read(&path)?;
        let sha: String = sha2::Sha256::digest(&written).iter().map(|b| format!("{b:02x}")).collect();
        sums += &format!("{sha}  {name}\n");
    }
    Ok(sums)
}

/// What `bin --version` says, its first line `yori <release> (<commit>)`,
/// or `(<commit>, local build)`: what every release's `yori update` reads
/// of a build it fetched, so the form is an interface between releases.
async fn version_said_as_a_release_reads_it(bin: &Path) -> Result<String> {
    let out = tokio::process::Command::new(bin)
        .arg("--version")
        // A home that can't be: it asks no daemon whether a release is out.
        .env_clear()
        .env("YORI_HOME", "/dev/null")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .with_context(|| format!("running {} --version", bin.display()))?;
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let first = said.lines().next().unwrap_or_default();
    if !out.status.success() || !reads_as_a_release_version(first) {
        bail!("{} --version said {first:?} ({}), not `yori <release> (<commit>)`", bin.display(), out.status);
    }
    Ok(said)
}

/// Whether `line` is `yori <release> (<commit>)` or `yori <release>
/// (<commit>, local build)`, its release three numbers and its commit hex.
fn reads_as_a_release_version(line: &str) -> bool {
    let Some((release, rest)) = line.strip_prefix("yori ").and_then(|v| v.split_once(" (")) else { return false };
    let Some(inner) = rest.strip_suffix(')') else { return false };
    let commit = inner.strip_suffix(", local build").unwrap_or(inner);
    let numbers: Vec<&str> = release.split('.').collect();
    let is_number = |n: &&str| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit());
    numbers.len() == 3
        && numbers.iter().all(is_number)
        && !commit.is_empty()
        && commit.chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests;
