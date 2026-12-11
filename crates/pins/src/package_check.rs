//! `yori-pins package`: `yori-vt` packages as crates.io takes it, holding
//! what its build reads and no Ghostty source. Nothing is compiled:
//! `--no-verify`, since a verifying build would download Ghostty on every check
//! and build `yori-vt` a second time; `--allow-dirty`, since it checks work not
//! yet committed.

use std::path::PathBuf;
use std::process::Command;

/// crates.io's limit on a crate's size.
const MAX_CRATE_BYTES: u64 = 10 * 1024 * 1024;

/// Files the build can't do without: the script, its pins (`zig.env` by
/// link, as the package holds it), the library, and what goes to whoever
/// ships a binary built from it: its notices and both licences.
const REQUIRED: [&str; 8] = [
    "build.rs",
    "pins.env",
    "zig.env",
    "src/lib.rs",
    "README.md",
    "THIRD_PARTY_NOTICES.md",
    "LICENSE-MIT",
    "LICENSE-APACHE",
];

/// Package `yori-vt` and check its size and its files.
pub fn check_package() -> Result<(), String> {
    let listed = cargo(&["package", "-p", "yori-vt", "--locked", "--no-verify", "--allow-dirty", "--list"])?;
    let files: Vec<&str> = listed.lines().collect();
    refuse_missing_or_ghostty(&files)?;
    cargo(&["package", "-p", "yori-vt", "--locked", "--no-verify", "--allow-dirty", "--quiet"])?;
    let crate_file = target_dir()?.join("package").join(format!("yori-vt-{}.crate", env!("CARGO_PKG_VERSION")));
    let size = std::fs::metadata(&crate_file).map_err(|e| format!("reading {}: {e}", crate_file.display()))?.len();
    if size >= MAX_CRATE_BYTES {
        return Err(format!("{} is {size} bytes: crates.io takes less than {MAX_CRATE_BYTES}", crate_file.display()));
    }
    eprintln!("yori-vt packages as {} files, {size} bytes", files.len());
    Ok(())
}

/// Refuse a package without a file its build needs, or with any of
/// Ghostty's source: its Zig files or a vendored folder.
fn refuse_missing_or_ghostty(files: &[&str]) -> Result<(), String> {
    if let Some(missing) = REQUIRED.iter().find(|required| !files.contains(required)) {
        return Err(format!("yori-vt's package has no {missing}"));
    }
    if !files.iter().any(|file| file.starts_with("build/")) {
        return Err("yori-vt's package has none of the build script's modules (build/)".into());
    }
    let ghostty =
        files.iter().find(|file| file.ends_with(".zig") || file.ends_with(".zon") || file.contains("vendor/"));
    match ghostty {
        Some(file) => Err(format!("yori-vt's package holds {file}, Ghostty's source, which its build downloads")),
        None => Ok(()),
    }
}

fn cargo(args: &[&str]) -> Result<String, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = Command::new(cargo).args(args).output().map_err(|e| format!("running cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Where cargo puts the package: the target directory cargo itself says,
/// which takes in everything that moves it (`CARGO_TARGET_DIR`, cargo's
/// config, `CARGO_BUILD_TARGET_DIR`) and is absolute.
fn target_dir() -> Result<PathBuf, String> {
    let metadata = cargo(&["metadata", "--format-version", "1", "--no-deps", "--locked"])?;
    let metadata: serde_json::Value =
        serde_json::from_str(&metadata).map_err(|e| format!("reading cargo metadata: {e}"))?;
    metadata["target_directory"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| "cargo metadata says no target_directory".to_string())
}

#[cfg(test)]
mod tests;
