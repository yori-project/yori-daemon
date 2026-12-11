//! What the daemon does with ports: keeps each terminal's current from
//! when it takes the terminal over, and answers `Ports` to an Owner of the
//! machine.

use super::Processes;
use crate::Daemon;
use crate::conn::Conn;
use crate::terminal::Terminal;
use anyhow::{Context as _, Result, bail};
use yori_proto::Port;

impl Daemon {
    /// Keep terminal `t`'s ports current, its processes as its record
    /// (`key`: its holder's instance, and its id there) names them: those
    /// in its cgroup, else those carrying its token or in its program's
    /// session. Nothing without a record.
    pub(crate) fn watch_ports_of(&self, t: &Terminal, key: (u64, u64)) {
        let processes = self.records.lock().unwrap().get(&key).map(|r| match &r.cgroup {
            Some(dir) => Processes::Cgroup(dir.clone()),
            None => Processes::Marked { token: r.token.clone(), session: r.program_session },
        });
        if let Some(processes) = processes {
            t.watch_ports(processes, self.port_lookups.clone());
        }
    }

    /// Every TCP port this user's processes listen on, looked up now, for
    /// an Owner of the machine.
    pub(crate) async fn ports_of_user(&self, conn: &Conn) -> Result<Vec<Port>> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine is told the ports its programs listen on");
        }
        let lookups = self.port_lookups.clone();
        let ports = tokio::task::spawn_blocking(move || lookups.of_user()).await?;
        ports.context("looking up the ports this machine's programs listen on")
    }

    /// How many port lookups have run since the daemon started, of a
    /// terminal's or the user's: a test counts them to see that an idle
    /// machine makes none. Not in any protocol.
    #[cfg(feature = "test-hooks")]
    pub fn port_lookups(&self) -> u64 {
        self.port_lookups.count()
    }
}
