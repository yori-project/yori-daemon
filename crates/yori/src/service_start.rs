//! How a daemon was started, as far as its service manager goes: by the
//! user unit or launch agent `yori connect` writes (or a person's own), or
//! not. It is the daemon's fact, so a daemon of this build says it in its
//! home, in `daemon.started` beside `daemon.lock`, as it takes the home: its
//! pid on the first line, as the lock names it, then one line saying how.
//! It is a file of its own because readers of `daemon.lock`, released ones
//! among them, read its whole text as the pid.
//!
//! `yori stop` reads it as it reads the lock, believing it only for the pid
//! it names (a released daemon writes none, and leaves one an earlier
//! daemon wrote). For a daemon that wrote none it reads the same facts from
//! the process, as advice ([`unit_of`], [`agent_domain`]).

use anyhow::Result;
use std::path::Path;

/// The file in the home a daemon writes it in.
pub const FILE: &str = "daemon.started";

/// How a daemon was started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceStart {
    /// By its service manager, as the systemd user unit of this name.
    Unit(String),
    /// By its service manager, as the launch agent of this label.
    Agent(String),
    /// By its service manager (`--service`), as a unit or agent it can't
    /// name.
    Unnamed,
    /// Not by a service manager: a person or a `yori` command started it.
    Unmanaged,
}

impl ServiceStart {
    /// This process's, a daemon whose service manager started it if
    /// `service` (`yori daemon --service`): its unit from its own cgroup, or
    /// launchd's label for it, which launchd puts in its environment.
    pub fn of_this_daemon(service: bool) -> ServiceStart {
        if !service {
            return ServiceStart::Unmanaged;
        }
        if let Some(unit) = platform::cgroup_of("self").as_deref().and_then(unit_in_cgroup) {
            return ServiceStart::Unit(unit);
        }
        platform::own_agent().map_or(ServiceStart::Unnamed, ServiceStart::Agent)
    }

    /// Say it in `home` as daemon `pid`'s, atomically (0600).
    pub fn write(&self, home: &Path, pid: u32) -> Result<()> {
        yori_daemon::state::write_atomic(&home.join(FILE), self.text_for(pid).as_bytes())
    }

    /// What daemon `pid` said in `home`, if it is the one that wrote it.
    pub fn read(home: &Path, pid: u32) -> Option<ServiceStart> {
        let text = std::fs::read_to_string(home.join(FILE)).ok()?;
        let (written, start) = ServiceStart::parse(&text)?;
        (written == pid).then_some(start)
    }

    fn text_for(&self, pid: u32) -> String {
        let how = match self {
            ServiceStart::Unit(unit) => format!("unit {unit}"),
            ServiceStart::Agent(label) => format!("agent {label}"),
            ServiceStart::Unnamed => "manager".to_string(),
            ServiceStart::Unmanaged => "none".to_string(),
        };
        format!("{pid}\n{how}\n")
    }

    fn parse(text: &str) -> Option<(u32, ServiceStart)> {
        let mut lines = text.lines();
        let pid = lines.next()?.trim().parse().ok()?;
        Some((pid, ServiceStart::said_as(lines.next()?)?))
    }

    /// From its line in the file: `unit <name>`, `agent <label>`,
    /// `manager` or `none`.
    fn said_as(how: &str) -> Option<ServiceStart> {
        match how.split_once(' ') {
            Some(("unit", unit)) => named(unit).map(ServiceStart::Unit),
            Some(("agent", label)) => named(label).map(ServiceStart::Agent),
            Some(_) => None,
            None if how == "manager" => Some(ServiceStart::Unnamed),
            None if how == "none" => Some(ServiceStart::Unmanaged),
            None => None,
        }
    }
}

/// A unit's or agent's name, which is never empty.
fn named(name: &str) -> Option<String> {
    (!name.is_empty()).then(|| name.to_string())
}

/// The systemd unit process `pid` runs in, read from its cgroup: advice
/// about a process that didn't say ([`unit_in_cgroup`]).
pub fn unit_of(pid: u32) -> Option<String> {
    platform::cgroup_of(&pid.to_string()).as_deref().and_then(unit_in_cgroup)
}

/// The launchd domain (`gui/501`, else `user/501`) the launch agent `label`
/// is loaded in, if any: where `launchctl kickstart` starts it again.
pub fn agent_domain(label: &str) -> Option<String> {
    platform::agent_domain(label)
}

/// The unit of the user's own service manager in a process's cgroup file
/// (`/proc/<pid>/cgroup`): the innermost component of its path ending in
/// `.service` below the manager's own (`user@<uid>.service`), the only units
/// `systemctl --user` starts. None if a `.scope` comes first (a daemon a
/// `yori` command starts runs in a scope of Yori's), or the process isn't
/// under the user's manager (a system unit, a login session). The unified
/// hierarchy's line (`0::`) is read, else the `name=systemd` one.
pub fn unit_in_cgroup(cgroup: &str) -> Option<String> {
    let line = cgroup.lines().find(|l| l.starts_with("0::"));
    let line = line.or_else(|| cgroup.lines().find(|l| l.split(':').nth(1) == Some("name=systemd")))?;
    let path = line.splitn(3, ':').nth(2)?;
    let below_manager: Vec<&str> = path.split('/').skip_while(|part| !is_user_manager(part)).skip(1).collect();
    for part in below_manager.into_iter().rev() {
        if part.ends_with(".scope") {
            return None;
        }
        if part.ends_with(".service") {
            return Some(part.to_string());
        }
    }
    None
}

/// The user's service manager's own unit (`user@1000.service`).
fn is_user_manager(part: &str) -> bool {
    part.starts_with("user@") && part.ends_with(".service")
}

#[cfg(target_os = "linux")]
#[path = "service_start/platform_linux.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "service_start/platform_macos.rs"]
mod platform;

#[cfg(test)]
mod tests;
