//! The programs a person starts in a terminal: a shell, the stand-ins and the
//! others the stories need, each as the command line it runs.

use crate::Machine;
use anyhow::{Result, bail};
use std::path::Path;

/// What a terminal runs. Always with a clean environment (`env -i`) whose
/// `HOME` and `YORI_HOME` are the machine's scratch home, so results don't
/// depend on whose machine runs the scenario. What the daemon
/// gives every terminal's program is kept through it (`YORI_SESSION`,
/// `YORI_TERMINAL`, `YORI_TERMINAL_TOKEN`), as a real program has them, so
/// a `yori` run inside acts as its terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    /// `/bin/sh` with `PS1='$ '`.
    Shell,
    /// `cat`, when only echo matters.
    Cat,
    /// The stand-in for a catalog agent (`yori-fake-agent`),
    /// as the terminal's own program: it ends, and so the terminal, on Ctrl-C.
    FakeAgent,
    /// The stand-in agent speaking the status protocol (`yori-fake-agent
    /// status`): it asks at start whether the terminal takes
    /// reports, and sends what `report <body>` says.
    ReportingAgent,
    /// No program named: the daemon starts its user's shell (`$SHELL`).
    /// Only on a process machine, whose daemon's clean environment makes
    /// that `/bin/sh` (an in-process daemon would start the harness's own
    /// user's shell).
    Default,
}

/// How a terminal's program starts with a clean environment and what the
/// daemon gave it still there: `env -i` with those three, then the rest
/// (`NAME=value`s and the program) from the arguments. `exec`, so the
/// program is the terminal's own (its process, its pid).
const KEEP_TERMINALS_OWN: &str = "exec /usr/bin/env -i YORI_SESSION=\"$YORI_SESSION\" YORI_TERMINAL=\"$YORI_TERMINAL\" \
     YORI_TERMINAL_TOKEN=\"$YORI_TERMINAL_TOKEN\" PULSE_SERVER=\"$PULSE_SERVER\" \
     ALSA_CONFIG_PATH=\"$ALSA_CONFIG_PATH\" YORI_MIC_SELF=\"$YORI_MIC_SELF\" \"$@\"";

impl Program {
    /// The command to run; `None` for the daemon's default.
    pub(super) fn argv(self, home: &Path) -> Option<Vec<String>> {
        if self == Program::Default {
            return None;
        }
        let path = crate::machine::path_for(home);
        let home = home.display();
        let mut argv: Vec<String> = [
            "/bin/sh".to_string(),
            "-c".into(),
            KEEP_TERMINALS_OWN.into(),
            "yori-env".into(),
            format!("PATH={path}"),
            // Git never reads the host's settings.
            "GIT_CONFIG_GLOBAL=/dev/null".into(),
            "GIT_CONFIG_SYSTEM=/dev/null".into(),
            format!("HOME={home}"),
            format!("YORI_HOME={home}"),
            "TERM=xterm-256color".into(),
        ]
        .into();
        match self {
            Program::Shell => argv.extend(["PS1=$ ".into(), "/bin/sh".into()]),
            Program::Cat => argv.push("/bin/cat".into()),
            Program::FakeAgent => argv.push(crate::stand_ins::FAKE_AGENT.into()),
            Program::ReportingAgent => argv.extend([crate::stand_ins::FAKE_AGENT.into(), "status".into()]),
            Program::Default => {}
        }
        Some(argv)
    }

    pub(super) fn describe(self) -> &'static str {
        match self {
            Program::Shell => "a clean shell",
            Program::Cat => "cat",
            Program::FakeAgent => "the stand-in agent",
            Program::ReportingAgent => "the stand-in agent, reporting its status",
            Program::Default => "the default shell",
        }
    }

    /// Refuse the default program where it would be the harness user's shell.
    pub(super) fn check(self, machine: &Machine) -> Result<()> {
        if self == Program::Default && matches!(machine.mode(), crate::Mode::Added(_)) {
            bail!(
                "{} runs its daemon inside the harness, whose default shell is your own: \
                 use a process machine for Program::Default",
                machine.name()
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
