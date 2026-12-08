//! The daemon's end's placing of a machine's build ([`PlacesBuilds`]): one
//! copy of `yori` for the run, in `yori-daemon`'s format, which every
//! machine's home links to, as if a daemon of that build had already run
//! there. Hashing and copying a debug `yori` in every fresh home made
//! daemons on a busy machine slow to listen, and a run a tenth slower and
//! more ("Sharing a build").

use anyhow::Result;
use std::path::Path;
use yori_daemon::holder::builds::Shared;
use yori_scenario::{PlacesBuilds, Preparing, target_dir};

/// The run's one copy of `yori`, shared by its machines' homes.
pub(crate) struct SharedBuild;

impl PlacesBuilds for SharedBuild {
    fn place(&self, bin: &Path, home: &Path) -> Result<()> {
        shared(bin)?.place(home)
    }
}

/// `bin`'s build's copy in `home`'s `builds/`, as [`SharedBuild`] places it:
/// which build it is.
pub(crate) async fn shared_copy(bin: &Path, home: &Path) -> Result<yori_proto::BuildInfo> {
    let (bin, home) = (bin.to_path_buf(), home.to_path_buf());
    let _preparing = Preparing::begin();
    tokio::task::spawn_blocking(move || {
        let shared = shared(&bin)?;
        shared.place(&home)?;
        Ok(shared.build().clone())
    })
    .await?
}

/// The one copy of `bin` made for this process, under the target dir and
/// removed when it exits.
fn shared(bin: &Path) -> Result<std::sync::Arc<Shared>> {
    Shared::for_this_process(&target_dir().join("scenario-builds"), bin)
}
