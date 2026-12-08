//! `w.machine(name)`: what a machine is built with (tools left out, an idle
//! timeout, the `yori` its daemon runs, a kind an end adds), and starting it
//! when awaited.

use super::runtime::AddedKind;
use super::settings::Settings;
use super::{Machine, MachineBuilder};
use crate::World;
use anyhow::Result;
use std::future::{Future, IntoFuture};
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

impl<'w> MachineBuilder<'w> {
    pub(crate) fn new(world: &'w mut World, name: &str) -> Self {
        MachineBuilder { world, name: name.into(), added: None, idle_timeout: None, without: Vec::new(), binary: None }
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
    /// checked by its end) in place of this build's.
    pub fn running(mut self, yori: &Path) -> Self {
        self.binary = Some(yori.to_path_buf());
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
            let MachineBuilder { world, name, added, idle_timeout, without, binary } = self;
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
            let steps = world.steps();
            let settings = Settings { idle_timeout, lan: None, without, relay: None, releases: None, binary };
            steps.record(&name, what, world.add_machine(&name, added, settings)).await
        })
    }
}
