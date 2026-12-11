//! What the daemon does with ports: keeps each terminal's current from
//! when it takes the terminal over, and answers `Ports` to an Owner of the
//! machine.

use super::Processes;
use super::due::Why;
use crate::Daemon;
use crate::conn::Conn;
use crate::holder::sweep::Session;
use crate::terminal::Terminal;
use anyhow::{Context as _, Result, bail};
use yori_proto::Port;

/// How the daemon took a terminal over, for its ports.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Taken {
    /// It started it.
    Started,
    /// It adopted a running one, or reached its holder again: `program`,
    /// its program's pid as its holder says it.
    Running { program: u32 },
    /// Its holder isn't answering.
    Unreachable,
}

impl Taken {
    /// Its program as the holder says it, for a terminal whose record lost it.
    fn program(self) -> Option<Session> {
        match self {
            Taken::Running { program } => Some(Session::of_program(program)),
            Taken::Started | Taken::Unreachable => None,
        }
    }

    /// When its ports are first looked at: after a moment for a program
    /// just started, at once for one that runs already.
    fn first_look(self) -> Why {
        match self {
            Taken::Started => Why::Started,
            Taken::Running { .. } | Taken::Unreachable => Why::Taken,
        }
    }
}

impl Daemon {
    /// Keep terminal `t`'s ports current from now on, the daemon having
    /// taken it over as `taken` says; its processes as its record (`key`:
    /// its holder's instance, and its id there) names them: those in its
    /// cgroup, else its program's and their descendants, its program as
    /// the record or else its holder says it, else those carrying its
    /// token. Nothing without a record.
    pub(crate) fn watch_ports_of(&self, t: &Terminal, key: (u64, u64), taken: Taken) {
        let processes = self.records.lock().unwrap().get(&key).map(|r| {
            let program = r.program_session.or(taken.program());
            match (&r.cgroup, program) {
                (Some(dir), _) => Processes::Cgroup(dir.clone()),
                (None, Some(program)) => Processes::Program(program),
                (None, None) => Processes::Token(r.token.clone()),
            }
        });
        if let Some(processes) = processes {
            t.watch_ports(processes, self.port_lookups.clone(), taken.first_look());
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

    /// The ports the terminal at `address` is told to listen on, if there
    /// is such a terminal: a test reads them where its client's protocol
    /// doesn't carry them. Not in any protocol.
    #[cfg(feature = "test-hooks")]
    pub fn ports_told(&self, address: &str) -> Option<Vec<yori_proto::Port>> {
        self.sessions.lock().unwrap().resolve(address, |_| true).ok().map(|t| t.ports())
    }
}
