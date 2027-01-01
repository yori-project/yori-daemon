//! Daemon-owned sandbox VM supervision: live state watch, configuration,
//! lifecycle actions, project folder mounts, and isolated project cloning.

#[path = "sandbox_session.rs"]
mod session;

pub use session::SandboxSession;

use super::{Core, Link, speech::Speech};
use crate::{Client, Error, Runtime, peer_text};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::watch;
use yori_net::name::shown_lines;
use yori_proto::sandbox::{Ask, Config, ConfigPatch, Mount, OperationKind, OperationOutcome, Progress, Reply, State};
use yori_proto::{ClientMsg, Refusal, ServerMsg, capability};

#[derive(Clone)]
pub(super) enum WatchItem {
    State(Arc<State>),
    Unsupported(String),
    Failed(String),
    Closed,
}

/// Live sandbox state stream plus per-link revision tracking so daemon
/// reconnects reset daemon-side revision tracking, reject stale messages from
/// superseded links, and expose strictly monotonic client-side `state_rev`.
pub(super) struct Told {
    tx: watch::Sender<Option<WatchItem>>,
    rev: Mutex<(Weak<Link>, u64, u64)>,
}

impl Default for Told {
    fn default() -> Self {
        Self { tx: watch::channel(None).0, rev: Mutex::new((Weak::new(), 0, 0)) }
    }
}

impl Told {
    pub(super) fn subscribe(&self) -> watch::Receiver<Option<WatchItem>> {
        self.tx.subscribe()
    }

    pub(super) fn receiver_count(&self) -> usize {
        self.tx.receiver_count()
    }

    pub(super) fn close(&self) {
        let _guard = self.rev.lock().unwrap();
        self.tx.send_replace(Some(WatchItem::Closed));
    }
}

/// Outcome of cloning a host project folder into the running sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxCloned {
    /// Destination path inside the sandbox VM.
    pub guest_path: String,
    /// Transfer method used by the host helper (e.g. `git-bundle` or `tar`).
    pub method: String,
}

impl Client {
    /// Whether the connected daemon advertises the `sandbox` capability.
    pub fn supports_sandbox(&self) -> bool {
        self.core.current().is_ok_and(|link| link.can_sandbox())
    }

    /// Subscribe to the host daemon's live sandbox state (and every subsequent
    /// change or progress update, resuming automatically on reconnect).
    pub async fn watch_sandbox(&self) -> Result<SandboxNews, Error> {
        let core = self.core.clone();
        let told = core.news.sandbox.subscribe();
        let link = self
            .runtime
            .run(async move {
                let link = core.current()?;
                core.watch_sandbox(&link).await?;
                Ok::<_, Error>(Arc::downgrade(&link))
            })
            .await??;
        Ok(SandboxNews { told, read_one: false, core: self.core.clone(), link, runtime: self.runtime.clone() })
    }

    /// Validate and persist desired sandbox configuration, returning the
    /// refreshed state.
    pub async fn sandbox_save_config(&self, config: Config) -> Result<State, Error> {
        self.ask_sandbox_state(Ask::SaveConfig(config)).await
    }

    /// Atomically apply a partial configuration patch under the daemon's
    /// config lock, returning the refreshed state.
    pub async fn sandbox_patch_config(&self, patch: ConfigPatch) -> Result<State, Error> {
        self.ask_sandbox_state(Ask::PatchConfig(patch)).await
    }

    /// Start a long-running sandbox lifecycle operation (`Start`, `Stop`,
    /// `Restart`, `ResetDisk`, `RepairImage`), returning its operation ID.
    /// `ResetDisk` resets only the active generation and never sweeps orphaned
    /// generations; call [`Self::sandbox_reset_all_generations`] for recovery sweeps.
    pub async fn sandbox_action(&self, op: OperationKind) -> Result<u64, Error> {
        self.sandbox_action_for_generation(op, None).await
    }

    /// Start a long-running sandbox lifecycle operation bound to an
    /// `expected_generation` confirmed by the user.
    pub async fn sandbox_action_for_generation(
        &self,
        op: OperationKind,
        expected_generation: Option<u64>,
    ) -> Result<u64, Error> {
        self.send_sandbox_action(op, expected_generation, false).await
    }

    /// Explicitly wipe the active sandbox disk and every orphaned generation on
    /// disk (the SDK equivalent of `yori sandbox reset --yes --all-generations`).
    pub async fn sandbox_reset_all_generations(&self) -> Result<u64, Error> {
        self.send_sandbox_action(OperationKind::ResetDisk, None, true).await
    }

