//! Cargo watches the native build directory and the submodule's Git refs
//! recursively. A fresh checkout changes even empty directories' times.
//! Regular tracked sources are already handled by ci-mtimes.

use crate::git_watch;
use crate::sha256::Sha256Stream;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const STAMP: &str = "target/release/build/yori-watched-times.json";
type Snapshot = BTreeMap<PathBuf, (String, SystemTime)>;

pub fn record_watches() -> Result<(), String> {
    record(Path::new(STAMP), current()?).map_err(|e| format!("recording native inputs: {e}"))
}

pub fn restore_watches() -> Result<(), String> {
    restore(Path::new(STAMP), current()?).map_err(|e| format!("restoring native inputs: {e}"))
}

fn current() -> Result<Snapshot, String> {
    let mut paths = git_watch::watched_paths(&Path::new("vendor/ghostty").canonicalize().map_err(|e| e.to_string())?)?;
    paths.push(PathBuf::from("crates/vt/build"));
    snapshot(&paths).map_err(|e| format!("reading native inputs: {e}"))
}

fn snapshot(paths: &[PathBuf]) -> io::Result<Snapshot> {
    let mut inputs = BTreeMap::new();
    for path in paths {
        visit(path, &mut inputs)?;
    }
    Ok(inputs)
}

fn visit(path: &Path, inputs: &mut Snapshot) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let mut hash = Sha256Stream::default();
    if metadata.is_dir() {
        hash.update(b"directory");
        let mut children = fs::read_dir(path)?.map(|e| e.map(|e| e.path())).collect::<io::Result<Vec<_>>>()?;
        children.sort();
        for child in children {
            visit(&child, inputs)?;
            hash.update(child.as_os_str().as_encoded_bytes());
            hash.update(&[0]);
            hash.update(inputs[&child].0.as_bytes());
        }
    } else if metadata.is_symlink() {
        // The Zig modules themselves are tracked files elsewhere in the checkout.
        hash.update(b"link");
        hash.update(fs::read_link(path)?.as_os_str().as_encoded_bytes());
    } else {
        hash.update(b"file");
        hash.update(&fs::read(path)?);
    }
    inputs.insert(path.into(), (hash.finish(), metadata.modified()?));
    Ok(())
}

fn record(stamp: &Path, inputs: Snapshot) -> io::Result<()> {
    fs::write(stamp, serde_json::to_vec(&inputs)?)
}

fn restore(stamp: &Path, inputs: Snapshot) -> io::Result<()> {
    let bytes = match fs::read(stamp) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let saved: Snapshot = serde_json::from_slice(&bytes)?;
    // Only the current checkout chooses paths. A cached name cannot select a file.
    for (path, (digest, _)) in inputs {
        if let Some((prior, modified)) = saved.get(&path)
            && *prior == digest
            && !path.is_symlink()
        {
            File::open(path)?.set_modified(*modified)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
