//! Deterministic packer for `yori-browser-tools-<os>-<arch>.tar.zst`.
//!
//! Reads a staged directory containing `node`, `server/`, `licences/NODE` and
//! `licences/NOTICE`, builds a sorted `MANIFEST`, writes a reproducible
//! `.tar.zst` archive (uid/gid 0, mtime 0, `MANIFEST` first), and optionally
//! checks the resulting manifest id against an expected value.

use anyhow::{Context as _, Result, ensure};
use clap::Parser;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use yori_browser_tools::check::sha256_file;
use yori_browser_tools::manifest::{Entry, FILENAME, MAX_PACKED_BYTES, Manifest, sha256_hex, validate_rel_path};

#[derive(Parser)]
#[command(name = "yori-browser-tools-pack")]
struct Cli {
    /// Directory containing `node`, `server/`, `licences/`.
    #[arg(long)]
    source: PathBuf,
    /// Destination `.tar.zst` archive path.
    #[arg(long)]
    output: PathBuf,
    /// Zstd compression level (1..=22; release builds use 19).
    #[arg(long, default_value_t = 19)]
    level: i32,
    /// Fail if the produced manifest id doesn't equal this SHA-256.
    #[arg(long)]
    expect_id: Option<String>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let mut entries = Vec::new();
    collect(&cli.source, &cli.source, &mut entries)?;
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    ensure!(!entries.is_empty(), "source directory {} has no files", cli.source.display());

    let manifest = Manifest { entries };
    let manifest_bytes = manifest.to_bytes()?;
    let id = sha256_hex(&manifest_bytes);
    if let Some(expected) = &cli.expect_id {
        ensure!(id.eq_ignore_ascii_case(expected), "packed tools id {id} doesn't match expected {expected}");
    }

    if let Some(parent) = cli.output.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = cli.output.with_extension("tar.zst.part");
    write_archive(&tmp, &cli.source, &manifest, &manifest_bytes, cli.level)?;
    let packed_size = fs::metadata(&tmp)?.len();
    ensure!(packed_size <= MAX_PACKED_BYTES, "packed size {packed_size} exceeds limit {MAX_PACKED_BYTES}");
    fs::rename(&tmp, &cli.output)?;
    println!("{id}");
    Ok(())
}

fn collect(root: &Path, current: &Path, out: &mut Vec<Entry>) -> Result<()> {
    let mut items: Vec<_> = fs::read_dir(current)?.collect::<std::io::Result<_>>()?;
    items.sort_by_key(|e| e.file_name());
    for item in items {
        collect_item(root, &item.path(), out)?;
    }
    Ok(())
}

fn collect_item(root: &Path, path: &Path, out: &mut Vec<Entry>) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(!meta.file_type().is_symlink(), "symlinks aren't allowed in browser tools: {}", path.display());
    if meta.file_type().is_dir() {
        return collect(root, path, out);
    }
    if !meta.file_type().is_file() {
        return Ok(());
    }
    let rel = path.strip_prefix(root)?.to_str().context("non-UTF-8 path")?.to_string();
    if rel == FILENAME {
        return Ok(());
    }
    validate_rel_path(&rel)?;
    out.push(Entry { sha256: sha256_file(path)?, mode: file_mode(&meta), size: meta.len(), path: rel });
    Ok(())
}

fn file_mode(meta: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if meta.permissions().mode() & 0o111 != 0 { 0o755 } else { 0o644 }
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0o644
    }
}

fn write_archive(dest: &Path, source: &Path, manifest: &Manifest, manifest_bytes: &[u8], level: i32) -> Result<()> {
    let file = File::create(dest)?;
    let mut encoder = zstd::stream::write::Encoder::new(file, level)?;
    {
        let mut tar = tar::Builder::new(&mut encoder);
        append_bytes(&mut tar, FILENAME, 0o644, manifest_bytes)?;
        for entry in &manifest.entries {
            let data = fs::read(source.join(&entry.path))?;
            append_bytes(&mut tar, &entry.path, entry.mode, &data)?;
        }
        tar.finish()?;
    }
    encoder.finish()?;
    Ok(())
}

fn append_bytes<W: std::io::Write>(tar: &mut tar::Builder<W>, path: &str, mode: u32, data: &[u8]) -> Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(data.len() as u64);
    header.set_mode(mode);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_cksum();
    tar.append_data(&mut header, path, data)?;
    Ok(())
}
