//! Live app requests have their own queues. They never enter Events or history.

mod limits;

use crate::grant::{MadeFrom, Peer};
use crate::task_guard::TaskGuard;
use crate::{Conn, Daemon};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;
use std::path::Path;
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
    fn still_owns(&self, peer: Peer) -> bool {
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
    match &ask {
        OpenInApp::File(f) => ensure!(Path::new(&f.path).is_file(), "expected an existing regular file"),
        OpenInApp::Changes(c) => ensure!(Path::new(&c.folder).is_dir(), "expected an existing folder"),
    }
    Ok(ask)
}

#[cfg(test)]
mod tests;
