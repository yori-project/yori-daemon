//! The daemon's end of the scenario harness: what only this workspace's daemon,
//! through its own crates, can do in a run, and every scenario without app
//! people, run by `yori-scenario`. Everything else (the world, process
//! machines, protocol and CLI people, the runner) is the core's,
//! `yori-scenario`.
//!
//! It adds: in-process machines (`yori_daemon::Daemon` in the harness's own
//! process, a [`yori_scenario::DaemonRuntime`]), the run's relay (the relay
//! program, through `yori-test-relay`), a relay that meddles, strangers, a
//! published release's relay, and the daemon's own readers of its files:
//! the checks it makes at a restart, an update and a server's install, and
//! the run's one shared copy of `yori` ([`hooks`]). Each is an extension
//! trait on the core's `World`, `MachineBuilder` or `Machine`, brought in by
//! this crate's prelude.

#![warn(missing_docs)]

mod builds;
mod daemon_files;
mod end;
mod in_process;
mod machine;
mod meddling_relay;
mod relay;
mod released;
mod shared_build;
mod stranger;

#[path = "../scenarios/mod.rs"]
mod scenarios;

pub use builds::build_server_yori;
pub use end::{end, hooks};
pub use in_process::InProcessMachines;
pub use machine::{
    FileNumbers, MachineAtRelay, MachineFileNumbers, MachineInstall, MachineKeptFolders, MachineNetworkSettings,
    MachinePortLookups, MachineProcesses, TerminalProcesses,
};
pub use meddling_relay::{MeddlingRelay, WithMeddlingRelay};
pub use relay::{Passed, Relay, WithRelay};
pub use released::{Released, ReleasedRelay};
pub use stranger::{HeldHandshakes, Stranger, WithStrangers};
use yori_scenario::{Scenario, Waiting};

/// Every scenario of the daemon's end, in catalog order.
pub fn all() -> Vec<&'static Scenario> {
    yori_scenario::runner::in_catalog_order(scenarios::all())
}

/// The roadmap's tasks that aren't built yet and that a scenario here may
/// wait for, each with what it builds ([`Waiting::unbuilt`]). None now.
pub const UNBUILT: &[(&str, &str)] = &[];

/// The only scenarios here that may end as pending, each with the tasks
/// its story needs ([`Waiting::may_pend`]). None now: every story runs.
pub const MAY_PEND: &[(&str, &[&str])] = &[];

/// Rows of this end's catalog that a later task of a built milestone adds,
/// as (id, client kind, task) ([`EndCatalog::pending`]): the task takes
/// its entry out when it lands.
///
/// [`EndCatalog::pending`]: yori_scenario::crate_checks::catalog::EndCatalog::pending
pub const PENDING: &[(&str, &str, &str)] = &[];

/// Which scenarios here may wait for a later task, as this end's catalog
/// gives them to its worlds and its catalog check.
pub const WAITING: Waiting = Waiting { unbuilt: UNBUILT, may_pend: MAY_PEND };

/// What a scenario file of the daemon's end needs: `use crate::prelude::*;`,
/// the core's prelude with the daemon's end's steps.
pub mod prelude {
    pub use crate::{
        InProcessMachines as _, MachineAtRelay as _, MachineFileNumbers as _, MachineInstall as _,
        MachineKeptFolders as _, MachineNetworkSettings as _, MachinePortLookups as _, MachineProcesses as _,
        WithMeddlingRelay as _, WithRelay as _, WithStrangers as _,
    };
    pub use yori_scenario::prelude::*;
}
