//! The `MANIFEST` file at the start of every browser tools package and inside
//! every unpacked folder. Its SHA-256 is the package's `tools_id`.

use crate::pins::is_sha256_hex;
use anyhow::{Context as _, Result, bail, ensure};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeSet;

pub const FILENAME: &str = "MANIFEST";
pub const HEADER: &str = "yori-browser-tools-manifest 1";

/// Limits enforced by both the packer and the unpacker (Design T10h.2).
pub const MAX_PACKED_BYTES: u64 = 45 << 20;
pub const MAX_UNPACKED_BYTES: u64 = 180 << 20;
pub const MAX_FILES: usize = 1_000;
pub const MAX_MANIFEST_BYTES: u64 = 256 << 10;

/// One regular file listed in `MANIFEST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub sha256: String,
    pub mode: u32,
    pub size: u64,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub entries: Vec<Entry>,
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Manifest> {
        ensure!(bytes.len() as u64 <= MAX_MANIFEST_BYTES, "manifest exceeds {MAX_MANIFEST_BYTES} bytes");
        let text = std::str::from_utf8(bytes).context("manifest isn't UTF-8")?;
        let mut lines = text.lines();
        ensure!(lines.next() == Some(HEADER), "unsupported manifest header");
        let mut entries = Vec::new();
        let mut seen = BTreeSet::new();
        let mut total_bytes: u64 = 0;
        let mut prev_path: Option<String> = None;
        for line in lines {
            ensure!(!line.is_empty(), "blank line in manifest");
            let entry = parse_line(line)?;
            if let Some(prev) = &prev_path {
                ensure!(entry.path > *prev, "manifest entries aren't strictly sorted at {:?}", entry.path);
            }
            ensure!(seen.insert(entry.path.clone()), "duplicate manifest entry {:?}", entry.path);
            total_bytes = total_bytes
                .checked_add(entry.size)
                .filter(|&sum| sum <= MAX_UNPACKED_BYTES)
                .context("manifest unpacked size exceeds limit")?;
            prev_path = Some(entry.path.clone());
            entries.push(entry);
            ensure!(entries.len() <= MAX_FILES, "manifest lists more than {MAX_FILES} files");
        }
        Ok(Manifest { entries })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut sorted = self.entries.clone();
        sorted.sort_by(|a, b| a.path.cmp(&b.path));
        ensure!(sorted.len() <= MAX_FILES, "more than {MAX_FILES} files");
        let mut out = String::from(HEADER);
        out.push('\n');
        let mut total_bytes: u64 = 0;
        let mut prev: Option<&str> = None;
        for entry in &sorted {
            validate_rel_path(&entry.path)?;
            ensure!(is_sha256_hex(&entry.sha256), "invalid sha256 for {:?}", entry.path);
            ensure!(entry.mode == 0o644 || entry.mode == 0o755, "invalid mode {:o} for {:?}", entry.mode, entry.path);
            if let Some(last) = prev {
                ensure!(entry.path.as_str() > last, "duplicate path {:?}", entry.path);
            }
            total_bytes = total_bytes
                .checked_add(entry.size)
                .filter(|&sum| sum <= MAX_UNPACKED_BYTES)
                .context("unpacked size exceeds limit")?;
            prev = Some(&entry.path);
            out.push_str(&format!(
                "{} {:04o} {} {}\n",
                entry.sha256.to_ascii_lowercase(),
                entry.mode,
                entry.size,
                entry.path
            ));
        }
        let bytes = out.into_bytes();
        ensure!(bytes.len() as u64 <= MAX_MANIFEST_BYTES, "manifest exceeds {MAX_MANIFEST_BYTES} bytes");
        Ok(bytes)
    }

    pub fn id(&self) -> Result<String> {
        Ok(sha256_hex(&self.to_bytes()?))
    }
}

fn parse_line(line: &str) -> Result<Entry> {
    let mut parts = line.splitn(4, ' ');
    let (Some(sha), Some(mode_str), Some(size_str), Some(path)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("malformed manifest line: {line:?}");
    };
    ensure!(is_sha256_hex(sha), "bad sha256 in manifest: {sha:?}");
    let mode = u32::from_str_radix(mode_str, 8).with_context(|| format!("bad mode {mode_str:?}"))?;
    ensure!(mode == 0o644 || mode == 0o755, "disallowed file mode {mode_str:?}");
    let size: u64 = size_str.parse().with_context(|| format!("bad size {size_str:?}"))?;
    validate_rel_path(path)?;
    Ok(Entry { sha256: sha.to_ascii_lowercase(), mode, size, path: path.into() })
}

/// Only normalized relative paths beneath the package root, never `MANIFEST`,
/// never absolute, never `..`, never backslashes or control characters.
pub fn validate_rel_path(path: &str) -> Result<()> {
    ensure!(!path.is_empty() && path != FILENAME, "invalid package path {path:?}");
    ensure!(!path.starts_with('/') && !path.ends_with('/'), "invalid package path {path:?}");
    ensure!(!path.bytes().any(|b| b == b'\\' || b < 0x20 || b == 0x7f), "invalid characters in path {path:?}");
    for segment in path.split('/') {
        ensure!(!segment.is_empty() && segment != "." && segment != "..", "unsafe path segment in {path:?}");
    }
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}
