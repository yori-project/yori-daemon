//! The processes `yori` runs in the foreground: this machine's daemon and
//! a holder; and `yori relay`, which says where the relay went.

use crate::home;
use anyhow::{Result, bail};
use clap::Subcommand;
use std::ffi::OsString;
use std::path::PathBuf;

/// What `yori relay` says: the relay is a program of its own, and runs as
/// `yori relay` did.
const RELAY_MOVED: &str = "the relay is its own program now, yori-relay, released at \
                           https://github.com/yori-project/yori-relay/releases: run yori-relay with the same \
                           arguments, and it uses this relay's key (so its pin) where yori relay kept it";

/// `yori daemon`'s arguments.
#[derive(clap::Args)]
pub(crate) struct DaemonArgs {
    /// Wait for the daemon handing over to exit first (`yori restart` starts it so).
    #[arg(long, hide = true)]
    after_handover: bool,
    /// Its service manager starts it (the user unit or launch agent
    /// `yori connect` writes): `yori restart` restarts it in place, in
    /// the same process, which the manager keeps tracking.
    #[arg(long, hide = true)]
    service: bool,
    /// Restarted in place: what the image before carried across the
    /// exec (`lock=3,socket=4,core=0`). Set only by that image.
    #[arg(long, hide = true, value_name = "CARRIED", conflicts_with = "after_handover", requires = "installed")]
    pub(crate) in_place: Option<String>,
    /// Restarted in place: the binary the first image was started from.
    #[arg(long, hide = true, value_name = "PATH", requires = "in_place")]
    installed: Option<PathBuf>,
}

impl DaemonArgs {
    /// Run this machine's daemon: fresh, after a handover, or restarted in
    /// place with what `crossed` the exec.
    pub(crate) async fn run(self, crossed: Option<Result<home::Crossed>>, dials: &yori_client::Dials) -> Result<()> {
        let DaemonArgs { after_handover, service, installed, .. } = self;
        let start = match (crossed, installed) {
            (Some(crossed), Some(installed)) => home::Start::InPlace(crossed?, installed),
            (Some(_), None) => bail!("--in-place needs --installed"),
            (None, _) if after_handover => home::Start::AfterHandover,
            (None, _) => home::Start::Fresh,
        };
        home::run_daemon(start, service, dials.networks.clone()).await
    }
}

/// The processes other than the daemon that `yori` runs in the foreground,
/// and `yori relay`.
#[derive(Subcommand)]
pub(crate) enum ProcessCommand {
    // Hidden from `yori help`, and described nowhere (a doc comment here
    // would be `yori help relay`'s): it only says where the relay went,
    // whatever it is given, `--help` too.
    #[command(hide = true, disable_help_flag = true)]
    Relay {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, value_name = "ARGUMENTS")]
        _given: Vec<OsString>,
    },
    /// Run a holder (started by the daemon, never by hand).
    #[command(hide = true)]
    Holder(HolderArgs),
    /// Run the virtual microphone helper (started by the daemon, never by hand).
    #[command(hide = true)]
    Mic(MicArgs),
}

/// `yori mic`'s arguments.
#[derive(clap::Args)]
pub(crate) struct MicArgs {
    #[arg(long)]
    home: PathBuf,
}

/// `yori holder`'s arguments.
#[derive(clap::Args)]
pub(crate) struct HolderArgs {
    #[arg(long)]
    home: PathBuf,
    #[arg(long)]
    build: String,
    /// It was started in a delegated systemd scope: one cgroup per terminal.
    #[arg(long)]
    cgroup: bool,
    /// Why it wasn't (then each program gets RLIMIT_NPROC).
    #[arg(long)]
    no_cgroup_because: Option<String>,
    /// Each terminal's process cap: only ever lowered (tests).
    #[arg(long, default_value_t = yori_daemon::platform::limits::PROCESS_CAP)]
    process_cap: u32,
}

impl ProcessCommand {
    /// Run it.
    pub(crate) async fn run(self) -> Result<()> {
        match self {
            ProcessCommand::Relay { .. } => bail!(RELAY_MOVED),
            ProcessCommand::Holder(holder) => holder.run().await,
            ProcessCommand::Mic(mic) => yori_daemon::mic::helper::run_helper(mic.home).await,
        }
    }
}

impl HolderArgs {
    /// Run the holder, limiting each terminal's processes as it was started to.
    async fn run(self) -> Result<()> {
        let HolderArgs { home, build, cgroup, no_cgroup_because, process_cap } = self;
        let cgroup = match (cgroup, no_cgroup_because) {
            (true, _) => Ok(()),
            (false, Some(why)) => Err(why),
            (false, None) => Err("it wasn't started in a systemd scope of its own".into()),
        };
        let limiting = yori_daemon::holder::Limiting { cap: process_cap, cgroup };
        yori_daemon::holder::run_process(&home, yori_version::stamped!(), &build, limiting).await
    }
}
