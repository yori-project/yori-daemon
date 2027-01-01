//! Live app requests have their own queues. They never enter Events or history.

mod limits;

use crate::grant::{MadeFrom, Peer};
use crate::task_guard::TaskGuard;
use crate::{Conn, Daemon};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;
use tokio::sync::mpsc;
use yori_proto::agent_tools::{OpenAsked, OpenInApp};
use yori_proto::{Refusal, ServerMsg, capability};

const QUEUE: usize = 8;
const MAX_PATH: usize = 4096;

#[derive(Default)]
pub(crate) struct AppActions {
    listeners: Mutex<BTreeMap<u64, Listener>>,
    limits: Mutex<limits::Limits>,
}

struct Listener {
    conn: Conn,
    queue: mpsc::Sender<(Peer, OpenAsked)>,
    _sender: TaskGuard,
}

impl AppActions {
    pub(crate) fn forget(&self, id: u64) {
        self.listeners.lock().unwrap().remove(&id);
    }
}

impl Daemon {
    pub(crate) async fn open_in_app(&self, conn: &Conn, id: u64, ask: OpenInApp) -> Result<ServerMsg> {
        if let Err(refusal) = self.local_owner(conn) {
            return Ok(ServerMsg::Refused { id, refusal });
        }
        let terminal_id = conn.caller.terminal();
        if !self.app_actions.limits.lock().unwrap().take(terminal_id, Instant::now()) {
            return Ok(ServerMsg::Refused { id, refusal: Refusal::Busy });
        }
        validate(&ask)?;
        let target = tokio::task::spawn_blocking(move || existing(ask)).await??;
        self.not_handing_over()?;
        if let Err(refusal) = self.local_owner(conn) {
            return Ok(ServerMsg::Refused { id, refusal });
        }
        let event = OpenAsked { terminal_id, target };
        let delivered_to = u32::try_from(self.broadcast_open(conn.peer, event))?;
        Ok(ServerMsg::OpenedInApp { id, delivered_to })
    }

    fn broadcast_open(&self, from: Peer, event: OpenAsked) -> usize {
        let listeners = self.app_actions.listeners.lock().unwrap();
        listeners
            .values()
            .filter(|listener| {
                !listener.conn.out.is_closed()
                    && self.owner(&listener.conn).is_ok()
                    && listener.queue.try_send((from, event.clone())).is_ok()
            })
            .count()
    }

    pub(crate) fn watch_app_actions(&self, conn: &Conn, id: u64) -> ServerMsg {
        if let Err(refusal) = self.owner(conn) {
            return ServerMsg::Refused { id, refusal };
        }
        self.app_actions.listeners.lock().unwrap().entry(conn.id).or_insert_with(|| {
            let (queue, mut pending) = mpsc::channel(QUEUE);
            let me = self.me.clone();
            let to = conn.clone();
            let sender = TaskGuard::spawn(async move {
                while let Some((from, event)) = pending.recv().await {
                    let Ok(room) = to.out.reserve().await else { break };
                    let Some(daemon) = me.upgrade() else { break };
                    // The caller may already have closed its CLI connection.
                    if daemon.still_owns(from) && daemon.owner(&to).is_ok() && daemon.not_handing_over().is_ok() {
                        room.send((0, ServerMsg::OpenAsked(event)));
                    }
                }
            });
            Listener { conn: conn.clone(), queue, _sender: sender }
        });
        ServerMsg::Done { id }
    }

    fn local_owner(&self, conn: &Conn) -> Result<(), Refusal> {
        if conn.peer.is_network() {
            return Err(Refusal::NotAllowed);
        }
        self.owner(conn)
    }

    fn owner(&self, conn: &Conn) -> Result<(), Refusal> {
        if !conn.grant.owns_machine()
            || !conn.capabilities.iter().any(|c| c == capability::AGENT_TOOLS)
            || conn.hangup.borrow().is_some()
            || !self.still_owns(conn.peer)
        {
            return Err(Refusal::NotAllowed);
        }
        if let MadeFrom::Terminal(id) = conn.caller
            && !id.and_then(|id| self.terminal_by_id(id)).is_some_and(|t| t.is_running())
        {
            return Err(Refusal::Ended);
        }
        Ok(())
    }

    // A machine grant is immutable. Check its backing key as well, even
    // during the gap between a trust change and connection teardown.
    pub(crate) fn still_owns(&self, peer: Peer) -> bool {
        let Peer::Key { key, network } = peer else { return true };
        if self.trust.changing_keys.lock().unwrap().contains(key.as_bytes()) {
            return false;
        }
        if let Some(trusted) = self.identity.trusted(&key) {
            return trusted.owner;
        }
        !network && self.trust.keyed.lock().unwrap().get(key.as_bytes()).is_some_and(crate::grant::Grant::owns_machine)
    }
}

fn validate(ask: &OpenInApp) -> Result<()> {
    match ask {
        OpenInApp::File(f) => {
            check_path(&f.path)?;
            ensure!(f.line != Some(0) && f.column != Some(0), "line and column start at one");
            if let Some(end) = f.end_line {
                ensure!(f.line.is_some_and(|line| end >= line), "end line requires a start line no later than it");
            }
        }
        OpenInApp::Changes(c) => {
            check_path(&c.folder)?;
            if let Some(file) = &c.file {
                check_path(file)?;
            }
        }
    }
    Ok(())
}

fn check_path(path: &str) -> Result<()> {
    ensure!(
        path.len() <= MAX_PATH && !path.contains('\0') && Path::new(path).is_absolute(),
        "expected an absolute path without NUL, at most {MAX_PATH} bytes"
    );
    Ok(())
}

fn existing(ask: OpenInApp) -> Result<OpenInApp> {
    match ask {
        OpenInApp::File(mut f) => {
            let resolved = canonical_existing(&f.path)?;
            ensure!(resolved.is_file(), "expected an existing regular file");
            f.path = utf8_path(resolved)?;
            Ok(OpenInApp::File(f))
        }
        OpenInApp::Changes(mut c) => {
            let folder = canonical_existing(&c.folder)?;
            ensure!(folder.is_dir(), "expected an existing folder");
            c.folder = utf8_path(folder)?;
            if let Some(file) = c.file.take() {
                c.file = Some(utf8_path(canonical_with_missing(&file)?)?);
            }
            Ok(OpenInApp::Changes(c))
        }
    }
}

fn canonical_existing(path: &str) -> Result<PathBuf> {
    std::fs::canonicalize(path).map_err(|_| anyhow::anyhow!("path does not exist or cannot be resolved"))
}

fn canonical_with_missing(path: &str) -> Result<PathBuf> {
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return Ok(resolved);
    }
    let lexical = normalize_lexical(Path::new(path));
    let mut missing = Vec::new();
    let mut cursor = lexical.as_path();
    while let Some(name) = cursor.file_name() {
        let Some(parent) = cursor.parent() else { break };
        missing.push(name.to_os_string());
        cursor = parent;
        if let Ok(mut base) = std::fs::canonicalize(cursor) {
            for part in missing.into_iter().rev() {
                base.push(part);
            }
            return Ok(base);
        }
    }
    Ok(lexical)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn utf8_path(path: PathBuf) -> Result<String> {
    let text = path.into_os_string().into_string().map_err(|_| anyhow::anyhow!("resolved path is not UTF-8"))?;
    check_path(&text)?;
    Ok(text)
}

#[cfg(test)]
mod tests;
