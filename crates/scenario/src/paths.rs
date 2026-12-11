//! Where things are: the `yori` binary that process machines run, where a
//! program built alongside the harness is, the `target` directory it was
//! built in, and a machine's settings file. The core finds nothing by a
//! workspace's layout: each end knows its own workspace.

use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tokio::sync::OnceCell;

/// Set this to run process machines on a particular `yori` binary.
pub const YORI_BIN: &str = "YORI_BIN";

/// A daemon's settings file in its home: a file people edit
/// (docs/sessions.md), so its name is the same for every release.
pub(crate) const SETTINGS_FILE: &str = "config.toml";

/// The variables cargo sets for the package it runs (its name, folder and
/// the like), which a `cargo build` started from here leaves out. A build
/// script that watches them (ring's watches `CARGO_MANIFEST_DIR`) would
/// otherwise see them differ from a plain `cargo build`'s, so each build
/// started here, and the next one after it, would rebuild ring and
/// everything on it (a minute of every `just check`). As the app's smoke
/// checks leave them out.
pub fn set_by_cargo_for_its_package() -> Vec<std::ffi::OsString> {
    std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| {
            let name = name.to_string_lossy();
            name.starts_with("CARGO_PKG_")
                || name.starts_with("CARGO_BIN_EXE_")
                || [
                    "CARGO_MANIFEST_DIR",
                    "CARGO_MANIFEST_PATH",
                    "CARGO_MANIFEST_LINKS",
                    "CARGO_CRATE_NAME",
                    "CARGO_BIN_NAME",
                    "CARGO_PRIMARY_PACKAGE",
                    "CARGO_TARGET_TMPDIR",
                    "CARGO_RUSTC_CURRENT_DIR",
                ]
                .contains(&name.as_ref())
        })
        .collect()
}

/// The cargo target directory the running runner or test binary was built
/// in, otherwise `CARGO_TARGET_DIR`, otherwise `target`, the last two
/// from the current folder; always absolute, since links into it are made
/// from other folders and a relative one would point elsewhere.
///
/// Where the binary was built wins even over a variable that names
/// another folder: cargo runs a test binary from its package's folder, not
/// from where cargo itself ran, so a relative value would land in a stray
/// folder there; cargo's `--target-dir` beats the variable, so the binary
/// may not be where the variable says; and [`crate::runner::build_program`]
/// builds into the binary's own target directory, which this must agree
/// with. The variable still places a runner installed outside any target
/// directory.
pub fn target_dir() -> PathBuf {
    let built_in = std::env::current_exe().ok().and_then(|exe| crate::runner::cargo_target_dir_of(&exe));
    let dir = chosen_target_dir(built_in, std::env::var_os("CARGO_TARGET_DIR"));
    std::path::absolute(&dir)
        .unwrap_or_else(|why| panic!("the target directory {} can't be made absolute: {why}", dir.display()))
}

/// Cargo's own name for the target directory when nothing names another.
const DEFAULT_TARGET_DIR: &str = "target";

/// Which target directory [`target_dir`] takes, from the one the running
/// binary was built in (`built_in`) and `CARGO_TARGET_DIR` (`named`).
fn chosen_target_dir(built_in: Option<PathBuf>, named: Option<std::ffi::OsString>) -> PathBuf {
    built_in.or_else(|| named.map(PathBuf::from)).unwrap_or_else(|| PathBuf::from(DEFAULT_TARGET_DIR))
}

pub(crate) fn profile() -> &'static str {
    if cfg!(debug_assertions) { "debug" } else { "release" }
}

/// Where the program `name` built alongside this harness would be: next to
/// the running executable (a runner lives in `target/debug`, test binaries
/// in `target/debug/deps`), then in the target directory.
pub fn built_alongside(name: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        found.push(dir.join(name));
        if dir.ends_with("deps")
            && let Some(up) = dir.parent()
        {
            found.push(up.join(name));
        }
    }
    found.push(target_dir().join(profile()).join(name));
    found
}

/// The binary the runner readied (`runner::programs::prepare`, through
/// [`use_yori`]), which beats every other place.
static BUILT: OnceLock<PathBuf> = OnceLock::new();

/// Run process machines on this `yori` from now on in this process. The
/// first call wins; call it before any machine starts.
pub fn use_yori(bin: PathBuf) {
    let _ = BUILT.set(bin);
}

