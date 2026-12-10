//! Starting programs in the holder: terminals and execs, each answered once
//! it starts, and a running terminal watched (or not) by this daemon.

use super::input::tell_let_go;
use super::{Begun, ExecEvent, ExecRoute, Inner, LetGo, Link};
use crate::terminal::Terminal;
use anyhow::{Result, bail};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use yori_proto::holder::{self as hp, ToHolder};

impl Link {
    /// Ask the holder to start a program; returns its id and the answer to come.
    pub fn spawn(&self, mut spawn: ToHolder) -> Result<(u64, oneshot::Receiver<Result<Begun, String>>)> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            bail!("the holder is closing");
        }
        let Some(id) = inner.next_id else {
            // No ids left: nothing new starts here, so the next start
            // gets a fresh holder.
            inner.closed = true;
            bail!("the holder has no terminal ids left");
        };
        inner.next_id = id.checked_add(1);
        if let ToHolder::Spawn { id: slot, .. } = &mut spawn {
            *slot = id;
        }
        let (tx, rx) = oneshot::channel();
        inner.pending.insert(id, tx);
        let _ = self.out.send(spawn);
        Ok((id, rx))
    }

    /// Ask the holder (of legacy, revision 5 or later) to run an exec (`exec`, a
    /// [`ToHolder::Exec`]), then send it `stdin` and close it: returns its
    /// id, its start to come, and what it says from then on.
    #[allow(clippy::type_complexity)] // the three things a caller waits on
    pub fn exec(
        &self,
        mut exec: ToHolder,
        stdin: Option<bytes::Bytes>,
    ) -> Result<(u64, oneshot::Receiver<Result<Begun, String>>, mpsc::UnboundedReceiver<ExecEvent>)> {
        if !self.speaks.has(5) {
            bail!("its holder is of an older build, which can't run commands: `yori restart` moves it onto this one");
        }
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            bail!("the holder is closing");
        }
        let Some(id) = inner.next_id else {
            inner.closed = true;
            bail!("the holder has no ids left");
        };
        inner.next_id = id.checked_add(1);
        if let ToHolder::Exec { id: slot, stdin: has, .. } = &mut exec {
            *slot = id;
            *has = stdin.is_some();
        }
        let (started, started_rx) = oneshot::channel();
        let (tx, rx) = mpsc::unbounded_channel();
        inner.pending.insert(id, started);
        inner.execs.insert(id, ExecRoute { tx, sent: [0; 2], cut: [false; 2] });
        let _ = self.out.send(exec);
        if let Some(stdin) = stdin {
            for chunk in stdin.chunks(hp::MAX_INPUT) {
                let _ = self.out.send(ToHolder::Input { id, bytes: chunk.to_vec() });
            }
            let _ = self.out.send(ToHolder::EndInput { id });
        }
        Ok((id, started_rx, rx))
    }

    /// If nothing runs here any more (no terminal shown or being started,
    /// no exec), let the holder go, as after its last terminal: it exits,
    /// and nothing new starts in it. True if it did.
    pub fn retire_if_idle(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed || !inner.idle() {
            return false;
        }
        inner.closed = true;
        let _ = self.out.send(ToHolder::Retire);
        true
    }

    /// The terminal `id` runs: route its output to `terminal`, from `from`.
    pub fn watch(self: &Arc<Self>, id: u64, terminal: Arc<Terminal>, from: u64) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.gone {
            bail!("the holder stopped");
        }
        inner.starting.remove(&id);
        inner.terminals.insert(id, terminal);
        let delay = *self.watch_delay.lock().unwrap();
        if delay.is_zero() {
            let tell = self.send_watch(&mut inner, id, from);
            drop(inner);
            tell_let_go(tell);
        } else {
            // Tests only. The count starts again when the `Watch` goes, not
            // now: what is sent meanwhile is written before the holder counts.
            let link = Arc::downgrade(self);
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                if let Some(link) = link.upgrade() {
                    let tell = link.send_watch(&mut link.inner.lock().unwrap(), id, from);
                    tell_let_go(tell);
                }
            });
        }
        Ok(())
    }

    /// Send the holder `Watch` for terminal `id`, under the link's lock.
    /// The holder counts what it writes from its `Watch` on: input sent
    /// before it is never told, so the terminal's count, latch and paste
    /// start again here, in order with the input around it. (Input sent
    /// after it but written before is told: counted short, never long. A
    /// paste left open then, as across a restart, is forgotten, not ended:
    /// its program waits for the end a client sends.)
    /// Returns whom to tell input is taken again.
    fn send_watch(&self, inner: &mut Inner, id: u64, from: u64) -> LetGo {
        let _ = self.out.send(ToHolder::Watch { id, from });
        let before = inner.input.remove(&id);
        let mut tell = inner.let_go();
        if let Some(w) = before.filter(|w| w.refusing) {
            tell.extend(inner.shown(vec![(id, w.told.into_iter().collect())]));
        }
        tell
    }

    /// This daemon won't watch the holder's terminal `id` (it can't show
    /// it): the holder stops holding it back at once (`Release`). One of
    /// legacy before revision 4 holds it until its own cap (5 s) runs out.
    pub fn wont_watch(&self, id: u64) {
        if self.speaks.has(4) {
            let _ = self.out.send(ToHolder::Release { id });
        }
    }

    /// Tests only: delay every later `Watch` by `delay`.
    pub fn delay_watches(&self, delay: Duration) {
        *self.watch_delay.lock().unwrap() = delay;
    }
}
