//! Reading the holder: each message it sends, untrusted, passed to the
//! terminal or exec it is for, and each start answered.

use super::input::tell_let_go;
use super::{Begun, ExecEvent, Link, is_folder};
use crate::log::log;
use crate::{Daemon, TaskGuard};
use std::sync::{Arc, Weak};
use tokio::io::AsyncRead;
use yori_proto::holder::{self as hp, FromHolder, Received};
use yori_proto::{MAX_EXEC_OUTPUT, Stream, recv_frame};

impl Link {
    /// Start reading the holder: output to its terminals, exits and the end of
    /// the connection to the daemon.
    pub fn start<R: AsyncRead + Unpin + Send + 'static>(self: &Arc<Self>, mut rd: hp::Reader<R>, daemon: Weak<Daemon>) {
        let link = Arc::downgrade(self);
        let reader = TaskGuard::spawn(async move {
            loop {
                let frame = recv_frame(&mut rd).await;
                let (Some(link), Some(daemon)) = (link.upgrade(), daemon.upgrade()) else { return };
                let received = match frame {
                    Ok(Some(frame)) => link.speaks.decode(&frame),
                    Ok(None) => return daemon.holder_gone(&link, "it hung up"),
                    Err(e) => Err(e),
                };
                match received {
                    Ok(Received::Message(msg)) => link.dispatch(&daemon, msg),
                    // A later release's, which it sends only to a daemon
                    // whose capabilities say it reads it.
                    Ok(Received::Unknown) => {}
                    Ok(Received::Refused(why)) => {
                        log!(daemon.config.log, "yori: a message from holder {} was refused: {why}", link.hello.pid);
                    }
                    Err(e) => return daemon.holder_gone(&link, &format!("{e:#}")),
                }
            }
        });
        self.tasks.lock().unwrap().push(reader);
    }

    pub(super) fn dispatch(self: &Arc<Self>, daemon: &Daemon, msg: FromHolder) {
        match msg {
            FromHolder::CheckedPasted { request, result } => self.checked_pasted(request, result),
            FromHolder::Started { started, folder } => self.started(started, folder.filter(|f| is_folder(f))),
            FromHolder::SpawnFailed { id, reason } => {
                let was_exec = {
                    let mut inner = self.inner.lock().unwrap();
                    if let Some(tx) = inner.pending.remove(&id) {
                        let _ = tx.send(Err(reason));
                    }
                    inner.execs.remove(&id).is_some()
                };
                // An exec that never started leaves nothing behind: a holder
                // with nothing else to run exits, as after any exec.
                if was_exec {
                    daemon.exec_ended(self);
                }
            }
            FromHolder::Output { id, at, bytes } => {
                if let Some(s) = self.terminal(id) {
                    s.output(at, &bytes);
                }
            }
            FromHolder::Exited { id, code } => daemon.terminal_exited(self, id, code),
            FromHolder::ExecOutput { id, stderr, bytes } => {
                let mut inner = self.inner.lock().unwrap();
                if let Some(route) = inner.execs.get_mut(&id) {
                    let (stream, n) = if stderr { (Stream::Stderr, 1) } else { (Stream::Stdout, 0) };
                    let take = bytes.len().min(MAX_EXEC_OUTPUT - route.sent[n]);
                    route.cut[n] |= take < bytes.len();
                    if take > 0 {
                        route.sent[n] += take;
                        let mut bytes = bytes;
                        bytes.truncate(take);
                        let _ = route.tx.send(ExecEvent::Output(stream, bytes.into()));
                    }
                }
            }
            FromHolder::ExecEnded { id, code, signal, stdout_cut, stderr_cut } => {
                let route = self.inner.lock().unwrap().execs.remove(&id);
                if let Some(r) = route {
                    let (stdout_cut, stderr_cut) = (stdout_cut || r.cut[0], stderr_cut || r.cut[1]);
                    let _ = r.tx.send(ExecEvent::Ended { code, signal, stdout_cut, stderr_cut });
                }
                daemon.exec_ended(self);
            }
            FromHolder::Wrote { id, bytes } => tell_let_go(self.wrote(id, bytes)),
            msg @ (FromHolder::Program { .. } | FromHolder::Folder { .. } | FromHolder::InputMode { .. }) => {
                self.dispatch_terminal_meta(msg);
            }
            FromHolder::Limits(limits) => {
                let hit: Vec<u64> = limits.terminals.iter().filter(|t| t.hit).map(|t| t.id).collect();
                *self.limits.lock().unwrap() = Some(limits);
                for t in hit.into_iter().filter_map(|id| self.terminal(id)) {
                    t.hit_cap();
                }
            }
            // Only ever the first messages, read by `connect`.
            FromHolder::Terminals { .. } | FromHolder::Busy => {}
        }
    }

    fn dispatch_terminal_meta(&self, msg: FromHolder) {
        match msg {
            FromHolder::Program { id, program } => {
                if let Some(t) = self.terminal(id) {
                    t.set_program(program.and_then(yori_proto::Program::cleaned));
                }
            }
            FromHolder::Folder { id, folder } => {
                if let Some(t) = self.terminal(id) {
                    t.set_folder_read(folder.filter(|f| is_folder(f)));
                }
            }
            FromHolder::InputMode { id, mode } => {
                if let Some(t) = self.terminal(id) {
                    t.set_input_mode(mode);
                }
            }
            _ => {}
        }
    }

    /// A program started: its start is answered, and a terminal's counts as
    /// starting until the daemon watches it.
    fn started(&self, started: hp::Started, folder: Option<String>) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(tx) = inner.pending.remove(&started.id) {
            if !inner.execs.contains_key(&started.id) {
                inner.starting.insert(started.id);
            }
            let _ = tx.send(Ok(Begun { started, folder }));
        }
    }
}
