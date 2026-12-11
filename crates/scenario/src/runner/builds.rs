//! Building a program an end makes from its own workspace before any run,
//! as every test build asks for it, found in cargo's own messages.

use crate::paths;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `yori` built from the workspace at `workspace` ([`build_program`], with
/// no features), so process machines run that workspace's code.
pub fn build_yori(workspace: &Path) -> Result<PathBuf> {
    build_program(workspace, "yori", &[], paths::YORI_BIN)
}

/// Build the program `bin` from the workspace at `workspace`, with
/// `features` (`a-crate/a-feature`), as every test build asks for it: the
/// whole workspace's features with only this binary built (`cargo build
/// --workspace --bin <bin>`), the build `just check`'s test build made, so
/// straight after it this compiles nothing, and after an edit only what
/// changed (docs/engineering/testing.md, "One build"). Exactly the binary
/// cargo says it built; cargo's own messages go to stderr, so stdout stays
/// for results. `named_by`, the variable that names a build to use in its
/// place, is said when there is none.
pub fn build_program(workspace: &Path, bin: &str, features: &[&str], named_by: &str) -> Result<PathBuf> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(&cargo);
    for name in paths::set_by_cargo_for_its_package() {
        build.env_remove(name);
    }
    build.args(["build", "--locked", "--workspace"]);
    for feature in features {
        build.args(["--features", feature]);
    }
    build.args(["--bin", bin, "--message-format=json-render-diagnostics"]).current_dir(workspace);
    if paths::profile() == "release" {
        build.arg("--release");
    }
    // Build into the target directory this runner was built in, so the
    // build reuses its cache whatever `--target-dir` or CARGO_TARGET_DIR
    // made it. Which binary runs comes from cargo's report, not from here.
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| cargo_target_dir_of(&exe)) {
        build.arg("--target-dir").arg(dir);
    }
    build.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    let built = build.output().with_context(|| {
        format!(
            "couldn't run {} to build {bin}; set {named_by} to the {bin} to use; nothing ran",
            cargo.to_string_lossy()
        )
    })?;
    if !built.status.success() {
        bail!("`cargo build --workspace --bin {bin}` failed ({}); nothing ran", built.status);
    }
    built_executable(&String::from_utf8_lossy(&built.stdout), bin)
        .with_context(|| format!("`cargo build --workspace --bin {bin}` didn't report a {bin} binary; nothing ran"))
}

/// The cargo target directory a binary sits in (`<dir>/debug/x`,
/// `<dir>/debug/deps/x`, `<dir>/<triple>/debug/x`,
/// `<dir>/<triple>/debug/deps/x`): the nearest parent holding cargo's
/// compiler cache, which cargo writes on every build and only at a target
/// directory's root. Without one, the farthest parent holding cargo's tag:
/// cargo writes the tag in each `<triple>/` folder too, and not at all
/// where `cargo nextest` made the directory first.
pub fn cargo_target_dir_of(exe: &Path) -> Option<PathBuf> {
    let parents = || exe.ancestors().skip(1).take(TARGET_DIR_DEPTH);
    let holding = |file: &'static str| move |dir: &&Path| dir.join(file).is_file();
    parents().find(holding(COMPILER_CACHE)).or_else(|| parents().filter(holding(TAG)).last()).map(Path::to_path_buf)
}

/// How many parents up a binary's target directory can be: the deepest
/// layout cargo builds into, `<dir>/<triple>/debug/deps/x`.
const TARGET_DIR_DEPTH: usize = 4;

/// Cargo's compiler cache, at a target directory's root alone.
const COMPILER_CACHE: &str = ".rustc_info.json";

/// Cargo's tag, at a target directory's root and in each `<triple>/` folder.
const TAG: &str = "CACHEDIR.TAG";

/// The executable called `name` in cargo's JSON messages, the last one
/// reported.
pub fn built_executable(messages: &str, name: &str) -> Option<PathBuf> {
    messages
        .lines()
        .rev()
        .filter(|l| l.contains("\"reason\":\"compiler-artifact\""))
        .filter_map(|l| json_string_field(l, "executable"))
        .map(PathBuf::from)
        .find(|p| p.file_stem().is_some_and(|stem| stem == name))
}

/// The string value of `"field":"..."` in one line of JSON, unescaped;
/// `None` when it's missing or not a string (`"executable":null`).
fn json_string_field(line: &str, field: &str) -> Option<String> {
    let start = line.find(&format!("\"{field}\":\""))? + field.len() + 4;
    let mut out = String::new();
    let mut chars = line[start..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

#[cfg(unix)]
pub(crate) fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

// Windows has no execute bit; any file can be tried.
#[cfg(not(unix))]
pub(crate) fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}
