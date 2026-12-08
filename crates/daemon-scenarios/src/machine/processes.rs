//! The processes of a terminal or a run on a machine, followed until they end.

use anyhow::Result;
use std::sync::Arc;
use yori_daemon::holder::sweep;
use yori_scenario::{Machine, PROCESS_TIMEOUT, Run, Steps, Terminal, secs};

/// What a terminal's program runs on its machine: the program and
/// everything it started in the session it leads (every terminal's program
/// leads one), as anyone on the machine sees them with `ps`. Found from the
/// program's pid, which the person printed (`echo $$`).
pub struct TerminalProcesses {
    machine: String,
    terminal: String,
    session: sweep::Session,
    steps: Arc<Steps>,
}

/// The processes a machine runs for a terminal or a run.
pub trait MachineProcesses {
    /// The processes of `t`, whose program is `pid` (still running now).
    fn processes_of(&self, t: &Terminal, pid: u32) -> TerminalProcesses;

    /// What a command run on this machine without a terminal (`run`,
    /// whose pid it printed with `echo $$`) runs in the session it leads,
    /// as for a terminal's program.
    fn processes_of_run(&self, run: &Run, pid: u32) -> TerminalProcesses;
}

impl MachineProcesses for Machine {
    fn processes_of(&self, t: &Terminal, pid: u32) -> TerminalProcesses {
        TerminalProcesses {
            machine: self.name().to_string(),
            terminal: t.name().to_string(),
            session: sweep::Session::of_program(pid),
            steps: self.steps().clone(),
        }
    }

    fn processes_of_run(&self, run: &Run, pid: u32) -> TerminalProcesses {
        TerminalProcesses {
            machine: self.name().to_string(),
            terminal: run.to_string(),
            session: sweep::Session::of_program(pid),
            steps: self.steps().clone(),
        }
    }
}

impl TerminalProcesses {
    fn running(&self) -> Vec<u32> {
        sweep::marked(None, Some(self.session), &[])
    }

    /// At least its program and at most `max` processes run in it now.
    /// Checks at once. Returns how many.
    pub fn are_at_most(&self, max: usize) -> Result<usize> {
        let running = self.running();
        let n = running.len();
        let result = if (1..=max).contains(&n) {
            Ok(n)
        } else {
            Err(anyhow::anyhow!("{} processes run in {}, not 1 to {max}: {running:?}", n, self.terminal))
        };
        let what = format!("runs at most {max} processes in {} ({n} now)", self.terminal);
        self.steps.record_now(&self.machine, what, result)
    }

    /// Nothing runs in it any more, or won't within the time a process
    /// may take to stop ([`PROCESS_TIMEOUT`]): for a program whose end
    /// nobody is told of (its person went away).
    pub async fn end_soon(&self) -> Result<()> {
        let check = async {
            yori_scenario::poll(PROCESS_TIMEOUT, || async {
                let running = self.running();
                if running.is_empty() { Ok(()) } else { Err(running) }
            })
            .await
            .map_err(|running| {
                anyhow::anyhow!("still running from {} after {}: {running:?}", self.terminal, secs(PROCESS_TIMEOUT))
            })
        };
        self.steps.record(&self.machine, format!("runs nothing from {} soon", self.terminal), check).await
    }

    /// Nothing runs in it any more: its program and everything it started
    /// have ended. Checks at once: put it after the terminal was told it ended.
    pub fn are_all_gone(&self) -> Result<()> {
        let running = self.running();
        let result = match running.is_empty() {
            true => Ok(()),
            false => Err(anyhow::anyhow!("still running from {}: {running:?}", self.terminal)),
        };
        let what = format!("runs nothing from {} any more", self.terminal);
        self.steps.record_now(&self.machine, what, result)
    }
}

impl Drop for TerminalProcesses {
    /// Whatever is still running from it when the run ends, pass or fail,
    /// ends: only processes still in the program's session, which the
    /// harness started. Normally nothing is (the terminal was ended, or
    /// the machine ends it), and one quick look says so. Otherwise ending
    /// them waits up to about a second between signals, so that is done
    /// on a thread of its own, never on the async thread dropping this.
    fn drop(&mut self) {
        if self.running().is_empty() {
            return;
        }
        let session = self.session;
        let _ = std::thread::Builder::new()
            .name("end-terminal-processes".into())
            .spawn(move || sweep::end(None, Some(session), &[]));
    }
}
