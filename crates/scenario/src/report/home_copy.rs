//! Copying a machine's home into a report within its limits: no symbolic links
//! followed, sockets skipped, big files cut to their end, and private folders
//! and files.

use super::{Limits, SkippedJson, create, make_dir};
use anyhow::Result;
use std::fs;
use std::io::{self, Read as _, Seek as _, Write as _};
use std::path::Path;

/// Copies a home into a report, within its [`Limits`]. Never follows a
/// symbolic link, and skips sockets and anything else that isn't a file
/// or a folder. Folders it makes are private (0700), files 0600.
pub(super) struct HomeCopy {
    limits: Limits,
    bytes: u64,
    entries: usize,
    pub(super) skipped: Vec<SkippedJson>,
}

impl HomeCopy {
    pub(super) fn new(limits: Limits) -> HomeCopy {
        HomeCopy { limits, bytes: 0, entries: 0, skipped: Vec::new() }
    }

    pub(super) fn skip(&mut self, rel: impl AsRef<Path>, why: String) {
        self.skipped.push(SkippedJson { path: rel.as_ref().display().to_string(), why });
    }

    pub(super) fn tree(&mut self, from: &Path, to: &Path, rel: &Path, depth: usize) {
        let entries = match fs::read_dir(from) {
            Ok(e) => e,
            Err(e) => return self.skip(rel, format!("couldn't be read: {e}")),
        };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let rel = rel.join(entry.file_name());
            let (src, dst) = (entry.path(), to.join(entry.file_name()));
            let meta = match fs::symlink_metadata(&src) {
                Ok(m) => m,
                Err(e) => {
                    self.skip(&rel, format!("couldn't be read: {e}"));
                    continue;
                }
            };
            if self.entries >= self.limits.entries {
                self.skip(&rel, format!("the copy stops after {} files and folders", self.limits.entries));
                return;
            }
            self.entries += 1;
            let kind = meta.file_type();
            if kind.is_dir() {
                if depth + 1 >= self.limits.depth {
                    self.skip(&rel, format!("folders more than {} deep aren't copied", self.limits.depth));
                } else if let Err(e) = make_dir(&dst) {
                    self.skip(&rel, format!("couldn't be copied: {e}"));
                } else {
                    self.tree(&src, &dst, &rel, depth + 1);
                }
            } else if kind.is_file() {
                self.file(&src, &dst, &rel, meta.len());
            } else if kind.is_symlink() {
                let target = fs::read_link(&src).map(|t| t.display().to_string()).unwrap_or_default();
                self.skip(&rel, format!("a symbolic link (to {target:?}), not followed"));
            } else if is_socket(&meta) {
                self.skip(&rel, "a socket".into());
            } else {
                self.skip(&rel, "not a file or a folder".into());
            }
        }
    }

    fn file(&mut self, src: &Path, dst: &Path, rel: &Path, len: u64) {
        // A daemon's logs keep their end, where a failure is.
        let log = rel.file_name().is_some_and(|n| n == "daemon.log" || n == crate::machine::starting::TIMED_LOG);
        let max = self.limits.file;
        let take = if len > max && log { max } else { len };
        if take > max {
            return self.skip(rel, format!("{len} bytes, over the {} limit for a file", size(max)));
        }
        if self.bytes + take > self.limits.home {
            return self.skip(rel, format!("{len} bytes, past the {} limit for a home", size(self.limits.home)));
        }
        match copy_tail(src, dst, take) {
            Ok(copied) => {
                self.bytes += copied;
                if copied < len {
                    self.skip(rel, format!("only its last {copied} of {len} bytes were copied"));
                }
            }
            Err(e) => self.skip(rel, format!("couldn't be copied: {e}")),
        }
    }
}

/// `4 MiB`, or `100 bytes`.
pub(super) fn size(bytes: u64) -> String {
    if bytes >= 1 << 20 && bytes.is_multiple_of(1 << 20) {
        format!("{} MiB", bytes >> 20)
    } else {
        format!("{bytes} bytes")
    }
}

fn is_socket(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt as _;
    meta.file_type().is_socket()
}

/// Copy the last `take` bytes of `src` to a new private file `dst`.
fn copy_tail(src: &Path, dst: &Path, take: u64) -> io::Result<u64> {
    let mut from = fs::File::open(src)?;
    let len = from.metadata()?.len();
    from.seek(io::SeekFrom::Start(len.saturating_sub(take)))?;
    let mut to = create(dst)?;
    let copied = io::copy(&mut from.take(take), &mut to)?;
    to.flush()?;
    Ok(copied)
}
