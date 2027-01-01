//! Bounded, generation-tracked background mount diagnostics probing.
//!
//! Detached OS threads ensure a stalled network volume can never block Tokio
//! shutdown, while generation superseding allows updated mount lists to run
//! diagnostics immediately without leaking unbounded worker threads.

use crate::Daemon;
use std::sync::{Arc, Weak};
use std::time::Duration;
use yori_sandbox::SandboxManager;

pub(super) const MAX_CONCURRENT_MOUNT_PROBES: usize = 4;

impl Daemon {
    /// Wait up to 500 ms for the mount diagnostics probe so one-shot status
    /// queries see current mount problems without piling up blocking tasks.
    pub(super) async fn probe_mount_diagnostics_bounded(&self, mgr: Arc<SandboxManager>) {
        let mounts_snapshot = {
            let s = self.sandbox.state.lock().unwrap();
            if s.sealed || s.config.mounts.is_empty() {
                return;
            }
            s.config.mounts.clone()
        };
        let mut rx = self.sandbox.mount_probe_done.subscribe();
        self.spawn_mount_diagnostics_probe(mgr);
        let settled = tokio::time::timeout(Duration::from_millis(500), async {
            while !self.mount_probe_settled_for(&mounts_snapshot) {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
        if settled.is_err() {
            let mut s = self.sandbox.state.lock().unwrap();
            if s.config.mounts == mounts_snapshot && s.mount_problems.is_empty() {
                s.mount_problems = vec!["mount check timed out; verifying mounts in background".into()];
                s.mount_problems_mounts = mounts_snapshot;
                s.bump_rev();
            }
        }
    }

    fn mount_probe_settled_for(&self, mounts_snapshot: &[yori_sandbox::MountSpec]) -> bool {
        let s = self.sandbox.state.lock().unwrap();
        s.sealed
            || s.config.mounts != mounts_snapshot
            || (!s.mount_probe_in_flight && s.mount_problems_mounts == mounts_snapshot)
    }

    pub(super) fn spawn_mount_diagnostics_probe(&self, mgr: Arc<SandboxManager>) {
        let Some(me) = self.me.upgrade() else { return };
        let Some(probe_gen) = self.begin_mount_probe_generation() else { return };
        tokio::spawn(async move { me.run_coalesced_mount_probe(mgr, probe_gen).await });
    }

    pub(super) fn begin_mount_probe_generation(&self) -> Option<u64> {
        let mut s = self.sandbox.state.lock().unwrap();
        if s.config.mounts.is_empty() || s.sealed {
            return None;
        }
        if s.mount_probe_in_flight
            && (s.mount_probe_active_mounts == s.config.mounts || s.active_mount_probes >= MAX_CONCURRENT_MOUNT_PROBES)
        {
            s.mount_probe_needs_rerun = true;
            return None;
        }
        s.mount_probe_gen = s.mount_probe_gen.wrapping_add(1);
        s.mount_probe_active_mounts = s.config.mounts.clone();
        (s.mount_probe_in_flight, s.mount_probe_needs_rerun) = (true, false);
        Some(s.mount_probe_gen)
    }

    async fn run_coalesced_mount_probe(&self, mgr: Arc<SandboxManager>, probe_gen: u64) {
        loop {
            let (cfg, mounts_snapshot) = {
                let mut s = self.sandbox.state.lock().unwrap();
                if s.sealed || s.mount_probe_gen != probe_gen || s.config.mounts.is_empty() {
                    break;
                }
                s.mount_probe_active_mounts = s.config.mounts.clone();
                (s.config.clone(), s.config.mounts.clone())
            };
            let m = mgr.clone();
            let Some(mount_problems) = self.run_mount_probe_detached(move || m.validate_mounts_problems(&cfg)).await
            else {
                break;
            };
            let (changed, rerun) = self.apply_mount_probe_result(probe_gen, mounts_snapshot, mount_problems);
            self.sandbox.mount_probe_done.send_modify(|n| *n = n.wrapping_add(1));
            if changed {
                self.sandbox.tell();
            }
            if !rerun {
                return;
            }
        }
        let mut s = self.sandbox.state.lock().unwrap();
        if s.mount_probe_gen == probe_gen {
            (s.mount_probe_in_flight, s.mount_probe_needs_rerun) = (false, false);
        }
        drop(s);
        self.sandbox.mount_probe_done.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Run a read-only mount probe on a detached OS thread so a stalled
    /// disconnected filesystem can never block Tokio runtime shutdown.
    pub(super) async fn run_mount_probe_detached(
        &self,
        probe: impl FnOnce() -> Vec<String> + Send + 'static,
    ) -> Option<Vec<String>> {
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let me = self.me.clone();
        self.sandbox.state.lock().unwrap().active_mount_probes += 1;
        let spawn = std::thread::Builder::new().name("sandbox-mount-probe".into()).spawn(move || {
            let _guard = ActiveMountProbeGuard(me);
            let _ = tx.send(probe());
        });
        if spawn.is_err() {
            let mut s = self.sandbox.state.lock().unwrap();
            s.active_mount_probes = s.active_mount_probes.saturating_sub(1);
            return None;
        }
        let mut changed = self.sandbox.changed.subscribe();
        while !self.sandbox.is_sealed() {
            tokio::select! {
                res = &mut rx => return res.ok(),
                step = changed.changed() => if step.is_err() { return None },
            }
        }
        None
    }

    pub(super) fn apply_mount_probe_result(
        &self,
        probe_gen: u64,
        checked_mounts: Vec<yori_sandbox::MountSpec>,
        mount_problems: Vec<String>,
    ) -> (bool, bool) {
        let mut s = self.sandbox.state.lock().unwrap();
        if s.mount_probe_gen != probe_gen {
            return (false, false);
        }
        let mounts_changed = s.config.mounts != checked_mounts;
        let changed = if mounts_changed {
            false
        } else {
            let prev = std::mem::replace(&mut s.mount_problems, mount_problems);
            s.mount_problems_mounts = checked_mounts;
            let diff = prev != s.mount_problems;
            if diff {
                s.bump_rev();
            }
            diff
        };
        let rerun = !s.sealed && !s.config.mounts.is_empty() && (mounts_changed || s.mount_probe_needs_rerun);
        if rerun {
            s.mount_probe_needs_rerun = false;
            s.mount_probe_active_mounts = s.config.mounts.clone();
        } else {
            s.mount_probe_in_flight = false;
        }
        (changed, rerun)
    }
}

struct ActiveMountProbeGuard(Weak<Daemon>);
impl Drop for ActiveMountProbeGuard {
    fn drop(&mut self) {
        if let Some(d) = self.0.upgrade() {
            let mut s = d.sandbox.state.lock().unwrap();
            s.active_mount_probes = s.active_mount_probes.saturating_sub(1);
        }
    }
}
