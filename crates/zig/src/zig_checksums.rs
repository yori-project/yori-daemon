//! `yori-zig zig-checksums VERSION`: the lines for `zig.env`, so the
//! pins rest on the Zig Software Foundation's signing key, not on whichever
//! server answered (Zig's
//! signatures). For each pinned system: the tarball and its `.minisig`
//! downloaded, the signature verified against Zig's key and its trusted
//! comment's `file:` against the tarball's name, the tarball hashed, and
//! ziglang.org's index required to agree.

use std::fs;
use std::path::Path;

use minisign_verify::{PublicKey, Signature};
use serde_json::Value;

use crate::download::{download_bytes, download_file};
use crate::zig_install::servers_in_order;
use crate::zig_release::{ZigServer, ZigSystem};

/// The Zig Software Foundation's minisign key, copied from
/// <https://ziglang.org/download/> ("Files are signed with minisign using
/// this public key").
const ZIG_PUBLIC_KEY: &str = "RWSGOq2NVecA2UPNdBUZykf1CCb147pkmdtYxgb3Ti+JO/wCYvhbAb/U";

/// ziglang.org's list of every release's downloads and their SHA-256s.
const INDEX_URL: &str = "https://ziglang.org/download/index.json";

/// The systems Zig is pinned for, in `std::env::consts`' words, in the
/// order `zig.env` lists them.
const PINNED_SYSTEMS: [(&str, &str); 6] = [
    ("x86_64", "linux"),
    ("aarch64", "linux"),
    ("x86_64", "macos"),
    ("aarch64", "macos"),
    ("x86_64", "windows"),
    ("aarch64", "windows"),
];

/// Print `zig.env`'s lines for `version`, only once every tarball is
/// verified.
pub fn print_zig_lines(version: &str) -> Result<(), String> {
    let index: Value =
        serde_json::from_slice(&download_bytes(INDEX_URL)?).map_err(|e| format!("reading {INDEX_URL}: {e}"))?;
    let key = PublicKey::from_base64(ZIG_PUBLIC_KEY).map_err(|e| format!("Zig's public key: {e}"))?;
    let servers = servers_in_order();
    let folder = std::env::temp_dir().join(format!("yori-zig-{}", std::process::id()));
    fs::create_dir_all(&folder).map_err(|e| format!("creating {}: {e}", folder.display()))?;
    let lines = PINNED_SYSTEMS.iter().try_fold(vec![format!("ZIG_VERSION={version}")], |mut lines, (arch, os)| {
        let system = ZigSystem::new(arch, os)?;
        let tarball = system.tarball(version);
        let sha256 = signed_tarball_sha256(&key, &servers, version, &tarball, &folder.join(&tarball))?;
        index_agrees(&index, version, &format!("{arch}-{os}"), &tarball, &sha256)?;
        lines.push(format!("{}={sha256}", system.checksum_key()));
        Ok::<_, String>(lines)
    });
    let _ = fs::remove_dir_all(&folder);
    println!("{}", lines?.join("\n"));
    Ok(())
}

/// The SHA-256 of `tarball` from the first server whose copy is signed by
/// `key` as that tarball.
fn signed_tarball_sha256(
    key: &PublicKey,
    servers: &[ZigServer],
    version: &str,
    tarball: &str,
    to: &Path,
) -> Result<String, String> {
    let mut tries = Vec::new();
    for server in servers {
        let url = server.url(version, tarball);
        eprintln!("downloading {url}");
        let fetched = download_file(&url, to).and_then(|sha256| {
            let signature = download_bytes(&server.url(version, &format!("{tarball}.minisig")))?;
            let bytes = fs::read(to).map_err(|e| format!("reading {}: {e}", to.display()))?;
            verify_signed(key, &bytes, &String::from_utf8_lossy(&signature), tarball)?;
            Ok(sha256)
        });
        match fetched {
            Ok(sha256) => return Ok(sha256),
            Err(e) => {
                eprintln!("{url}: {e}: trying the next server");
                tries.push(format!("{url}: {e}"));
            }
        }
    }
    Err(format!("no server had {tarball} signed by Zig's key: {}", tries.join("; ")))
}

/// `bytes` are signed by `key` (a minisign signature, `signature`) and the
/// trusted comment names them as `tarball`, so an older signed tarball
/// can't be passed off as the one asked for.
fn verify_signed(key: &PublicKey, bytes: &[u8], signature: &str, tarball: &str) -> Result<(), String> {
    let signature = Signature::decode(signature).map_err(|e| format!("reading {tarball}'s signature: {e}"))?;
    key.verify(bytes, &signature, false).map_err(|e| format!("{tarball}'s signature doesn't verify: {e}"))?;
    let comment = signature.trusted_comment();
    let named = comment.split('\t').find_map(|field| field.strip_prefix("file:"));
    if named != Some(tarball) {
        return Err(format!("{tarball}'s signature is for another file (its trusted comment: {comment})"));
    }
    Ok(())
}

/// ziglang.org's index lists `tarball` for `system` with the SHA-256 found.
fn index_agrees(index: &Value, version: &str, system: &str, tarball: &str, sha256: &str) -> Result<(), String> {
    let entry = &index[version][system];
    let (listed_url, listed_sha256) = (entry["tarball"].as_str(), entry["shasum"].as_str());
    let (Some(listed_url), Some(listed_sha256)) = (listed_url, listed_sha256) else {
        return Err(format!("ziglang.org's index has no {system} download of Zig {version}"));
    };
    if !listed_url.ends_with(&format!("/{tarball}")) {
        return Err(format!("ziglang.org's index lists {listed_url} for {system}, not {tarball}"));
    }
    if listed_sha256 != sha256 {
        return Err(format!(
            "ziglang.org's index says {tarball}'s SHA-256 is {listed_sha256}; the signed download's is {sha256}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
