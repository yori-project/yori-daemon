//! `yori update [<version>]`: replace this `yori`
//! with a release's build, checked by its signature first, and restart the
//! daemon onto it in place, keeping every terminal. With no version, the
//! latest release.
//!
//! In order, changing nothing until the new build is checked and the
//! running daemon has said it would hand over to it:
//!
//! 0. check, as every install does, that this `yori`'s folder and home may
//!    be installed into (`yori check-install`; `--real` says they are the
//!    person's real ones);
//! 1. fetch the release's `SHA256SUMS` and its signature, beside this
//!    binary, check them with the key built into this `yori`, and refuse
//!    a list lacking any of a joint release's files;
//! 2. fetch this system's build and check its SHA-256 against the list;
//! 3. ask the running daemon whether it would hand over to it (`yori
//!    restart --check`): an older build is refused unless `--force`;
//! 4. on macOS, where the app is installed, install the release's app
//!    beside the old one (its own installer, as `just install` does);
//! 5. rename the build over this binary, and run `yori restart` with it.

use crate::check_install;
use crate::release::{self, Purpose};
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use yori_install_folders::check::Asked;
use yori_release::{Sums, Which};
use yori_version::Version;

/// A folder beside the binary that is removed when this ends, whatever
/// happened.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `yori update`, saying how it ended in `report` when the daemon
/// started it.
pub async fn run(version: Option<&str>, force: bool, asked: Asked, report: Option<&Path>) -> Result<()> {
    let ran = installed(version, force, asked).await;
    if let Some(report) = report {
        let end = match &ran {
            Ok(version) => yori_proto::UpdateEnd::Updated { version: version.clone() },
            Err(e) => yori_proto::UpdateEnd::Failed { why: format!("{e:#}") },
        };
        if let Err(e) = yori_daemon::update::ended(report, end) {
            eprintln!("yori: couldn't say how the update went in {}: {e:#}", report.display());
        }
    }
    ran.map(|_| ())
}

/// `yori update --check`: the latest release's version
/// (`0.4.18`) alone on a line, printed only once its checksum list's
/// signature is checked with the key built into this `yori`, and only for
/// a whole release. Nothing is installed, and no daemon is asked anything.
/// This machine's daemon runs it to learn of a new release, so fetching
/// and the key stay here.
pub async fn check() -> Result<()> {
    let scratch = Scratch(std::env::temp_dir().join(format!("yori-release-check-{}", std::process::id())));
    // One a process of this pid left behind when it was killed.
    let _ = std::fs::remove_dir_all(&scratch.0);
    use std::os::unix::fs::DirBuilderExt as _;
    // Its own: the temporary directory is everyone's.
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&scratch.0)
        .with_context(|| format!("making {} to fetch into", scratch.0.display()))?;
    let sums = release::fetch_sums(&Which::Latest, &scratch.0, Purpose::Offer).await?;
    println!("{}", sums.version);
    Ok(())
}

/// `yori update --on <machine> [<version>]`: that machine's daemon is
/// asked to update it (`Update`), then asked how it went (`LastUpdate`)
/// until it has ended, through the restart its update makes.
pub async fn on(who: &str, version: Option<String>, dials: &yori_client::Dials) -> Result<()> {
    use yori_proto::{ClientMsg, ServerMsg, UpdateEnd};
    if let Some(v) = &version {
        Which::parse(Some(v))?;
    }
    let target = crate::machines::Target::of(Some(who)).await?;
    let mut conn = target.connect(dials).await?;
    match conn.request(|id| ClientMsg::Update { id, version: version.clone() }).await? {
        ServerMsg::Done { .. } => {}
        other => bail!("unexpected answer {other:?}"),
    }
    let asked = version.as_deref().map_or_else(|| "the latest release".to_string(), |v| format!("release {v}"));
    println!("{who} is updating to {asked}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15 * 60);
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        if std::time::Instant::now() > deadline {
            bail!("{who} didn't say how its update went within 15 minutes: see update.log in its Yori home");
        }
        // Its daemon restarts as it updates: dialed again when it's gone.
        let asked = conn.request(|id| ClientMsg::LastUpdate { id }).await;
        let report = match asked {
            Ok(ServerMsg::LastUpdate { update, .. }) => update,
            Ok(other) => bail!("unexpected answer {other:?}"),
            Err(_) => {
                if let Ok(c) = target.connect(dials).await {
                    conn = c;
                }
                continue;
            }
        };
        match report.and_then(|r| r.ended) {
            None => {}
            Some(UpdateEnd::Updated { version }) => {
                println!("{who} runs yori {}", Version::parse(&version).shown());
                return Ok(());
            }
            Some(UpdateEnd::Failed { why }) => bail!("{who}'s update failed: {why}"),
        }
    }
}

