//! What an end checks of a daemon's own files: its lock after a restart or a
//! stop, its record of an update, and its own name for a build. The daemon's
//! end knows those files and checks them at each of those points; a run of
//! an end that doesn't checks only what the daemon says (the core's checks
//! beside each call).

use anyhow::Result;
use std::path::Path;

/// The checks an end makes of a daemon's files.
pub trait DaemonChecks: Send + Sync {
    /// After a restart: `home`'s lock is held, and by `pid`, the daemon
    /// answering at its socket.
    fn holds_its_lock(&self, home: &Path, pid: u32) -> Result<()>;

    /// After its daemon stopped: nothing holds `home`'s lock.
    fn lock_is_free(&self, home: &Path) -> Result<()>;

    /// While an update its daemon started runs: whether `home`'s record of
    /// it says it ended.
    fn update_ended(&self, home: &Path) -> bool;

    /// What the update wrote to its log in `home`, for a failure to say.
    fn update_log(&self, home: &Path) -> String;

    /// The daemon's own name for the build at `path`, as `yori holders`
    /// says the build it runs.
    fn build_name(&self, path: &Path) -> Result<String>;
}
