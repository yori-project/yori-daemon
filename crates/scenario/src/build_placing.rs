//! How an end puts a machine's `yori` in its home before its daemon starts. The
//! daemon's end links one copy, made once for the run, in the daemon's format,
//! so a daemon starting there copies nothing: measured, a run without it took a
//! tenth more and more. An end that doesn't know the format places nothing, and
//! each daemon copies its own, as a person's does.

use anyhow::Result;
use std::path::Path;

/// How an end places a machine's build.
pub trait PlacesBuilds: Send + Sync {
    /// Put `bin`'s build in `home` as a daemon of it starting there would
    /// find it. Blocking: it may read, hash and copy a whole binary.
    fn place(&self, bin: &Path, home: &Path) -> Result<()>;
}