/// The `yori` binary: the one the runner readied, `$YORI_BIN`, or the one
/// built alongside this harness. Found once per process.
pub async fn yori_binary() -> Result<PathBuf> {
    static FOUND: OnceCell<std::result::Result<PathBuf, String>> = OnceCell::const_new();
    let found = FOUND.get_or_init(|| async { find_yori().await.map_err(|e| format!("{e:#}")) }).await;
    match found {
        Ok(p) => Ok(p.clone()),
        Err(e) => bail!("{e}"),
    }
}

/// The version of the `yori` this run uses ([`yori_binary`]), as builds
/// hold it ([`version_of`]), read from that binary now.
pub(crate) async fn yori_version() -> Result<String> {
    let bin = yori_binary().await?;
    tokio::task::spawn_blocking(move || version_of(&bin)).await?
}

/// The version `bin` holds, as builds hold it (`0.4.11+0ae30c8.local`, the
/// form `yori_version::stamped!` gives), from what `bin --version` says
/// now: what `yori connect` matches a server build against, and `yori
/// update` a release's build. Never a version stamped when the harness was
/// built: the checkout may have moved to another commit since, and the
/// `yori` been built again with it.
pub fn version_of(bin: &Path) -> Result<String> {
    let out = std::process::Command::new(bin)
        .arg("--version")
        // A home that can't be: it asks no daemon whether a release is
        // out, least of all a real one.
        .env("YORI_HOME", "/dev/null")
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("running {} --version", bin.display()))?;
    let said = String::from_utf8_lossy(&out.stdout);
    let said = said.lines().next().unwrap_or_default().trim();
    if !out.status.success() {
        bail!("{} --version failed ({})", bin.display(), out.status);
    }
    said.strip_prefix("yori ")
        .and_then(held)
        .with_context(|| format!("{} --version said {said:?}, not a version of yori", bin.display()))
}

/// What a build holds (`0.4.11+0ae30c8.local`) from what `--version` shows
/// of it (`0.4.11 (0ae30c8, local build)`): [`yori_version::Version::shown`]
/// read back, as `yori update` reads a fetched build's. A build that shows
/// no commit was built outside a git checkout (`0.4.11+unknown.local`).
fn held(shown: &str) -> Option<String> {
    let Some((release, rest)) = shown.split_once(" (") else {
        return (!shown.is_empty() && !shown.contains(' ')).then(|| format!("{shown}+unknown.local"));
    };
    let inner = rest.strip_suffix(')')?;
    Some(match inner.strip_suffix(", local build") {
        Some(commit) => format!("{release}+{commit}.local"),
        None => format!("{release}+{inner}"),
    })
}

async fn find_yori() -> Result<PathBuf> {
    if let Some(bin) = BUILT.get() {
        return Ok(bin.clone());
    }
    if let Some(bin) = std::env::var_os(YORI_BIN) {
        let bin = PathBuf::from(bin);
        if !bin.is_file() {
            bail!("{YORI_BIN} is {}, which isn't a file", bin.display());
        }
        return Ok(bin);
    }
    if let Some(bin) = built_alongside("yori").into_iter().find(|p| p.is_file()) {
        return Ok(bin);
    }
    let looked: Vec<String> = built_alongside("yori").iter().map(|p| p.display().to_string()).collect();
    bail!("no yori binary in {}; build it (`cargo build --workspace --bin yori`) or set {YORI_BIN}", looked.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_version::Version;

    /// What `--version` shows reads back to what the build holds, for
    /// every form a build says (`yori_version::Version::shown`).
    #[test]
    fn a_shown_version_reads_back_to_the_one_a_build_holds() {
        for v in ["0.4.11+0ae30c8.local", "0.4.11+0ae30c8", "0.4.11+unknown.local"] {
            assert_eq!(held(&Version::parse(v).shown()).as_deref(), Some(v), "{v}");
        }
        assert_eq!(held("an unknown version"), None);
        assert_eq!(held("0.4.11 (0ae30c8"), None);
    }

    /// Where the running binary was built beats `CARGO_TARGET_DIR`, which
    /// a test binary, run from its package's folder, would resolve
    /// somewhere cargo never built; the variable, then `target`, only
    /// place a binary that sits in no target directory.
    #[test]
    fn the_target_dir_a_binary_was_built_in_beats_the_variable() {
        let built_in = PathBuf::from("/work/target");
        assert_eq!(chosen_target_dir(Some(built_in.clone()), Some("target".into())), built_in);
        assert_eq!(chosen_target_dir(Some(built_in.clone()), Some("/elsewhere".into())), built_in);
        assert_eq!(chosen_target_dir(None, Some("/elsewhere".into())), PathBuf::from("/elsewhere"));
        assert_eq!(chosen_target_dir(None, None), PathBuf::from(DEFAULT_TARGET_DIR));
    }
}
