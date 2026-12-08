//! The daemon's end's builds of its own workspace: the static Linux `yori` a
//! server is given, found in cargo's own messages, and where
//! that workspace is, which the core builds `yori` in for its runs.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use yori_scenario::runner::{built_executable, cargo_target_dir_of};
use yori_scenario::{
    SERVER_BUILD_VAR, Scenario, says_version, server_build_wanted, set_by_cargo_for_its_package, use_server_build,
    version_of,
};

/// The workspace root: this crate is `crates/daemon-scenarios` in it.
pub(crate) fn workspace() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest.parent().and_then(Path::parent).unwrap_or(manifest).to_path_buf()
}

/// The static Linux build a server is given, when a run of
/// the selected scenarios here gives a server one
/// (`yori_scenario::server_build_wanted`): `$YORI_SERVER_BUILD` as it is,
/// or the one that says the version `yori` (the one the run uses) holds
/// ([`server_build_saying`]). A build that fails doesn't stop the command:
/// each scenario that needs it fails, saying why.
pub(crate) fn prepare_server_build(scenarios: &[&'static Scenario], yori: &Path) {
    if std::env::var_os(SERVER_BUILD_VAR).is_some() || !server_build_wanted(scenarios) {
        return;
    }
    let built = version_of(yori).map_err(|e| format!("{e:#}")).and_then(|v| server_build_saying(&v));
    if let Err(e) = &built {
        eprintln!("yori-scenario: {e}");
    }
    use_server_build(built);
}

/// `yori-scenario build server`: the static Linux build for servers that
/// says the version of `yori`, the one this end's runs use (`YORI_BIN`'s,
/// else built here), for another end's runs (the app's, as
/// `YORI_SERVER_BUILD`): [`server_build_saying`]'s.
pub(crate) fn server_build_for_others(yori: &Path) -> anyhow::Result<PathBuf> {
    server_build_saying(&version_of(yori)?).map_err(anyhow::Error::msg)
}

/// `cargo build --release -p yori --target <arch>-unknown-linux-musl` for
/// this host's architecture (as `just server-builds` builds it), in the
/// target directory this binary is in: the build, or why there is none.
/// It says the version of the checkout as it is now. There is one such
/// build: `just check` makes it with this same command before its tests
/// (scripts/test-builds.sh), and the runner, the ssh tests and `yori
/// connect` in a scenario all use it, so after `just check` this builds
/// nothing (docs/engineering/testing.md, "One build").
pub fn build_server_yori() -> std::result::Result<PathBuf, String> {
    build_server_yori_of(None)
}

/// The static Linux build for servers that says `version`
/// (`0.4.11+0ae30c8.local`): that of the `yori` a run uses
/// (`yori_scenario::version_of`), which `yori connect` matches the server
/// build against. Where every server build of this end comes
/// from: the runner's, `build server`'s and the end's `server_build` hook's.
/// It always asks cargo ([`build_server_yori`]), which builds nothing when
/// the target directory's build is current: one there that says `version`
/// may still be older than the checkout, as a version names only its commit.
/// When the checkout's build says another version (the checkout moved to
/// another commit since that `yori` was built), built again with
/// `YORI_COMMIT` set to its commit, as `yori`'s build script takes it.
pub(crate) fn server_build_saying(version: &str) -> std::result::Result<PathBuf, String> {
    let built = build_server_yori_of(None)?;
    if says_version(&built, version) {
        return Ok(built);
    }
    let other = |built: &Path| {
        format!(
            "the static Linux build {} says another version than the yori this run uses ({version})",
            built.display()
        )
    };
    let commit = yori_version::Version::parse(version).commit.ok_or_else(|| other(&built))?;
    let built = build_server_yori_of(Some(commit))?;
    if says_version(&built, version) { Ok(built) } else { Err(other(&built)) }
}

/// The static Linux build, with `YORI_COMMIT` set to `commit` if given.
fn build_server_yori_of(commit: Option<&str>) -> std::result::Result<PathBuf, String> {
    let target = musl_target();
    let arch = std::env::consts::ARCH;
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(&cargo);
    for name in set_by_cargo_for_its_package() {
        build.env_remove(name);
    }
    if let Some(commit) = commit {
        build.env("YORI_COMMIT", commit);
    }
    build
        .args(["build", "--locked", "--release", "-p", "yori", "--target", &target])
        .arg("--message-format=json-render-diagnostics")
        .env(format!("CC_{}", target.replace('-', "_")), workspace().join(format!("scripts/zig-cc/{arch}-linux-musl")))
        .current_dir(workspace());
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| cargo_target_dir_of(&exe)) {
        build.arg("--target-dir").arg(dir);
    }
    build.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    let why = |what: String| {
        format!(
            "there is no static Linux build of yori for this host: {what}. Its target may be missing (`rustup \
             target add {target}`; `just server-builds` adds it), or set {}",
            SERVER_BUILD_VAR
        )
    };
    match build.output() {
        Ok(out) if out.status.success() => built_executable(&String::from_utf8_lossy(&out.stdout), "yori")
            .ok_or_else(|| why("cargo didn't report a yori binary".into())),
        Ok(out) => Err(why(format!("`cargo build --release -p yori --target {target}` failed ({})", out.status))),
        Err(e) => Err(why(format!("cargo couldn't run ({e})"))),
    }
}

/// The Rust target of the static Linux build for this host's architecture.
fn musl_target() -> String {
    format!("{}-unknown-linux-musl", std::env::consts::ARCH)
}
