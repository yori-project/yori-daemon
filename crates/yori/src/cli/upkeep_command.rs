//! Keeping this machine's yori current: `yori restart`, `update`,
//! `holders`, `stop` and `check-install`.

use super::On;
use crate::machines::Target;
use crate::{check_install, restart, stop, update};
use anyhow::{Result, bail};
use clap::Subcommand;
use std::path::PathBuf;
use yori_install_folders::check::Asked;

/// The commands that keep this machine's yori current.
#[derive(Subcommand)]
pub(crate) enum UpkeepCommand {
    /// Restart the daemon onto this build, keeping every terminal running.
    /// The running daemon refuses a build that doesn't speak a running
    /// holder's protocol or read a file it reads, naming what blocks it.
    Restart {
        /// Accepted as older releases' installers say it: the running
        /// daemon refuses whatever would lose terminals or files all the same.
        #[arg(long)]
        force: bool,
        /// Only say whether the running daemon would hand over to this build.
        #[arg(long)]
        check: bool,
    },
    /// Update yori to a release (the latest unless a version is given):
    /// fetched, checked by its signature, put in place of this one, and the
    /// daemon restarted onto it keeping every terminal.
    Update(UpdateArgs),
    /// List the holders (the processes that keep programs running across
    /// daemon restarts) and which one is current.
    Holders {
        #[command(flatten)]
        on: On,
    },
    /// Stop this machine's daemon, leaving every terminal running in its holder.
    Stop,
    /// Say whether installing this yori into INSTALL_FOLDER may go ahead,
    /// with this environment's YORI_HOME and HOME. Nothing is written and
    /// no daemon is asked.
    #[command(hide = true)]
    CheckInstall {
        /// The folders given are your real setup, not a trial install:
        /// install there even outside the defaults (a relative or empty
        /// folder is still refused)
        #[arg(long)]
        real: bool,
        #[arg(value_name = "INSTALL_FOLDER")]
        install_folder: PathBuf,
    },
}

/// `yori update`'s arguments.
#[derive(clap::Args)]
pub(crate) struct UpdateArgs {
    /// The release to install, as major.minor.patch (0.2.0).
    version: Option<String>,
    /// Install it even if it is older than the running daemon, or the
    /// same version (whose daemon can't take over terminals of a newer
    /// generation: they keep running, but it can't show them).
    #[arg(long)]
    force: bool,
    /// Write how it ended to this file (`update.json`): set by the
    /// daemon that started it (`Update`).
    #[arg(long, hide = true, value_name = "FILE")]
    report: Option<PathBuf>,
    /// Only print the latest release's version, once its signature is
    /// checked: nothing is installed. What this machine's daemon runs
    /// to learn of a new release.
    #[arg(long, conflicts_with_all = ["version", "force", "report", "on", "real"])]
    check: bool,
    /// The folders given are your real setup, not a trial install: install
    /// there even outside the defaults (a relative or empty folder is still
    /// refused)
    #[arg(long, conflicts_with = "on")]
    real: bool,
    #[command(flatten)]
    on: On,
}

impl UpkeepCommand {
    /// Run it.
    pub(crate) async fn run(self, dials: &yori_client::Dials) -> Result<()> {
        match self {
            UpkeepCommand::Restart { force, check } => restart::run(force, check).await,
            UpkeepCommand::Update(asked) => asked.run(dials).await,
            UpkeepCommand::Holders { on } => restart::holders(&Target::of(on.on.as_deref()).await?, dials).await,
            UpkeepCommand::Stop => stop::run().await,
            UpkeepCommand::CheckInstall { real, install_folder } => check_install::run(&install_folder, asked(real)),
        }
    }
}

impl UpdateArgs {
    /// Check for the latest release, update another machine, or update
    /// this one.
    async fn run(self, dials: &yori_client::Dials) -> Result<()> {
        match self {
            UpdateArgs { check: true, .. } => update::check().await,
            UpdateArgs { version, force, report, on, real, .. } => match on.on.as_deref() {
                Some(who) if !force && report.is_none() => update::on(who, version, dials).await,
                Some(_) => bail!("--force and --report are for this machine's own update: not with --on"),
                None => update::run(version.as_deref(), force, asked(real), report.as_deref()).await,
            },
        }
    }
}

/// `--real`: the person says the folders given are their real ones.
fn asked(real: bool) -> Asked {
    if real { Asked::Real } else { Asked::Decide }
}