    async fn send_sandbox_action(
        &self,
        op: OperationKind,
        expected_generation: Option<u64>,
        all_generations: bool,
    ) -> Result<u64, Error> {
        let core = self.core.clone();
        self.runtime
            .run(async move {
                let ask = Ask::Action { kind: op, expected_generation, all_generations };
                match core.ask_sandbox(&*core.current()?, ask).await? {
                    ServerMsg::Sandbox { reply: Reply::Accepted { operation_id }, .. } => Ok(operation_id),
                    other => Err(unexpected(other)),
                }
            })
            .await?
    }

    /// Validate and add a host project folder mount, returning the updated state.
    pub async fn sandbox_add_mount(&self, host_path: String) -> Result<State, Error> {
        self.sandbox_add_mount_for_generation(host_path, None).await
    }

    /// Validate and add a host project folder mount bound to an
    /// `expected_generation` (`Some(0)` expects no active generation yet).
    pub async fn sandbox_add_mount_for_generation(
        &self,
        host_path: String,
        expected_generation: Option<u64>,
    ) -> Result<State, Error> {
        self.ask_sandbox_state(Ask::AddMount { host_path, expected_generation }).await
    }

    /// Remove a host project folder mount by its guest name, returning the
    /// updated state.
    pub async fn sandbox_remove_mount(&self, guest_name: String) -> Result<State, Error> {
        self.ask_sandbox_state(Ask::RemoveMount { guest_name, expected_host_path: None }).await
    }

    async fn ask_sandbox_state(&self, ask: Ask) -> Result<State, Error> {
        let core = self.core.clone();
        self.runtime
            .run(async move {
                let link = core.current()?;
                match core.ask_sandbox(&link, ask).await? {
                    ServerMsg::Sandbox { reply: Reply::State(state), .. } => {
                        let safe = state_safe_to_show(*state);
                        Ok(core.sandbox_told_safe(&link, safe))
                    }
                    other => Err(unexpected(other)),
                }
            })
            .await?
    }

    /// Clone a host project folder into the running sandbox's isolated disk.
    pub async fn sandbox_clone_project(
        &self,
        host_path: String,
        project_name: Option<String>,
    ) -> Result<SandboxCloned, Error> {
        self.sandbox_clone_project_for_target(host_path, project_name, None, None).await
    }

    /// Clone a host project folder into a confirmed sandbox generation and key.
    pub async fn sandbox_clone_project_for_target(
        &self,
        host_path: String,
        project_name: Option<String>,
        expected_generation: Option<u64>,
        expected_verified_key: Option<String>,
    ) -> Result<SandboxCloned, Error> {
        let core = self.core.clone();
        self.runtime
            .run(async move {
                let ask = Ask::CloneProject { host_path, project_name, expected_generation, expected_verified_key };
                let res = core.ask_sandbox(&*core.current()?, ask).await;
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
}

/// Live stream of sandbox state snapshots, always delivering the latest.
pub struct SandboxNews {
    told: watch::Receiver<Option<WatchItem>>,
    read_one: bool,
    core: Arc<Core>,
    link: Weak<Link>,
    runtime: Arc<Runtime>,
}

impl SandboxNews {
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
        loop {
            if self.read_one {
                if matches!(self.told.borrow().as_ref(), Some(WatchItem::Closed)) {
                    return Ok(None);
                }
                if self.told.changed().await.is_err() {
                    return Ok(None);
                }
            }
            self.read_one = true;
            match self.told.borrow_and_update().clone() {
                Some(WatchItem::State(state)) => return Ok(Some(state)),
                Some(WatchItem::Unsupported(why)) => return Err(Error::Unsupported(why)),
                Some(WatchItem::Failed(why)) => return Err(Error::Refused(why)),
                Some(WatchItem::Closed) => return Ok(None),
                None => {}
            }
        }
    }
}

impl Link {
    pub(super) fn can_sandbox(&self) -> bool {
        matches!(self.speech, Speech::One) && self.capabilities.iter().any(|c| c == capability::SANDBOX)
    }
}

impl Core {
    async fn ask_sandbox(&self, link: &Link, ask: Ask) -> Result<ServerMsg, Error> {
        if !link.can_sandbox() {
            return Err(Error::Unsupported(format!(
                "update Yori on this machine to {} or later to manage its sandbox",
                capability::SANDBOX_SINCE
            )));
        }
        let id = self.id();
        link.ask(id, ClientMsg::Sandbox { id, ask }).await.map_err(sanitize_sandbox_error)
    }

    async fn watch_sandbox(&self, link: &Arc<Link>) -> Result<(), Error> {
        match self.ask_sandbox(link, Ask::Watch).await? {
            ServerMsg::Sandbox { reply: Reply::State(state), .. } => {
                self.sandbox_told(link, *state);
                Ok(())
            }
            other => Err(unexpected(other)),
        }
    }

    pub(super) fn sandbox_told(&self, link: &Arc<Link>, state: State) {
        let _ = self.sandbox_told_safe(link, state_safe_to_show(state));
    }

    fn sandbox_told_safe(&self, link: &Arc<Link>, mut safe: State) -> State {
        let mut guard = self.news.sandbox.rev.lock().unwrap();
        let now = self.link.borrow();
        let is_current = !self.closed.load(std::sync::atomic::Ordering::Acquire)
            && now.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, link));
        if !is_current {
            // Keep stale superseded-link replies strictly in the client
            // revision domain so raw daemon revisions never outrank newer snapshots.
            safe.state_rev = guard.2.saturating_sub(1);
            return safe;
        }
        let same_link = guard.0.upgrade().is_some_and(|prev| Arc::ptr_eq(&prev, link));
        if !same_link {
            guard.0 = Arc::downgrade(link);
            guard.1 = 0;
        } else if safe.state_rev > 0 && safe.state_rev < guard.1 {
            safe.state_rev = guard.2.saturating_sub(1);
            return safe;
        }
        guard.1 = guard.1.max(safe.state_rev);
        guard.2 = guard.2.saturating_add(1).max(2);
        safe.state_rev = guard.2;
        self.news.sandbox.tx.send_replace(Some(WatchItem::State(Arc::new(safe.clone()))));
        safe
    }

