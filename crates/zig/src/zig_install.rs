//! Finding the pinned Zig, else installing it: `YORI_ZIG` (a Zig binary) if
//! set, else `$YORI_ZIG_PREINSTALLED/<version>/zig`, else
//! `${YORI_ZIG_ROOT:-${XDG_CACHE_HOME:-~/.cache}/yori/zig}/<version>/zig`,
//! else the pinned tarball is downloaded there, checked against its pinned
//! SHA-256, unpacked and renamed into place. `yori-vt`'s build script and
//! `yori-zig zig` both find and install it here.

use std::collections::hash_map::RandomState;
use std::env;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cache_entry::{cache_home, locked, rename_into_place, work_folder};
use crate::download::{download_bytes, download_file, offline};
use crate::unpack::unpack;
use crate::zig_pins::ZigPins;
use crate::zig_release::{MIRROR_LIST_URL, ZigServer, ZigSystem, mirror_list, servers_to_try};

/// The pinned Zig for `system` (the machine it runs on), installed if no
/// Zig is found.
pub fn zig_for(pins: &ZigPins, system: &ZigSystem) -> Result<PathBuf, String> {
    let version = &pins.version;
    if let Some(path) = env::var_os("YORI_ZIG").filter(|p| !p.is_empty()).map(PathBuf::from) {
        if !path.is_file() {
            return Err(format!("YORI_ZIG is {}, which isn't a file", path.display()));
        }
        return checked_version(path, version);
    }
    let root = zig_root()?;
    let bin = system.binary_name();
    let mut candidates = Vec::new();
    if let Some(preinstalled) = env::var_os("YORI_ZIG_PREINSTALLED").filter(|p| !p.is_empty()) {
        candidates.push(PathBuf::from(preinstalled).join(version).join(bin));
    }
    candidates.push(root.join(version).join(bin));
    if let Some(found) = candidates.iter().find(|p| p.is_file()) {
        return checked_version(found.clone(), version);
    }
    if offline() {
        let looked: Vec<String> = candidates.iter().map(|p| p.display().to_string()).collect();
        return Err(format!(
            "Zig {version} isn't installed (looked for {}), and CARGO_NET_OFFLINE is true: set YORI_ZIG to a Zig {version} binary",
            looked.join(", ")
        ));
    }
    checked_version(install(pins, system, &root)?, version)
}

/// The servers to fetch Zig's files from, in the order to try them:
/// `ZIG_MIRROR` alone, else ziglang.org's community mirrors shuffled (as it
/// asks, so no one mirror takes every first try), then ziglang.org. With no
/// list to be had, ziglang.org alone.
pub fn servers_in_order() -> Vec<ZigServer> {
    if let Some(own) = env::var("ZIG_MIRROR").ok().filter(|m| !m.is_empty()) {
        return servers_to_try(Vec::new(), Some(own));
    }
    let mirrors = match download_bytes(MIRROR_LIST_URL) {
        Ok(text) => mirror_list(&String::from_utf8_lossy(&text)),
        Err(e) => {
            eprintln!("no list of Zig's mirrors ({e}): trying ziglang.org alone");
            Vec::new()
        }
    };
    let order = RandomState::new();
    let mut shuffled = mirrors;
    shuffled.sort_by_cached_key(|mirror| order.hash_one(mirror));
    servers_to_try(shuffled, None)
}

fn zig_root() -> Result<PathBuf, String> {
    match env::var_os("YORI_ZIG_ROOT").filter(|r| !r.is_empty()) {
        Some(root) => Ok(PathBuf::from(root)),
        None => Ok(cache_home()?.join("yori").join("zig")),
    }
}

/// Install the pinned Zig into `root`, under its lock, checking again once
/// the lock is held, since another build may have installed it meanwhile.
fn install(pins: &ZigPins, system: &ZigSystem, root: &Path) -> Result<PathBuf, String> {
    let version = &pins.version;
    let _lock = locked(&root.join(format!("{version}.lock")))?;
    let bin = system.binary_name();
    let dest = root.join(version);
    if dest.join(bin).is_file() {
        return Ok(dest.join(bin));
    }
    let want = pins.sha256(&system.checksum_key())?;
    let tarball = system.tarball(version);
    let work = work_folder(root, version, "download")?;
    let fetched = fetch_tarball(version, &tarball, &want, &work.join(&tarball))
        .and_then(|()| unpack(&work.join(&tarball), &work.join("zig")))
        .and_then(|()| rename_into_place(&work.join("zig"), &dest, |d| d.join(bin).is_file()));
    let _ = std::fs::remove_dir_all(&work);
    fetched?;
    eprintln!("installed Zig {version} in {}", dest.display());
    Ok(dest.join(bin))
}

/// Download `tarball` into `to` from the first server whose copy has the
/// pinned SHA-256: a server can make a try fail, never pass other bytes.
fn fetch_tarball(version: &str, tarball: &str, want: &str, to: &Path) -> Result<(), String> {
    let mut tries = Vec::new();
    for server in servers_in_order() {
        let url = server.url(version, tarball);
        eprintln!("downloading Zig {version} from {url}");
        let failed = match download_file(&url, to) {
            Ok(got) if got == want => return Ok(()),
            Ok(got) => format!("{url} sent a tarball whose SHA-256 is {got}, not the pinned {want}"),
            Err(e) => e,
        };
        eprintln!("{failed}: trying the next server");
        tries.push(failed);
    }
    Err(format!("no server had Zig {version} ({tarball}): {}", tries.join("; ")))
}

fn checked_version(zig: PathBuf, version: &str) -> Result<PathBuf, String> {
    let out = Command::new(&zig).arg("version").output().map_err(|e| format!("running {}: {e}", zig.display()))?;
    let found = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if found != version {
        return Err(format!("{} is Zig {found}, but the pins name {version}", zig.display()));
    }
    Ok(zig)
}
