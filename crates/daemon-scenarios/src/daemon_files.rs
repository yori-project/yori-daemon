//! The daemon's end's checks of its daemon's own files ([`DaemonChecks`]):
//! it knows them, through `yori-daemon`.

use anyhow::{Result, bail};
use std::path::Path;
use yori_scenario::DaemonChecks;

/// `yori-daemon`'s own readers of its files.
pub(crate) struct DaemonFiles;

impl DaemonChecks for DaemonFiles {
    fn holds_its_lock(&self, home: &Path, pid: u32) -> Result<()> {
        let holds = yori_daemon::lock::holder(home);
        if holds != Some(pid) {
            bail!("the daemon answering is pid {pid}, but the home's lock is held by {holds:?}");
        }
        Ok(())
    }

    fn lock_is_free(&self, home: &Path) -> Result<()> {
        if let Some(pid) = yori_daemon::lock::holder(home) {
            bail!("the home's lock is still held, by pid {pid}");
        }
        Ok(())
    }

    fn update_ended(&self, home: &Path) -> bool {
        yori_daemon::update::read(home).is_some_and(|record| record.ended.is_some())
    }

    fn update_log(&self, home: &Path) -> String {
        std::fs::read_to_string(home.join(yori_daemon::update::LOG)).unwrap_or_default()
    }

    fn build_name(&self, path: &Path) -> Result<String> {
        Ok(yori_daemon::version::build_of(path)?.build)
    }
}
