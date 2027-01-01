//! Connection-pinned sandbox RPC handle bound to the exact daemon `Link`
//! that opened a [`super::SandboxNews`] stream.

use super::{Core, Link, SandboxCloned, WatchItem, path_safe, state_safe_to_show, unexpected};
use crate::{Error, Runtime, peer_text};
use std::sync::{Arc, Weak};
use tokio::sync::watch;
use yori_proto::ServerMsg;
use yori_proto::sandbox::{Ask, ConfigPatch, OperationKind, Reply, State};

/// Live stream of sandbox state snapshots, always delivering the latest.
/// Dropping the last active `SandboxNews` on a client releases the daemon-side
/// sandbox watcher so background supervisor polling stops when unused.
pub struct SandboxNews {
    told: Option<watch::Receiver<Option<WatchItem>>>,
    read_one: bool,
    core: Arc<Core>,
    link: Weak<Link>,
    runtime: Arc<Runtime>,
}

impl SandboxNews {
    pub(super) fn new(
        told: watch::Receiver<Option<WatchItem>>,
        core: Arc<Core>,
        link: Weak<Link>,
        runtime: Arc<Runtime>,
    ) -> Self {
        Self { told: Some(told), read_one: false, core, link, runtime }
    }

    /// Connection-pinned RPC handle bound to the exact daemon connection that
    /// opened this watch stream. Mutations dispatched through this handle fail
    /// with [`Error::Disconnected`] if the client has reconnected.
    pub fn session(&self) -> SandboxSession {
        SandboxSession { core: self.core.clone(), link: self.link.clone(), runtime: self.runtime.clone() }
    }

    /// The next snapshot not yet read, immediately if one is already waiting.
    /// Returns `None` once the client closes or watch restoration fails.
    pub async fn next(&mut self) -> Option<Arc<State>> {
        self.next_or_err().await.ok().flatten()
    }

    /// Like [`Self::next`], but propagates watch-resubscription failures (such
    /// as reconnecting to an older daemon without sandbox support) instead of
    /// silently closing the stream.
    pub async fn next_or_err(&mut self) -> Result<Option<Arc<State>>, Error> {
        let Some(told) = self.told.as_mut() else { return Ok(None) };
        loop {
            if self.read_one {
                if matches!(told.borrow().as_ref(), Some(WatchItem::Closed)) {
                    return Ok(None);
                }
                if told.changed().await.is_err() {
                    return Ok(None);
                }
            }
            self.read_one = true;
            match told.borrow_and_update().clone() {
                Some(WatchItem::State(state)) => return Ok(Some(state)),
                Some(WatchItem::Unsupported(why)) => return Err(Error::Unsupported(why)),
                Some(WatchItem::Failed(why)) => return Err(Error::Refused(why)),
                Some(WatchItem::Closed) => return Ok(None),
                None => {}
            }
        }
    }
}

impl Drop for SandboxNews {
    fn drop(&mut self) {
        // Release our receiver BEFORE checking receiver_count and scheduling
        // Unwatch so the runtime task never observes our still-live receiver.
        drop(self.told.take());
        if self.core.news.sandbox.receiver_count() == 0 {
            let core = self.core.clone();
            self.runtime.spawn_detached(async move {
                core.unwatch_sandbox_if_unused().await;
            });
        }
    }
}

/// Connection-bound sandbox RPC session created from [`super::SandboxNews::session`].
/// Every mutation verifies at dispatch time that the client is still serving on
/// the exact daemon link that authorized the snapshot.
#[derive(Clone)]
pub struct SandboxSession {
    pub(super) core: Arc<Core>,
    pub(super) link: Weak<Link>,
    pub(super) runtime: Arc<Runtime>,
}

impl SandboxSession {
    /// Atomically apply a partial configuration patch on this exact connection.
    pub async fn patch_config(&self, patch: ConfigPatch) -> Result<State, Error> {
        self.ask_state(Ask::PatchConfig(patch)).await
    }

    /// Trigger a sandbox lifecycle operation on this exact connection.
    /// `ResetDisk` never sweeps orphaned generations; use [`Self::reset_all_generations`].
    pub async fn action(&self, op: OperationKind) -> Result<u64, Error> {
        self.action_for_generation(op, None).await
    }

