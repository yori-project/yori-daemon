//! Files in a machine's scratch home: folders there, a private file, and none
//! at a path.

use super::Machine;
use crate::client::{self};
use crate::wait::CHECK_TIMEOUT;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};

impl Machine {
    /// The machine has these folders (paths under its scratch home), as a
    /// person's project folders would be: made now if they aren't there.
    pub fn has_folders(&self, folders: &[&str]) -> Result<()> {
        let result = folders.iter().try_for_each(|f| {
            let path = self.in_scratch(&self.0.home.join(f).to_string_lossy())?;
            std::fs::create_dir_all(&path).with_context(|| format!("making {}", path.display()))
        });
        self.0.steps.record_now(&self.0.name, format!("has the folders {}", folders.join(", ")), result)
    }

    /// The file at `path` (which must be in this machine's scratch home) is
    /// private: only its user may read it (0600), in a folder only they may
    /// open (0700). Checks at once.
    pub fn has_private_file(&self, path: &str) -> Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        let result = self.in_scratch(path).and_then(|path| {
            let mode = |p: &Path| -> Result<u32> {
                Ok(std::fs::metadata(p).with_context(|| format!("looking at {}", p.display()))?.permissions().mode()
                    & 0o777)
            };
            let folder = path.parent().context("a file has a folder")?;
            match (mode(&path)?, mode(folder)?) {
                (0o600, 0o700) => Ok(()),
                (file, dir) => bail!("{} is {file:o} in a folder that is {dir:o}, not 600 in 700", path.display()),
            }
        });
        self.0.steps.record_now(&self.0.name, format!("has {path}, private to its user"), result)
    }

    /// Nothing is at `path` (in this machine's scratch home) any more.
    /// Removing it follows what removed it, so this waits for it (up to
    /// the usual check time).
    pub async fn has_no_file_at(&self, path: &str) -> Result<()> {
        let check = async {
            let path = self.in_scratch(path)?;
            crate::wait::poll(CHECK_TIMEOUT, || async {
                if path.symlink_metadata().is_ok() { Err(()) } else { Ok(()) }
            })
            .await
            .map_err(|()| anyhow::anyhow!("{} is still there after {}", path.display(), client::secs(CHECK_TIMEOUT)))
        };
        self.0.steps.record(&self.0.name, format!("has nothing at {path} any more"), check).await
    }

    /// `path`, if it is inside this machine's scratch home: the harness
    /// never looks anywhere else.
    fn in_scratch(&self, path: &str) -> Result<PathBuf> {
        let path = PathBuf::from(path);
        if !path.is_absolute() || !path.starts_with(&self.0.home) || path.components().any(|c| c.as_os_str() == "..") {
            bail!("{} isn't in {}'s scratch home ({})", path.display(), self.0.name, self.0.home.display());
        }
        Ok(path)
    }
}
