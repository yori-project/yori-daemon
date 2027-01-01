//! What this `yori` is installed as, which decides what an update fetches
//! and what it replaces.

use super::app_bundle;
use crate::{check_install, release};
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use yori_install_folders::check::Asked;
use yori_release::Sums;

/// What is replaced as one, by its path.
pub enum Installed {
    /// A binary of its own (`~/.local/bin/yori`).
    Binary(PathBuf),
    /// The `Yori.app` this `yori` is inside (`/Applications/Yori.app`).
    App(PathBuf),
}

impl Installed {
    /// This process's `yori`.
    pub fn this_one() -> Result<Installed> {
        let exe = std::env::current_exe().context("finding this yori")?;
        let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
        Ok(match app_bundle::holding(&exe) {
            Some(app) => Installed::App(app.to_path_buf()),
            None => Installed::Binary(exe),
        })
    }

    pub fn path(&self) -> &Path {
        let (Installed::Binary(path) | Installed::App(path)) = self;
        path
    }

    /// The folder it is installed in.
    pub fn folder(&self) -> Result<&Path> {
        self.path().parent().with_context(|| format!("{} is in no folder", self.path().display()))
    }

    /// The `yori` to run of `build`, one installed or fetched as this is.
    pub fn yori_of(&self, build: &Path) -> PathBuf {
        match self {
            Installed::Binary(_) => build.to_path_buf(),
            Installed::App(_) => app_bundle::yori_in(build),
        }
    }

    /// Refuse, saying why, unless an install may go into its folder.
    pub fn may_be_replaced(&self, asked: Asked) -> Result<()> {
        match self {
            Installed::Binary(_) => check_install::run(self.folder()?, asked),
            Installed::App(_) => check_install::run_for_app(self.folder()?, asked),
        }
    }

    /// The file of a release that holds its build.
    pub fn file_name(&self) -> Result<String> {
        match self {
            Installed::Binary(_) => yori_release::build_name(std::env::consts::OS, std::env::consts::ARCH)
                .map_err(|why| anyhow::anyhow!("this machine can't run a release: {why}")),
            Installed::App(_) => Ok(yori_release::APP_IMAGE_MACOS.to_string()),
        }
    }

    /// Fetch its build of the release `sums` lists into `scratch`, checked,
    /// ready to run and to be put in its place: where that is.
    pub async fn fetch(&self, sums: &Sums, scratch: &Path) -> Result<PathBuf> {
        let file = release::fetch_file(sums, &self.file_name()?, scratch).await?;
        match self {
            Installed::Binary(_) => executable(&file).map(|()| file),
            Installed::App(_) => app_bundle::copy_out(&file, scratch).await,
        }
    }

    /// Put `new`, from [`Installed::fetch`], in its place. For a binary on
    /// macOS, the app installed apart from it is updated first.
    pub async fn replace_with(&self, new: &Path, sums: &Sums, scratch: &Path) -> Result<()> {
        let putting = || format!("putting the new build in place of {}", self.path().display());
        match self {
            Installed::Binary(exe) => self.replace_binary(exe, new, sums, scratch).await,
            Installed::App(app) => yori_daemon::platform::exchange::exchange(new, app).with_context(putting),
        }
    }

    async fn replace_binary(&self, exe: &Path, new: &Path, sums: &Sums, scratch: &Path) -> Result<()> {
        let vm = fetch_macos_vm_helper(sums, scratch).await?;
        if std::env::consts::OS == "macos"
            && let Some(apps) = installed_app()
        {
            app(sums, scratch, self.folder()?, &apps, vm.as_deref()).await?;
        }
        if let Some(vm_src) = vm {
            install_vm_helper(&vm_src, self.folder()?)?;
        }
        std::fs::rename(new, exe).with_context(|| format!("putting the new build in place of {}", exe.display()))
    }

    /// On standalone macOS Apple Silicon installs, fetch and install the
    /// signed `yori-vm` helper when missing, non-executable, or outdated.
    pub async fn ensure_missing_vm_helper(&self, sums: &Sums, scratch: &Path) -> Result<bool> {
        const VM_ASSET: &str = "yori-vm-macos-aarch64";
        let Installed::Binary(_) = self else { return Ok(false) };
        if std::env::consts::OS != "macos" || std::env::consts::ARCH != "aarch64" {
            return Ok(false);
        }
        let Some(want_sha) = sums.sha(VM_ASSET) else { return Ok(false) };
        let bin_dir = self.folder()?;
        let vm_dst = bin_dir.join("yori-vm");
        if vm_helper_matches(&vm_dst, want_sha).await {
            return Ok(false);
        }
        let Some(vm_src) = fetch_macos_vm_helper(sums, scratch).await? else {
            return Ok(false);
        };
        install_vm_helper(&vm_src, bin_dir)?;
        Ok(true)
    }
}

async fn vm_helper_matches(path: &Path, want_sha: &str) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() || !is_effectively_executable(path) {
        return false;
    }
    yori_release::sha256_of(path).await.is_ok_and(|got| got == want_sha)
}

fn is_effectively_executable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    unsafe { libc::access(cpath.as_ptr(), libc::X_OK) == 0 }
}

fn install_vm_helper(vm_src: &Path, bin_dir: &Path) -> Result<()> {
    let vm_dst = bin_dir.join("yori-vm");
    let tmp = bin_dir.join(format!(".yori-vm.new.{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    std::fs::copy(vm_src, &tmp).with_context(|| format!("staging yori-vm at {}", tmp.display()))?;
    if let Err(err) = executable(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    std::fs::rename(&tmp, &vm_dst).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        anyhow::anyhow!("installing yori-vm at {}: {e}", vm_dst.display())
    })
}

fn executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .with_context(|| format!("making {} executable", path.display()))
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

async fn fetch_macos_vm_helper(sums: &Sums, scratch: &Path) -> Result<Option<PathBuf>> {
    const VM_ASSET: &str = "yori-vm-macos-aarch64";
    if std::env::consts::OS != "macos" || sums.sha(VM_ASSET).is_none() {
        return Ok(None);
    }
    let path = release::fetch_file(sums, VM_ASSET, scratch).await?;
    executable(&path)?;
    Ok(Some(path))
}

/// Install the release's app: unzip it and run its installer, which builds
/// the bundle beside the old one and swaps it in (a running app keeps
/// running the old one until it is reopened).
async fn app(sums: &Sums, scratch: &Path, bin_dir: &Path, apps: &Path, vm_helper: Option<&Path>) -> Result<()> {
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
    if let Some(vm_src) = vm_helper {
        let vm_dst = out.join("yori-vm");
        std::fs::copy(vm_src, &vm_dst).with_context(|| format!("staging yori-vm into {}", vm_dst.display()))?;
        executable(&vm_dst)?;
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
