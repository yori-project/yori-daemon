//! The writer thread: each entry appended as it is decided and synced
//! within a second, whole files written, and the waits for it at a handover
//! and as the daemon stops.

use super::on_disk::{file, typing_file};
use super::{Held, History, Pending};
use crate::log::{Log, log};
use std::collections::{BTreeMap, VecDeque};
use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

/// What the writer thread is asked to do, in order.
pub(super) enum Op {
    /// Add these bytes (whole entries) to the end of session `id`'s file.
    Append { id: u64, bytes: Vec<u8> },
    /// Session `id`'s file is exactly these bytes now (its header too).
    Whole { id: u64, bytes: Vec<u8> },
    /// Session `id`'s typing entries' file is exactly these bytes now
    /// (`None`: it goes, having none).
    Typing { id: u64, bytes: Option<Vec<u8>> },
    /// Session `id`'s files go.
    Delete { id: u64 },
    /// Everything before this is written and synced: say so.
    Flush(tokio::sync::oneshot::Sender<()>),
}

impl History {
    /// A handover takes the state from here: nothing more is recorded, and
    /// what was is written and synced before this returns, so the next
    /// daemon reads it whole. What was held for a reconnect is read back
    /// by the next daemon from the entries themselves.
    pub async fn seal(&self) {
        {
            let mut inner = self.inner.lock().unwrap();
            // An invite's use can't be read back from the entries: it is
            // recorded now, on its own, rather than lost.
            let (invited, rest): (Vec<Pending>, Vec<Pending>) =
                std::mem::take(&mut inner.pending).into_iter().partition(|p| matches!(p.held, Held::Invited { .. }));
            inner.pending = rest;
            if !inner.stopped {
                for p in invited {
                    self.release(&mut inner, p);
                }
                // Typing entries are finished, their counts written.
                for (id, log) in &mut inner.sessions {
                    self.finish_typing(*id, log);
                }
            }
            inner.sealed = true;
        }
        self.flush().await;
    }

    /// The handover failed: recording goes on.
    pub fn unseal(&self) {
        self.inner.lock().unwrap().sealed = false;
    }

    /// Wait until everything recorded so far is written and synced.
    pub async fn flush(&self) {
        let (done, written) = tokio::sync::oneshot::channel();
        if self.send(Op::Flush(done)) {
            let _ = written.await;
        }
    }

    /// From now on, write nothing: wait for the writer to finish what it
    /// was given (blocking), as [`crate::Daemon::stop_writing`] does.
    pub fn stop(&self) {
        {
            let mut inner = self.inner.lock().unwrap();
            if !inner.stopped && !inner.sealed {
                // Typing entries are finished, their counts written.
                for (id, log) in &mut inner.sessions {
                    self.finish_typing(*id, log);
                }
            }
            inner.stopped = true;
        }
        self.writer.lock().unwrap().take();
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
    }

    /// Hand `op` to the writer: whether there is one to take it. Nothing is
    /// written of a session whose files a newer build wrote.
    pub(super) fn send(&self, op: Op) -> bool {
        let session = match &op {
            Op::Append { id, .. } | Op::Whole { id, .. } | Op::Typing { id, .. } | Op::Delete { id } => Some(*id),
            Op::Flush(_) => None,
        };
        if session.is_some_and(|id| self.left.lock().unwrap().contains(&id)) {
            return false;
        }
        match &*self.writer.lock().unwrap() {
            Some(w) => w.send(op).is_ok(),
            None => {
                // Nothing to write to: a flush is done at once.
                if let Op::Flush(done) = op {
                    let _ = done.send(());
                }
                false
            }
        }
    }
}

/// The writer thread: each op in order, syncing what it wrote within a
/// second (and at once when asked), until its sender goes.
pub(super) fn write_all(dir: &Path, ops: &std::sync::mpsc::Receiver<Op>, log: &Log) {
    let mut dirty: BTreeMap<u64, std::fs::File> = BTreeMap::new();
    let mut made = false;
    let sync = |dirty: &mut BTreeMap<u64, std::fs::File>| {
        for (_, f) in std::mem::take(dirty) {
            let _ = f.sync_data();
        }
    };
    let mut waiting: VecDeque<Op> = VecDeque::new();
    loop {
        let op = match waiting.pop_front() {
            Some(op) => op,
            None => match ops.recv_timeout(Duration::from_secs(1)) {
                Ok(op) => {
                    // Whatever else is waiting comes too: a typing file
                    // written again later in it is written once, as it is
                    // last (the same in the end, and no older on disk).
                    waiting.push_back(op);
                    waiting.extend(ops.try_iter());
                    let mut later: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
                    let mut kept: VecDeque<Op> = VecDeque::new();
                    for op in std::mem::take(&mut waiting).into_iter().rev() {
                        if let Op::Typing { id, .. } = &op
                            && !later.insert(*id)
                        {
                            continue;
                        }
                        kept.push_front(op);
                    }
                    waiting = kept;
                    continue;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    sync(&mut dirty);
                    continue;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            },
        };
        if !made && !matches!(op, Op::Flush(_)) {
            made = make_dir(dir, log);
        }
        match op {
            Op::Append { id, bytes } => {
                use std::os::unix::fs::OpenOptionsExt as _;
                let path = file(dir, id);
                let opened = std::fs::OpenOptions::new().append(true).mode(0o600).open(&path);
                let appended = opened.and_then(|mut f| {
                    let before = f.metadata()?.len();
                    match f.write_all(&bytes) {
                        Ok(()) => Ok(f),
                        // Never part of an entry: the file stays whole, this
                        // entry missing from it.
                        Err(e) => {
                            let _ = f.set_len(before);
                            Err(e)
                        }
                    }
                });
                match appended {
                    Ok(f) => drop(dirty.insert(id, f)),
                    Err(e) => log!(log, "yori: couldn't add to {}: {e}", path.display()),
                }
            }
            Op::Whole { id, bytes } => {
                dirty.remove(&id);
                if let Err(e) = crate::state::write_atomic(&file(dir, id), &bytes) {
                    log!(log, "yori: couldn't write a session's history: {e:#}");
                }
            }
            Op::Typing { id, bytes } => {
                let path = typing_file(dir, id);
                let written = match bytes {
                    Some(bytes) => crate::state::write_atomic(&path, &bytes),
                    None => std::fs::remove_file(&path)
                        .or_else(|e| match e.kind() {
                            std::io::ErrorKind::NotFound => Ok(()),
                            _ => Err(e),
                        })
                        .map_err(anyhow::Error::from),
                };
                if let Err(e) = written {
                    log!(log, "yori: couldn't write a session's typing entries: {e:#}");
                }
            }
            Op::Delete { id } => {
                dirty.remove(&id);
                let _ = std::fs::remove_file(file(dir, id));
                let _ = std::fs::remove_file(typing_file(dir, id));
            }
            Op::Flush(done) => {
                sync(&mut dirty);
                let _ = done.send(());
            }
        }
    }
    sync(&mut dirty);
}

/// Make the histories' folder (0700) inside `state/` (never `state/`
/// itself, which a daemon makes as it starts): whether it is there.
fn make_dir(dir: &Path, log: &Log) -> bool {
    use std::os::unix::fs::DirBuilderExt as _;
    if dir.parent().is_none_or(|p| !p.is_dir()) {
        return false;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            log!(log, "yori: couldn't make {}: {e}", dir.display());
            false
        }
        _ => true,
    }
}
