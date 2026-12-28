//! An exec on a channel of its own (protocol.md, "Exec, files and put"): the
//! daemon decides it (an Owner of the machine only), runs the command through
//! the user's login shell, and sends its output under the channel's credit,
//! which is granted back as it is taken, then how it ended. The git reads of
//! the pane bar are execs.

use super::Core;
use super::link::{Link, Route, Waiter};
use crate::{Error, Exec, ExecOutput};
use bytes::BytesMut;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use yori_proto::{self as proto, ClientMsg, ServerMsg, Stream};

/// An exec's channel, just opened: its number and what comes on it.
pub(crate) struct ExecOpening {
    pub channel: u16,
    pub inbox: mpsc::UnboundedReceiver<ServerMsg>,
}

/// Closes the channel when the exec is given up on (its future dropped),
/// which ends the command there.
struct Open {
    link: Arc<Link>,
    channel: u16,
    key: String,
    done: bool,
    /// The daemon closed the channel: there is nothing to close.
    closed: bool,
}

impl Drop for Open {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        // Its `Closed` comes later, and is routed nowhere.
        self.link.mark_closing(&self.key);
        self.link.close_soon(self.channel);
        if self.done {
            // Nothing waits on an exec's key: forget it at once.
            self.link.closed(&self.key);
        }
    }
}

/// `bytes` more of a stream kept in `kept`, up to
/// [`proto::MAX_EXEC_OUTPUT`] whatever the daemon sends: whether some
/// were cut.
fn keep(kept: &mut BytesMut, bytes: &[u8]) -> bool {
    let room = proto::MAX_EXEC_OUTPUT.saturating_sub(kept.len());
    kept.extend_from_slice(&bytes[..bytes.len().min(room)]);
    bytes.len() > room
}

impl Core {
    /// Run `exec` on the connection now, and wait for all of its output
    /// and how it ended.
    pub async fn exec(&self, exec: Exec) -> Result<ExecOutput, Error> {
        self.exec_on(exec).await.map_err(|e| self.after_close(e))
    }

    async fn exec_on(&self, exec: Exec) -> Result<ExecOutput, Error> {
        let link = self.current()?;
        let cwd = match exec.cwd {
            Some(cwd) => match cwd.into_os_string().into_string() {
                Ok(cwd) => Some(cwd),
                Err(cwd) => return Err(Error::NotAnswered(format!("the folder {cwd:?} isn't valid UTF-8"))),
            },
            None => None,
        };
        let timeout = exec.timeout.map(|t| u32::try_from(t.as_secs().max(1)).unwrap_or(proto::MAX_EXEC_TIMEOUT));
        let id = self.id();
        let (reply, answer) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, Waiter::Exec { reply });
        let msg = ClientMsg::Exec { id, argv: exec.argv, cwd, env: exec.env, stdin: exec.stdin, timeout };
        if let Err(e) = link.send(0, &msg).await {
            link.waiting.lock().unwrap().remove(&id);
            return Err(e);
        }
        let ExecOpening { channel, mut inbox } = answer.await.map_err(|_| Error::Disconnected)??;
        let mut open = Open { link: link.clone(), channel, key: format!("exec {id}"), done: false, closed: false };
        let (mut stdout, mut stderr) = (BytesMut::new(), BytesMut::new());
        // Cut here too: a daemon may send more than it should.
        let (mut stdout_cut, mut stderr_cut) = (false, false);
        loop {
            // The connection ending drops the route: the command was ended there.
            let Some(msg) = inbox.recv().await else { return Err(Error::Disconnected) };
            match msg {
                ServerMsg::ExecOutput { stream, bytes } => {
                    let credit = proto::credit_for(bytes.len());
                    match stream {
                        Stream::Stdout => stdout_cut |= keep(&mut stdout, &bytes),
                        Stream::Stderr => stderr_cut |= keep(&mut stderr, &bytes),
                    }
                    let grant = ClientMsg::Credit { bytes: u32::try_from(credit).unwrap_or(u32::MAX) };
                    link.send(channel, &grant).await?;
                }
                ServerMsg::ExecEnded(end) => {
                    open.done = true;
                    return Ok(ExecOutput {
                        code: end.code,
                        signal: end.signal,
                        timed_out: end.timed_out,
                        stdout: stdout.freeze(),
                        stderr: stderr.freeze(),
                        stdout_cut: end.stdout_cut || stdout_cut,
                        stderr_cut: end.stderr_cut || stderr_cut,
                    });
                }
                ServerMsg::Failed { message, .. } => {
                    open.done = true;
                    return Err(Error::Refused(message));
                }
                // Closed by the daemon before it said how it ended: done,
                // with nothing left to close.
                ServerMsg::Closed => {
                    open.closed = true;
                    return Err(Error::NotAnswered("the exec ended without saying how".into()));
                }
                // A message on its channel that couldn't be read: its bytes
                // are lost, so the output can't be whole.
                ServerMsg::Error { id: None, message } => return Err(Error::NotAnswered(message)),
                _ => {}
            }
        }
    }
}

/// `ExecStarted` came on `channel` for a waiting exec: route the channel
/// to it. Whether it was one.
pub(crate) fn started(link: &Arc<Link>, channel: u16, msg: &ServerMsg) -> bool {
    let ServerMsg::ExecStarted { id } = msg else { return false };
    let waiter = link.waiting.lock().unwrap().remove(id);
    let Some(Waiter::Exec { reply }) = waiter else { return true };
    let (tx, inbox) = mpsc::unbounded_channel();
    let key = format!("exec {id}");
    link.routes.lock().unwrap().insert(channel, Route { key: key.clone(), tx });
    if reply.send(Ok(ExecOpening { channel, inbox })).is_err() {
        // Nobody waits for it any more: close it, which ends the command.
        link.mark_closing(&key);
        link.close_soon(channel);
    }
    true
}
