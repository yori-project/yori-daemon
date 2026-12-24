use super::super::output::Watching;
use super::super::{Descendants, Held, Holder, StartingSpawn, spawn, sweep};
use super::{end, remove_terminal};
use anyhow::{Context as _, Result};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::mpsc;
use yori_proto::holder::{self as hp, FromHolder};
use yori_vt::{MAX_COLS, MAX_ROWS};

struct StartingGuard {
    holder: Arc<Holder>,
    id: u64,
    cancel: Arc<AtomicBool>,
}

impl Drop for StartingGuard {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        {
            let mut starting = self.holder.starting.lock().unwrap();
            if starting.get(&self.id).is_some_and(|entry| Arc::ptr_eq(&entry.cancel, &self.cancel)) {
                starting.remove(&self.id);
            }
        }
        self.holder.settle();
    }
}

struct LaunchOwner {
    claimant: u64,
    cancel: Option<Arc<AtomicBool>>,
}

impl Holder {
    pub(super) async fn start_requested(
        self: &Arc<Self>,
        launch: spawn::Launch,
        out: &mpsc::Sender<FromHolder>,
        first: &Arc<Mutex<BTreeMap<u64, Watching>>>,
        claimant: u64,
    ) -> Result<()> {
        let owner = LaunchOwner { claimant, cancel: None };
        self.send_launch_reply(launch, out, first, owner).await
    }

    /// Run a checked spawn off the holder connection loop so a slow login-shell
    /// environment capture (up to 5 s) never stalls other terminals' input,
    /// resize, kill or cancellation messages.
    pub(super) async fn start_checked_background(
        self: &Arc<Self>,
        launch: spawn::Launch,
        conn: u64,
        out: mpsc::Sender<FromHolder>,
        first: Arc<Mutex<BTreeMap<u64, Watching>>>,
    ) -> Result<()> {
        let id = launch.id;
        let cancel = match self.reserve_starting(id, conn, launch.size) {
            Ok(cancel) => cancel,
            Err(reason) => {
                out.send(FromHolder::SpawnFailed { id, reason }).await?;
                return Ok(());
            }
        };
        let holder = self.clone();
        let guard_cancel = cancel.clone();
        let owner = LaunchOwner { claimant: conn, cancel: Some(cancel.clone()) };
        let task = tokio::spawn(async move {
            let _guard = StartingGuard { holder: holder.clone(), id, cancel: guard_cancel };
            let _ = holder.send_launch_reply(launch, &out, &first, owner).await;
        });
        let mut starting = self.starting.lock().unwrap();
        if let Some(entry) = starting.get_mut(&id).filter(|entry| Arc::ptr_eq(&entry.cancel, &cancel)) {
            entry.task = Some(task);
        }
        Ok(())
    }

    pub(super) fn cancel_starting(&self, id: u64) {
        let entry = self.starting.lock().unwrap().remove(&id);
        if let Some(entry) = entry {
            entry.cancel.store(true, Ordering::Release);
            // Dropping JoinHandle detaches without aborting so `start_launch`
            // observes `cancel`, cleans up any child, and replies `SpawnFailed`.
            drop(entry.task);
        }
    }

    pub(super) fn kill_requested(&self, id: u64) {
        self.cancel_starting(id);
        if let Some(t) = self.get(id) {
            t.admission.lock().unwrap().revoke();
            let mut ending = t.ending.lock().unwrap();
            if ending.is_none() {
                let grace = *self.kill_grace.lock().unwrap();
                *ending = Some(crate::TaskGuard::spawn(end(t.clone(), grace)));
            }
        } else if let Some(e) = self.exec(id) {
            e.kill();
        }
    }

    pub(super) fn forget_requested(
        &self,
        id: u64,
        pumps: &mut BTreeMap<u64, crate::TaskGuard>,
        first: &Arc<Mutex<BTreeMap<u64, Watching>>>,
    ) {
        self.cancel_starting(id);
        pumps.remove(&id);
        first.lock().unwrap().remove(&id);
        let removed = remove_terminal(self, id);
        if let Some(t) = removed {
            // Normally it has ended already; if not, it ends now.
            t.signal(libc::SIGHUP);
        }
        if self.is_empty() {
            self.finished.send_replace(true);
        }
    }