    /// Trigger a generation-bound sandbox lifecycle operation on this exact connection.
    pub async fn action_for_generation(
        &self,
        op: OperationKind,
        expected_generation: Option<u64>,
    ) -> Result<u64, Error> {
        self.send_action(op, expected_generation, false).await
    }

    /// Explicitly wipe the active sandbox disk and every orphaned generation on
    /// disk on this exact connection.
    pub async fn reset_all_generations(&self) -> Result<u64, Error> {
        self.send_action(OperationKind::ResetDisk, None, true).await
    }

    async fn send_action(
        &self,
        op: OperationKind,
        expected_generation: Option<u64>,
        all_generations: bool,
    ) -> Result<u64, Error> {
        let (core, pinned) = (self.core.clone(), self.link.clone());
        self.runtime
            .run(async move {
                let link = current_matching_link(&core, &pinned)?;
                let ask = Ask::Action { kind: op, expected_generation, all_generations };
                match core.ask_sandbox(&link, ask).await? {
                    ServerMsg::Sandbox { reply: Reply::Accepted { operation_id }, .. } => Ok(operation_id),
                    other => Err(unexpected(other)),
                }
            })
            .await?
    }

    /// Validate and add a host project folder mount on this exact connection.
    pub async fn add_mount(&self, host_path: String) -> Result<State, Error> {
        self.add_mount_for_generation(host_path, None).await
    }

    /// Validate and add a host project folder mount bound to an
    /// `expected_generation` on this exact connection.
    pub async fn add_mount_for_generation(
        &self,
        host_path: String,
        expected_generation: Option<u64>,
    ) -> Result<State, Error> {
        self.ask_state(Ask::AddMount { host_path, expected_generation }).await
    }

    /// Remove a host project folder mount on this exact connection.
    pub async fn remove_mount(&self, guest_name: String, expected_host_path: Option<String>) -> Result<State, Error> {
        self.ask_state(Ask::RemoveMount { guest_name, expected_host_path }).await
    }

    /// Clone a host project folder into the running sandbox on this exact connection.
    pub async fn clone_project(&self, host_path: String, project_name: Option<String>) -> Result<SandboxCloned, Error> {
        self.clone_project_for_target(host_path, project_name, None, None).await
    }

    /// Clone a host project folder into a confirmed sandbox generation and key
    /// on this exact connection.
    pub async fn clone_project_for_target(
        &self,
        host_path: String,
        project_name: Option<String>,
        expected_generation: Option<u64>,
        expected_verified_key: Option<String>,
    ) -> Result<SandboxCloned, Error> {
        let (core, pinned) = (self.core.clone(), self.link.clone());
        self.runtime
            .run(async move {
                let link = current_matching_link(&core, &pinned)?;
                let ask = Ask::CloneProject { host_path, project_name, expected_generation, expected_verified_key };
                let res = core.ask_sandbox(&link, ask).await;
                match res.map_err(|e| match e {
                    Error::Refused(why) => Error::Refused(peer_text(&why)),
                    other => other,
                })? {
                    ServerMsg::Sandbox { reply: Reply::Cloned { guest_path, method }, .. } => {
                        Ok(SandboxCloned { guest_path: path_safe(&guest_path), method: peer_text(&method) })
                    }
                    other => Err(unexpected(other)),
                }
            })
            .await?
    }

    async fn ask_state(&self, ask: Ask) -> Result<State, Error> {
        let (core, pinned) = (self.core.clone(), self.link.clone());
        self.runtime
            .run(async move {
                let link = current_matching_link(&core, &pinned)?;
                match core.ask_sandbox(&link, ask).await? {
                    ServerMsg::Sandbox { reply: Reply::State(state), .. } => {
                        Ok(core.sandbox_told_safe(&link, state_safe_to_show(*state)))
                    }
                    other => Err(unexpected(other)),
                }
            })
            .await?
    }
}

fn current_matching_link(core: &Core, pinned: &Weak<Link>) -> Result<Arc<Link>, Error> {
    let link = pinned.upgrade().ok_or(Error::Disconnected)?;
    let cur = core.current()?;
    if !Arc::ptr_eq(&cur, &link) {
        return Err(Error::Disconnected);
    }
    Ok(link)
}