/// Update this `yori`: the version it then runs (`0.2.0+a1b2c3d`).
async fn installed(version: Option<&str>, force: bool, asked: Asked) -> Result<String> {
    let which = Which::parse(version)?;
    let exe = std::env::current_exe().context("finding this yori")?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let dir = exe.parent().context("this yori has no folder")?.to_path_buf();
    check_install::run(&dir, asked)?;
    let scratch = Scratch(dir.join(format!(".yori-update-{}", std::process::id())));
    std::fs::create_dir(&scratch.0)
        .with_context(|| format!("making {} to fetch into (is {} writable?)", scratch.0.display(), dir.display()))?;

    println!("fetching {} from {}", which.shown(), release::releases());
    let sums = release::fetch_sums(&which, &scratch.0, Purpose::Install).await?;
    let ours = Version::parse(yori_version::stamped!());
    if ours.released && ours.release == sums.version && !force {
        println!("yori is {} already: nothing to do", ours.shown());
        return Ok(yori_version::stamped!().to_string());
    }
    let name = yori_release::build_name(std::env::consts::OS, std::env::consts::ARCH)
        .map_err(|why| anyhow::anyhow!("this machine can't run a release: {why}"))?;
    let new = release::fetch_file(&sums, &name, &scratch.0).await?;
    executable(&new)?;
    let said = says(&new).await?;
    let theirs = Version::parse(&said);
    if theirs.release != sums.version {
        bail!("the build fetched says it is {said}, not {}: nothing was installed", sums.version);
    }
    println!("checked {name} of release {} (commit {}): signed by Yori's release key", sums.version, sums.commit);

    would_hand_over(&new, force, &theirs).await?;

    if std::env::consts::OS == "macos"
        && let Some(apps) = installed_app()
    {
        app(&sums, &scratch.0, &dir, &apps).await?;
    }

    let before = Version::parse(yori_version::stamped!()).shown();
    std::fs::rename(&new, &exe).with_context(|| format!("putting the new build in place of {}", exe.display()))?;
    println!("installed yori {} to {} (replaced {before})", theirs.shown(), exe.display());
    drop(scratch);

    // The new build restarts the daemon onto itself, in place.
    let mut restart = tokio::process::Command::from(yori_daemon::platform::command::new(&exe));
    restart.arg("restart");
    if force {
        restart.arg("--force");
    }
    let status = restart.status().await.context("running yori restart")?;
    match status.code() {
        Some(0 | 3) => Ok(said),
        _ => bail!("installed, but `yori restart` failed: the old daemon keeps running until it stops"),
    }
}

/// Refuse unless the running daemon would hand over to the build `new`.
/// Exit 3: there is none old enough to ask, which is fine (as `just
/// install`).
async fn would_hand_over(new: &Path, force: bool, theirs: &Version<'_>) -> Result<()> {
    let mut check = tokio::process::Command::from(yori_daemon::platform::command::new(new));
    check.args(["restart", "--check"]);
    if force {
        check.arg("--force");
    }
    let checked = check.output().await.context("asking the daemon whether it would hand over")?;
    if !matches!(checked.status.code(), Some(0 | 3)) {
        let why = String::from_utf8_lossy(&checked.stderr);
        bail!("not installed: the running daemon won't hand over to {}: {}", theirs.shown(), why.trim());
    }
    Ok(())
}

fn executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .with_context(|| format!("making {} executable", path.display()))
}

/// What `yori --version` of `bin` says, without `yori `.
async fn says(bin: &Path) -> Result<String> {
    let out = tokio::process::Command::from(yori_daemon::platform::command::new(bin)).arg("--version").output().await;
    let out = out.with_context(|| format!("running the build fetched ({})", bin.display()))?;
    if !out.status.success() {
        bail!("the build fetched doesn't run here: nothing was installed");
    }
    let said = String::from_utf8_lossy(&out.stdout);
    let said = said.lines().next().unwrap_or_default().trim();
    // `yori 0.2.0 (a1b2c3d)` back to `0.2.0+a1b2c3d`, which is all that's compared.
    let v = said.strip_prefix("yori ").unwrap_or(said);
    let (release, rest) = v.split_once(' ').unwrap_or((v, ""));
    let commit = rest.trim_start_matches('(').split([',', ')']).next().unwrap_or_default();
    let local = if rest.contains("local build") { ".local" } else { "" };
    Ok(if commit.is_empty() { release.to_string() } else { format!("{release}+{commit}{local}") })
}

/// The folder the app is installed in on macOS (`YORI_APPS_DIR`, else
/// `~/Applications`), if `Yori.app` is there.
fn installed_app() -> Option<PathBuf> {
    let apps = match std::env::var_os("YORI_APPS_DIR").filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME")?).join("Applications"),
    };
    apps.join("Yori.app").is_dir().then_some(apps)
}

/// Install the release's app: unzip it and run its installer, which builds
/// the bundle beside the old one and swaps it in (a running app keeps
/// running the old one until it is reopened).
async fn app(sums: &Sums, scratch: &Path, bin_dir: &Path, apps: &Path) -> Result<()> {
    let zip = release::fetch_file(sums, yori_release::APP_MACOS, scratch).await?;
    let out = scratch.join("app");
    let unzipped = tokio::process::Command::from(yori_daemon::platform::command::new("ditto"))
        .arg("-x")
        .arg("-k")
        .arg(&zip)
        .arg(&out)
        .status()
        .await;
    if !unzipped.is_ok_and(|s| s.success()) {
        bail!("unzipping {} failed: nothing was installed", yori_release::APP_MACOS);
    }
    let (app, helper) = (out.join("yori-app"), out.join("yori-app-install"));
    if !app.is_file() || !helper.is_file() {
        bail!("{} has no yori-app and yori-app-install: nothing was installed", yori_release::APP_MACOS);
    }
    let status = tokio::process::Command::from(yori_daemon::platform::command::new(&helper))
        .arg("app")
        .arg(&app)
        .arg(bin_dir)
        .env("YORI_APPS_DIR", apps)
        .status()
        .await
        .context("running the app's installer")?;
    if !status.success() {
        bail!("installing the app failed (see above): yori was left as it was");
    }
    Ok(())
}
