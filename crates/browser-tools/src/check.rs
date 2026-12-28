//! Full-directory verification of unpacked browser tools against `MANIFEST`
//! and `expected_id`.

use crate::manifest::{FILENAME, MAX_MANIFEST_BYTES, Manifest, sha256_hex};
use anyhow::{Context as _, Result, bail, ensure};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;

/// Check every file inside `dir` against `dir/MANIFEST` (whose hash must be
/// `expected_id`), refusing missing, extra, changed or symlinked files.
pub fn verify_dir(dir: &Path, expected_id: &str) -> Result<Manifest> {
    let manifest_path = dir.join(FILENAME);
    let meta = fs::symlink_metadata(&manifest_path).with_context(|| format!("reading {}", manifest_path.display()))?;
    ensure!(meta.file_type().is_file(), "{FILENAME} isn't a regular file");
    ensure!(meta.len() <= MAX_MANIFEST_BYTES, "{FILENAME} exceeds {MAX_MANIFEST_BYTES} bytes");
    let bytes = fs::read(&manifest_path)?;
    let got_id = sha256_hex(&bytes);
    ensure!(got_id.eq_ignore_ascii_case(expected_id), "manifest id {got_id} doesn't match expected {expected_id}");
    let manifest = Manifest::parse(&bytes)?;

    let mut actual_files = BTreeSet::new();
    collect_files(dir, dir, &mut actual_files)?;

    let mut expected_files = BTreeSet::new();
    for entry in &manifest.entries {
        expected_files.insert(entry.path.clone());
        ensure!(actual_files.contains(&entry.path), "missing file {:?}", entry.path);
        let full = dir.join(&entry.path);
        let fmeta = fs::symlink_metadata(&full)?;
        ensure!(fmeta.file_type().is_file(), "{:?} isn't a regular file", entry.path);
        ensure!(fmeta.len() == entry.size, "size changed for {:?}", entry.path);
        let got_hash = sha256_file(&full)?;
        ensure!(got_hash == entry.sha256, "bytes changed for {:?}", entry.path);
    }

    if let Some(extra) = actual_files.difference(&expected_files).next() {
        bail!("unexpected extra file in browser tools: {extra:?}");
    }
    Ok(manifest)
}

fn collect_files(root: &Path, current: &Path, out: &mut BTreeSet<String>) -> Result<()> {
    for entry in fs::read_dir(current).with_context(|| format!("listing {}", current.display()))? {
        collect_one(root, &entry?.path(), out)?;
    }
    Ok(())
}

fn collect_one(root: &Path, path: &Path, out: &mut BTreeSet<String>) -> Result<()> {
    let ftype = fs::symlink_metadata(path)?.file_type();
    if ftype.is_symlink() {
        bail!("unexpected symbolic link in browser tools: {}", path.display());
    }
    if ftype.is_dir() {
        return collect_files(root, path, out);
    }
    if !ftype.is_file() {
        bail!("unexpected special file in browser tools: {}", path.display());
    }
    let rel = path.strip_prefix(root).context("relative path")?.to_str().context("non-UTF-8 path in browser tools")?;
    if rel != FILENAME {
        out.insert(rel.to_string());
    }
    Ok(())
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 << 10];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
