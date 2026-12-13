//! How many times a machine's daemon has looked up the ports its terminals'
//! programs listen on: what proves an idle machine looks nothing up (it
//! never looks on a timer, only after output or a process's end).

use crate::in_process::InProcessDaemon;
use anyhow::{Context as _, Result, ensure};
use std::time::Duration;
use yori_scenario::{Machine, secs};

/// A machine's daemon's port lookups, counted.
pub trait MachinePortLookups {
    /// Nothing happening on the machine for `idle`, its daemon looks no
    /// port up meanwhile: counted before and after, once a look already
    /// due (after the last output, [`yori_proto::timers`]'
    /// `ports_look_after`) has run. An in-process machine's daemon only:
    /// the count is in no protocol.
    fn looks_up_no_ports_for(&self, idle: Duration) -> impl Future<Output = Result<()>> + Send;
}

impl MachinePortLookups for Machine {
    async fn looks_up_no_ports_for(&self, idle: Duration) -> Result<()> {
        let what = format!("looks up no ports for {}", secs(idle));
        let check = async {
            let added = self.added::<InProcessDaemon>().context("not an in-process machine")?;
            // The time is what is being checked: nothing to wait for. A look
            // already due runs first.
            tokio::time::sleep(2 * yori_proto::timers::get().ports_look_after).await;
            let before = added.daemon().port_lookups();
            tokio::time::sleep(idle).await;
            let after = added.daemon().port_lookups();
            ensure!(after == before, "{} lookups while nothing happened", after - before);
            Ok(())
        };
        self.steps().record(self.name(), what, check).await
    }
}
