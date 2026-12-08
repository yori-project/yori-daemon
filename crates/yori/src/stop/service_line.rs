//! The line after `stopped` saying how to start the daemon again under the
//! service manager that started it. Advice for the person, never a
//! decision: the stop is the same either way. It is the daemon's own word,
//! from its home, where it wrote one; for a daemon of a release that writes
//! none, it is read from the process before the signal: `--service` among
//! its arguments, then its unit from its cgroup (Linux), or the launch agent
//! `yori connect` writes, in the domain launchd has it in (macOS). Never its
//! environment: a daemon started from a shell inherits that shell's.
//! Anything unreadable: no line.

use crate::service_start::{self, ServiceStart};
use std::path::Path;

/// How to start the daemon again under its service manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ServiceLine {
    /// Through its systemd user unit.
    Unit(String),
    /// Through its launch agent, in its launchd domain (`gui/501`).
    Agent { domain: String, label: String },
    /// Through its manager, whose unit or agent wasn't found.
    Unnamed,
}

impl ServiceLine {
    /// What `yori stop` says, after the stopped line.
    pub(super) fn said(&self) -> String {
        let how = match self {
            ServiceLine::Unit(unit) => format!("systemctl --user start {unit} starts it again under that manager"),
            ServiceLine::Agent { domain, label } => {
                format!("launchctl kickstart {domain}/{label} starts it again under that manager")
            }
            ServiceLine::Unnamed => "start it again through that manager".to_string(),
        };
        format!("it was started by its service manager: {how}")
    }
}

/// The line for daemon `pid` of `home`, if its service manager started it.
pub(super) fn of(home: &Path, pid: u32) -> Option<ServiceLine> {
    match ServiceStart::read(home, pid) {
        Some(said) => from_its_word(said),
        None => advice(pid),
    }
}

/// From what the daemon said in its home.
fn from_its_word(said: ServiceStart) -> Option<ServiceLine> {
    match said {
        ServiceStart::Unit(unit) => Some(ServiceLine::Unit(unit)),
        ServiceStart::Agent(label) => Some(agent(label)),
        ServiceStart::Unnamed => Some(ServiceLine::Unnamed),
        ServiceStart::Unmanaged => None,
    }
}

/// Read from process `pid`, which said nothing.
fn advice(pid: u32) -> Option<ServiceLine> {
    let args = yori_daemon::holder::sweep::arguments(pid)?;
    if !started_by_its_manager(&args) {
        return None;
    }
    match service_start::unit_of(pid) {
        Some(unit) => Some(ServiceLine::Unit(unit)),
        None => Some(agent(crate::connect::AGENT.to_string())),
    }
}

/// The launch agent `label`, in the domain it is loaded in, if it is.
fn agent(label: String) -> ServiceLine {
    match service_start::agent_domain(&label) {
        Some(domain) => ServiceLine::Agent { domain, label },
        None => ServiceLine::Unnamed,
    }
}

/// `yori daemon --service`, as a unit or agent runs it (and a restart in
/// place passes on): `--service` among the arguments after the program.
fn started_by_its_manager(args: &[String]) -> bool {
    args.iter().skip(1).any(|arg| arg == "--service")
}

#[cfg(test)]
mod tests;
