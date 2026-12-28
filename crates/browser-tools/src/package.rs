//! Streaming, manifest-first unpacker for `yori-browser-tools-*.tar.zst`.

use crate::manifest::{
    Entry, FILENAME, MAX_MANIFEST_BYTES, MAX_PACKED_BYTES, MAX_UNPACKED_BYTES, Manifest, sha256_hex, validate_rel_path,
};
use anyhow::{Context as _, Result, bail, ensure};
use ruzstd::decoding::StreamingDecoder;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use tar::{Archive, EntryType};

/// Unpack a `.tar.zst` stream into an empty directory `dest`, refusing
/// anything whose `MANIFEST` doesn't hash to `expected_id` or whose files
/// differ in any byte, size, mode, count or path.
pub fn unpack_zstd<R: Read>(reader: R, expected_id: &str, dest: &Path) -> Result<Manifest> {
    let mut bounded = BoundedReader::new(reader, MAX_PACKED_BYTES);
    let decoder = StreamingDecoder::new(&mut bounded).context("reading zstd browser tools stream")?;
    let mut archive = Archive::new(BoundedReader::new(decoder, MAX_UNPACKED_BYTES + (8 << 20)));
    let mut entries = archive.entries().context("reading tar browser tools entries")?;

    let manifest = read_first_manifest(&mut entries, expected_id, dest)?;
    let expected: BTreeMap<&str, &Entry> = manifest.entries.iter().map(|e| (e.path.as_str(), e)).collect();
    let mut seen = BTreeSet::new();
    let mut total_unpacked: u64 = 0;

    for raw in entries {
        let mut entry = raw.context("reading tar entry")?;
        let size = unpack_one_entry(&mut entry, &expected, &mut seen, dest)?;
        total_unpacked = total_unpacked
            .checked_add(size)
            .filter(|&sum| sum <= MAX_UNPACKED_BYTES)
            .context("unpacked browser tools exceed size limit")?;
    }

    ensure!(seen.len() == expected.len(), "browser tools package is missing files");
    // Drain any trailing bytes so a truncated/oversized stream is detected.
    let mut tail = [0u8; 64];
    while bounded.read(&mut tail)? > 0 {}
    Ok(manifest)
}

fn unpack_one_entry<R: Read>(
    entry: &mut tar::Entry<'_, R>,
    expected: &BTreeMap<&str, &Entry>,
    seen: &mut BTreeSet<String>,
    dest: &Path,
) -> Result<u64> {
    let rel = entry_path(entry)?;
    ensure!(entry.header().entry_type() == EntryType::Regular, "disallowed entry type for {rel:?}");
    let Some(spec) = expected.get(rel.as_str()) else {
        bail!("unexpected file in browser tools package: {rel:?}");
    };
    ensure!(seen.insert(rel), "duplicate file in browser tools package: {:?}", spec.path);
    extract_checked(entry, spec, dest)?;
    Ok(spec.size)
}

fn read_first_manifest<R: Read>(entries: &mut tar::Entries<'_, R>, expected_id: &str, dest: &Path) -> Result<Manifest> {
    let first = entries.next().context("empty browser tools package")??;
    let rel = entry_path(&first)?;
    ensure!(rel == FILENAME, "first entry in browser tools package must be {FILENAME}, got {rel:?}");
    ensure!(first.header().entry_type() == EntryType::Regular, "{FILENAME} must be a regular file");
    let size = first.header().size().context("reading MANIFEST size")?;
    ensure!(size <= MAX_MANIFEST_BYTES, "{FILENAME} exceeds {MAX_MANIFEST_BYTES} bytes");
    let mut bytes = Vec::with_capacity(size as usize);
    first.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == size, "truncated {FILENAME}");
    let got_id = sha256_hex(&bytes);
    ensure!(
        got_id.eq_ignore_ascii_case(expected_id),
        "browser tools manifest id {got_id} doesn't match expected {expected_id}"
    );
    let manifest = Manifest::parse(&bytes)?;
    fs::write(dest.join(FILENAME), &bytes).context("writing MANIFEST")?;
    set_mode(&dest.join(FILENAME), 0o644)?;
    Ok(manifest)
}

fn extract_checked<R: Read>(entry: &mut tar::Entry<'_, R>, spec: &Entry, dest: &Path) -> Result<()> {
    let header_size = entry.header().size().context("reading entry size")?;
    ensure!(
        header_size == spec.size,
        "size mismatch for {:?}: header {header_size}, manifest {}",
        spec.path,
        spec.size
    );
    let out_path = dest.join(&spec.path);
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let mut file = File::create(&out_path).with_context(|| format!("creating {}", out_path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 32 << 10];
    let mut written: u64 = 0;
    loop {
        let n = entry.read(&mut buf)?;
        if n == 0 {
            break;
        }
        written += n as u64;
        ensure!(written <= spec.size, "entry {:?} exceeded declared size", spec.path);
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
    }
    ensure!(written == spec.size, "truncated entry {:?}", spec.path);
    let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    ensure!(got == spec.sha256, "hash mismatch for {:?}: got {got}, expected {}", spec.path, spec.sha256);
    file.sync_all()?;
    drop(file);
    set_mode(&out_path, spec.mode)?;
    Ok(())
}

fn entry_path<R: Read>(entry: &tar::Entry<'_, R>) -> Result<String> {
    let path = entry.path().context("reading tar entry path")?;
    let s = path.to_str().context("non-UTF-8 path in browser tools package")?;
    let s = s.strip_prefix("./").unwrap_or(s);
    if s != FILENAME {
        validate_rel_path(s)?;
    }
    Ok(s.to_string())
}

fn set_mode(path: &Path, mode: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .with_context(|| format!("setting mode on {}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

struct BoundedReader<R> {
    inner: R,
    limit: u64,
    read: u64,
}

impl<R> BoundedReader<R> {
    fn new(inner: R, limit: u64) -> BoundedReader<R> {
        BoundedReader { inner, limit, read: 0 }
    }
}

impl<R: Read> Read for BoundedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read = self.read.saturating_add(n as u64);
        if self.read > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("browser tools package exceeds {} bytes", self.limit),
            ));
        }
        Ok(n)
    }
}
