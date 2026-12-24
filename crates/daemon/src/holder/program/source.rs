pub(super) mod image;
mod launch;
#[cfg(all(test, target_os = "linux"))]
mod tests;

use super::{folder_of, os};
use crate::holder::checked_folder::CheckedFolder;
use anyhow::{Context as _, Result, ensure};
use image::NativeImage;
pub(crate) use launch::ExpectedLaunch;
use std::path::Path;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ProcessSnapshot {
    pub(crate) session: u32,
    pub(crate) session_started: u64,
    pub(crate) group: u32,
    pub(crate) started: u64,
    pub(crate) image: [u8; 32],
}

impl ProcessSnapshot {
    pub(crate) fn holder_check(&self) -> yori_proto::holder::checked::SourceProcessCheck {
        yori_proto::holder::checked::SourceProcessCheck {
            session: self.session,
            session_started: self.session_started,
            group: self.group,
            started: self.started,
            image: yori_proto::holder::checked::Fingerprint::read(&self.image).expect("fixed image fingerprint"),
        }
    }

    pub(crate) fn capture(session: u32) -> Result<Self> {
        let first = Self::observe(session)?;
        ensure!(first == Self::observe(session)?, "the source process changed");
        Ok(first)
    }

    fn observe(session: u32) -> Result<Self> {
        let group = os::foreground_group(session).context("the source has no foreground process")?;
        ensure!(foreground(session, group), "the source process is no longer running");
        let snapshot = Self {
            session,
            session_started: os::started(session).context("the source launch is unknown")?,
            group,
            started: os::started(group).context("the source process is unknown")?,
            image: NativeImage::capture(group)?.fingerprint(),
        };
        ensure!(foreground(session, group), "the source process changed");
        Ok(snapshot)
    }

    pub(crate) fn verify_launch(&self, expected: &ExpectedLaunch) -> Result<()> {
        let image = NativeImage::capture(self.group)?;
        ensure!(image.fingerprint() == self.image, "the destination process changed");
        expected.verify(&image)?;
        self.recheck()
    }

    pub(crate) fn recheck(&self) -> Result<()> {
        ensure!(*self == Self::capture(self.session)?, "the source process changed");
        Ok(())
    }

    pub(crate) fn folder(&self) -> Result<(String, CheckedFolder)> {
        let path = folder_of(self.session, self.group).context("the source folder is unavailable")?;
        let directory = CheckedFolder::capture(Path::new(&path))?;
        ensure!(os::folder_identity(self.group) == Some(directory.identity()), "the source folder changed");
        self.recheck()?;
        Ok((path, directory))
    }
}

pub(super) fn foreground(session: u32, group: u32) -> bool {
    os::session_of(group) == Some(session) && os::foreground_group(session) == Some(group) && os::running(group)
}
