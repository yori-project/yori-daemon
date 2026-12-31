//! Daemon-owned sandbox VM supervision: live state watch, configuration,
//! lifecycle actions, project folder mounts, and isolated project cloning.

use super::{Core, Link, speech::Speech};
use crate::{Client, Error, Runtime, peer_text};
use std::sync::Arc;
use tokio::sync::watch;
use yori_net::name::shown_lines;
use yori_proto::sandbox::{Ask, Config, Mount, OperationKind, OperationOutcome, Progress, Reply, State};
use yori_proto::{ClientMsg, Refusal, ServerMsg, capability};

/// The latest sandbox snapshot; none before the first.
pub(super) type Told = watch::Sender<Option<Arc<State>>>;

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
        self.runtime.run(async move { core.watch_sandbox(&*core.current()?).await }).await??;
        Ok(SandboxNews { told, read_one: false, _runtime: self.runtime.clone() })
    }

    /// Validate and persist desired sandbox configuration, returning the
    /// refreshed state.
    pub async fn sandbox_save_config(&self, config: Config) -> Result<State, Error> {
        let core = self.core.clone();
        self.runtime
            .run(async move {
                match core.ask_sandbox(&*core.current()?, Ask::SaveConfig(config)).await? {
                    ServerMsg::Sandbox { reply: Reply::State(state), .. } => {
                        let safe = state_safe_to_show(*state);
                        core.news.sandbox.send_replace(Some(Arc::new(safe.clone())));
                        Ok(safe)
                    }
                    other => Err(unexpected(other)),
                }
            })
            .await?
    }

    /// Start a long-running sandbox lifecycle operation (`Start`, `Stop`,
    /// `Restart`, `ResetDisk`, `RepairImage`), returning its operation ID.
    pub async fn sandbox_action(&self, op: OperationKind) -> Result<u64, Error> {
        let core = self.core.clone();
        self.runtime
            .run(async move {
                match core.ask_sandbox(&*core.current()?, Ask::Action(op)).await? {
                    ServerMsg::Sandbox { reply: Reply::Accepted { operation_id }, .. } => Ok(operation_id),
                    other => Err(unexpected(other)),
                }
            })
            .await?
    }

    /// Validate and add a host project folder mount, returning the updated state.
    pub async fn sandbox_add_mount(&self, host_path: String) -> Result<State, Error> {
        let core = self.core.clone();
        self.runtime
            .run(async move {
                match core.ask_sandbox(&*core.current()?, Ask::AddMount { host_path }).await? {
                    ServerMsg::Sandbox { reply: Reply::State(state), .. } => {
                        let safe = state_safe_to_show(*state);
                        core.news.sandbox.send_replace(Some(Arc::new(safe.clone())));
                        Ok(safe)
                    }
                    other => Err(unexpected(other)),
                }
            })
            .await?
    }

    /// Remove a host project folder mount by its guest name, returning the
    /// updated state.
    pub async fn sandbox_remove_mount(&self, guest_name: String) -> Result<State, Error> {
        let core = self.core.clone();
        self.runtime
            .run(async move {
                match core.ask_sandbox(&*core.current()?, Ask::RemoveMount { guest_name }).await? {
                    ServerMsg::Sandbox { reply: Reply::State(state), .. } => {
                        let safe = state_safe_to_show(*state);
                        core.news.sandbox.send_replace(Some(Arc::new(safe.clone())));
                        Ok(safe)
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
        let core = self.core.clone();
        self.runtime
            .run(async move {
                match core.ask_sandbox(&*core.current()?, Ask::CloneProject { host_path, project_name }).await? {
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
    told: watch::Receiver<Option<Arc<State>>>,
    read_one: bool,
    _runtime: Arc<Runtime>,
}

impl SandboxNews {
    /// The next snapshot not yet read, immediately if one is already waiting.
    /// Returns `None` once the client is closed.
    pub async fn next(&mut self) -> Option<Arc<State>> {
        loop {
            if self.read_one {
                self.told.changed().await.ok()?;
            }
            self.read_one = true;
            if let Some(state) = self.told.borrow_and_update().clone() {
                return Some(state);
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
        link.ask(id, ClientMsg::Sandbox { id, ask }).await
    }

    async fn watch_sandbox(&self, link: &Link) -> Result<(), Error> {
        match self.ask_sandbox(link, Ask::Watch).await? {
            ServerMsg::Sandbox { reply: Reply::State(state), .. } => {
                self.sandbox_told(*state);
                Ok(())
            }
            other => Err(unexpected(other)),
        }
    }

    pub(super) fn sandbox_told(&self, state: State) {
        self.news.sandbox.send_replace(Some(Arc::new(state_safe_to_show(state))));
    }

    pub(super) fn resume_sandbox(self: &Arc<Self>, link: &Arc<Link>) {
        if self.news.sandbox.receiver_count() == 0 || !link.can_sandbox() {
            return;
        }
        let (core, link) = (self.clone(), link.clone());
        tokio::spawn(async move {
            if let Err(e) = core.watch_sandbox(&link).await {
                tracing::warn!("couldn't watch the machine's sandbox: {e}");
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
        ..state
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