    fn reserve_starting(&self, id: u64, conn: u64, size: (u16, u16)) -> Result<Arc<AtomicBool>, String> {
        let (cols, rows) = size;
        if !super::super::size_ok(cols, rows) {
            return Err(format!("{cols}x{rows} is outside 1x1 to {MAX_COLS}x{MAX_ROWS}"));
        }
        let terminals = self.terminals.lock().unwrap();
        let mut starting = self.starting.lock().unwrap();
        if terminals.contains_key(&id) || self.exec(id).is_some() || starting.contains_key(&id) {
            return Err(format!("terminal {id} already exists"));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        starting.insert(id, StartingSpawn { conn, cancel: cancel.clone(), task: None });
        Ok(cancel)
    }

    async fn send_launch_reply(
        self: &Arc<Self>,
        launch: spawn::Launch,
        out: &mpsc::Sender<FromHolder>,
        first: &Arc<Mutex<BTreeMap<u64, Watching>>>,
        owner: LaunchOwner,
    ) -> Result<()> {
        let reply = self.start_launch(launch, first, owner).await?;
        let started = matches!(reply, FromHolder::Started { .. });
        out.send(reply).await?;
        if started {
            out.send(FromHolder::Limits(self.limits())).await?;
        }
        Ok(())
    }

    async fn start_launch(
        self: &Arc<Self>,
        launch: spawn::Launch,
        first: &Arc<Mutex<BTreeMap<u64, Watching>>>,
        owner: LaunchOwner,
    ) -> Result<FromHolder> {
        let (id, (cols, rows)) = (launch.id, launch.size);
        if !super::super::size_ok(cols, rows) {
            return Ok(FromHolder::SpawnFailed {
                id,
                reason: format!("{cols}x{rows} is outside 1x1 to {MAX_COLS}x{MAX_ROWS}"),
            });
        }
        if self.terminals.lock().unwrap().contains_key(&id) || self.exec(id).is_some() {
            return Ok(FromHolder::SpawnFailed { id, reason: format!("terminal {id} already exists") });
        }
        let ending = Descendants { token: sweep::token_in(&launch.program.env), spare: self.daemons.clone() };
        let holder = self.clone();
        let cancel_on_drop = owner
            .cancel
            .clone()
            .map_or_else(spawn::cancellation::CancelOnDrop::default, |flag| spawn::cancellation::CancelOnDrop { flag });
        let cancelled = cancel_on_drop.flag.clone();
        let claimant = owner.claimant;
        let spawn = move || {
            let held = Held::spawn(launch, ending, &holder, &cancelled, claimant)?;
            if cancelled.load(Ordering::Acquire) {
                held.admission.lock().unwrap().revoke();
                held.signal(libc::SIGHUP);
                held.signal(libc::SIGKILL);
                anyhow::bail!("launch cancelled");
            }
            Ok(held)
        };
        let held = match tokio::task::spawn_blocking(spawn).await.context("starting the program")? {
            Ok(held) => held,
            Err(error) => return Ok(FromHolder::SpawnFailed { id, reason: format!("{error:#}") }),
        };
        self.commit_launch(id, held, first, owner.cancel.as_ref())
    }

    fn commit_launch(
        &self,
        id: u64,
        held: Arc<Held>,
        first: &Arc<Mutex<BTreeMap<u64, Watching>>>,
        background_cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<FromHolder> {
        let mut terminals = self.terminals.lock().unwrap();
        let mut starting = self.starting.lock().unwrap();
        let cancelled = background_cancel.is_some_and(|flag| {
            flag.load(Ordering::Acquire) || !starting.get(&id).is_some_and(|e| Arc::ptr_eq(&e.cancel, flag))
        });
        if cancelled {
            drop(starting);
            drop(terminals);
            held.admission.lock().unwrap().revoke();
            let grace = *self.kill_grace.lock().unwrap();
            tokio::spawn(end(held, grace));
            return Ok(FromHolder::SpawnFailed { id, reason: "launch cancelled".into() });
        }
        if let (Some(watch), Some(cgroup)) = (&self.capping.watch, &held.cgroup) {
            watch.watch(id, cgroup);
        }
        let started = hp::Started {
            id,
            pid: held.pid,
            started: sweep::Session::of_program(held.pid).started,
            cgroup: held.cgroup.as_ref().map(|cgroup| cgroup.dir().to_path_buf()),
        };
        first.lock().unwrap().insert(id, Watching::spawned(&held));
        let folder = held.started_in.clone();
        terminals.insert(id, held);
        if background_cancel.is_some() {
            starting.remove(&id);
        }
        Ok(FromHolder::Started { started, folder })
    }
}
