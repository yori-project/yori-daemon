//! What the daemon does with a connection it hung up on: what it asked
//! for stopped, out of its sessions, its chat watches told or closed, and
//! why it was cut off said last, on its stream (#231).

use crate::conn::Conn;
use crate::served::Hangup;
use crate::task_guard::TaskGuard;
use crate::{Daemon, flush_wait};
use yori_proto::{self as proto, ServerMsg};

impl Daemon {
    /// Closed by the daemon: nothing it asked for is answered. Out of every
    /// session, and every channel but its chat watches stopped, at once: it
    /// drives nothing, is sent no output and puts no file from now on. Then
    /// a member cut off has its chat watches say why they ended; one let in
    /// still, closed.
    pub(crate) async fn stop_hung_up(&self, conn: &Conn, worker: &mut TaskGuard) {
        let hangup = conn.hangup.borrow().clone();
        self.stops.before_cut_off().await;
        worker.stop().await;
        self.stops.after_requests_stopped().await;
        self.sessions.lock().unwrap().leave_all(conn.id);
        conn.close_all_but_chat_watches().await;
        match hangup {
            Some(Hangup::CutOff(_)) => self.chat_watches_end(conn).await,
            _ => conn.close_chat_watches(flush_wait()).await,
        }
    }
}

/// Closed by the daemon (`hung_up`): the reason is the last thing it is
/// sent, if it is still taking what it is sent, on its stream like any
/// message, so it arrives however the closing packet fares. As its hangup
/// stands now: one ended still let in may have been cut off since. Returns
/// that hangup, and whether the reason was queued.
pub(crate) async fn tell_why_hung_up(conn: &Conn, hung_up: bool) -> (Option<Hangup>, bool) {
    let hangup = conn.hangup.borrow().clone();
    let Some(Hangup::CutOff(why)) = hangup.clone().filter(|_| hung_up) else { return (hangup, false) };
    let last = match conn.version >= proto::CHAT_SINCE {
        true => ServerMsg::LetInNoMore { why },
        false => ServerMsg::Error { id: None, message: why },
    };
    let telling = conn.out.send((0, last));
    let queued = tokio::time::timeout(flush_wait(), telling).await.is_ok_and(|sent| sent.is_ok());
    (hangup, queued)
}
