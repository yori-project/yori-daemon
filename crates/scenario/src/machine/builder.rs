//! `w.machine(name)`: what a machine is built with (tools left out, an idle
//! timeout, the `yori` its daemon runs, a kind an end adds), and starting it
//! when awaited.

use super::runtime::AddedKind;
use super::settings::Settings;
use super::starting::StartedBy;
use super::{Machine, MachineBuilder};
use crate::World;
use anyhow::Result;
use std::future::{Future, IntoFuture};
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

impl<'w> MachineBuilder<'w> {
    pub(crate) fn new(world: &'w mut World, name: &str) -> Self {
        MachineBuilder {
            world,
            name: name.into(),
            added: None,
            idle_timeout: None,
            without: Vec::new(),
            binary: None,
            started_by: StartedBy::Yori,
            shell: None,
        }
    }

    /// A machine without `tool` (`"git"`): its daemon's
    /// `PATH`, and so its terminals' and commands', is a scratch folder in
    /// its home (`.path/`) with every program of `/usr/bin` and `/bin` but
    /// that one, which its login profile (`.profile`) keeps.
    pub fn without(mut self, tool: &str) -> Self {
        self.without.push(tool.into());
        self
    }

    /// Its world and name, for what is built in its place (`in_the_middle`).
    pub(crate) fn into_parts(self) -> (&'w mut World, String) {
        (self.world, self.name)
    }

    /// Its daemon ends a network connection that has heard nothing for
    /// `d` (whole seconds, 3 to 300: `idle_timeout` in its `config.toml`), with
    /// a keepalive of half that, so a scenario can outlast it with a short
    /// partition (S-037).
    pub fn idle_timeout(mut self, d: Duration) -> Self {
        self.idle_timeout = Some(d);
        self
    }

    /// Its daemon, and so its holders, run `yori` (a release's, fetched and
    /// checked by its end) in place of this build's: a copy installed in
    /// the machine's scratch install folder, as a person installs a
    /// release, which an update may replace
    /// (`Machine::installs_as_an_update`).
    pub fn running(mut self, yori: &Path) -> Self {
        self.binary = Some(yori.to_path_buf());
        self
    }

    /// Select an absolute executable fixture shell for this machine's processes.
    /// The default is `/bin/sh`; the selection survives daemon restarts.
    pub fn shell(mut self, shell: &Path) -> Self {
        self.shell = Some(shell.to_owned());
        self
    }

    /// Its daemon is started as its service manager starts it (`yori daemon
    /// --service`, as the user unit or launch agent `yori connect` writes
    /// runs it), the first time and every time after: asked to restart,
    /// it restarts in place, keeping its pid.
    pub fn started_by_its_service_manager(mut self) -> Self {
        self.started_by = StartedBy::ServiceManager;
        self
    }

    /// A machine of a kind an end adds, in place of a process machine.
    pub fn added(mut self, kind: AddedKind) -> Self {
        self.added = Some(kind);
        self
    }
}

impl<'w> IntoFuture for MachineBuilder<'w> {
    type Output = Result<Machine>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<Machine>> + Send + 'w>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let MachineBuilder { world, name, added, idle_timeout, without, binary, started_by, shell } = self;
            let mut what =
                added.as_ref().map_or_else(|| "starts (yori daemon)".to_string(), |added| added.says.clone());
            if let Some(d) = idle_timeout {
                what.push_str(&format!(", its network connections ending after {} s idle", d.as_secs()));
            }
            if !without.is_empty() {
                what.push_str(&format!(", without {}", without.join(" or ")));
            }
            if let Some(yori) = &binary {
                what.push_str(&format!(", its daemon running {}", yori.display()));
            }
            if started_by == StartedBy::ServiceManager {
                what.push_str(", started by its service manager (yori daemon --service)");
            }
            let steps = world.steps();
            let settings =
                Settings { idle_timeout, lan: None, without, relay: None, releases: None, binary, started_by, shell };
            steps.record(&name, what, world.add_machine(&name, added, settings)).await
        })
    }
}