    fn publish_sandbox_watch_item_if_current(&self, link: &Arc<Link>, item: WatchItem) {
        let _guard = self.news.sandbox.rev.lock().unwrap();
        let now = self.link.borrow();
        if !self.closed.load(std::sync::atomic::Ordering::Acquire)
            && now.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, link))
        {
            self.news.sandbox.tx.send_replace(Some(item));
        }
    }

    pub(super) fn resume_sandbox(self: &Arc<Self>, link: &Arc<Link>) {
        if self.news.sandbox.receiver_count() == 0 {
            return;
        }
        if !link.can_sandbox() {
            let why =
                format!("update Yori on this machine to {} or later to manage its sandbox", capability::SANDBOX_SINCE);
            self.publish_sandbox_watch_item_if_current(link, WatchItem::Unsupported(why));
            return;
        }
        let (core, link) = (self.clone(), link.clone());
        tokio::spawn(async move {
            if let Err(e) = core.watch_sandbox(&link).await {
                tracing::warn!("couldn't watch the machine's sandbox: {e}");
                let item = match e {
                    Error::Unsupported(why) => WatchItem::Unsupported(peer_text(&why)),
                    other => WatchItem::Failed(peer_text(&other.to_string())),
                };
                core.publish_sandbox_watch_item_if_current(&link, item);
            }
        });
    }
}

fn state_safe_to_show(state: State) -> State {
    State {
        unsupported_reason: peer_text(&state.unsupported_reason),
        config: Config {
            name: peer_text(&state.config.name),
            // Keep authoritative `host_path` lossless so round-tripping `Config`
            // back to `SaveConfig` never rewrites a real path to another folder.
            mounts: state
                .config
                .mounts
                .into_iter()
                .map(|m| Mount { host_path: m.host_path, guest_name: peer_text(&m.guest_name) })
                .collect(),
            ..state.config
        },
        verified_public_key: peer_text(&state.verified_public_key),
        verified_fingerprint: peer_text(&state.verified_fingerprint),
        udp_addr: peer_text(&state.udp_addr),
        progress: state.progress.map(|p| Progress { label: peer_text(&p.label), ..p }),
        last_operation: state.last_operation.map(|o| OperationOutcome { error: o.error.map(|e| peer_text(&e)), ..o }),
        detail: peer_text(&state.detail),
        problems: state.problems.into_iter().map(|p| peer_text(&p)).collect(),
        effective_mounts: state.effective_mounts.map(|ms| {
            ms.into_iter().map(|m| Mount { host_path: m.host_path, guest_name: peer_text(&m.guest_name) }).collect()
        }),
        ..state
    }
}

fn sanitize_sandbox_error(err: Error) -> Error {
    match err {
        Error::Refused(msg) => Error::Refused(peer_text(&msg)),
        other => other,
    }
}

fn path_safe(path: &str) -> String {
    shown_lines(path).replace('\n', " ")
}

fn unexpected(answer: ServerMsg) -> Error {
    match answer {
        ServerMsg::Refused { refusal: Refusal::NotFound, .. } => Error::Refused("sandbox mount not found".into()),
        ServerMsg::Refused { .. } => {
            Error::Refused("sandbox management is only allowed for a local owner of this machine".into())
        }
        _ => Error::NotAnswered("unexpected answer about sandbox".into()),
    }
}
