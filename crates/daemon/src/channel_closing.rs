//! Closing a connection's channels so that nothing of one is sent after
//! its `Closed`, whether its client asked or the daemon closes it (its
//! session, or a terminal, taken away): each is held ([`Lane::Closing`])
//! while what it waited on is forgotten, its terminal unwatched and its
//! task stopped, and its number is free again only once its `Closed` is
//! queued ([`Conn::closed`]). A task merely told to stop could still queue
//! something after `Closed`, on a number the next channel opened took.

use crate::terminal::Terminal;
use crate::{Channel, Conn, Credit, Lane};
use anyhow::Result;
use std::time::Duration;
use yori_proto::ServerMsg;

impl Conn {
    /// Close every channel whose terminal is in `session`, waiting for each
    /// one's forwarder to have stopped (so nothing more of it is queued):
    /// the numbers closed. Each number stays taken until the caller has
    /// queued its `Closed` and [`Conn::closed`] frees it, so an `Attach`
    /// meanwhile never gets it, nor what is sent on it first.
    pub(crate) async fn close_session(&self, session: u64) -> Vec<u16> {
        self.close_held(|t| t.session() == session, None).await
    }

    /// As [`Conn::close_session`], for every channel whose terminal `which`
    /// picks (a terminal taken into a private session).
    /// With `drain`, each channel's forwarder is let end by itself first
    /// (it ends at the move, once it has passed on what came before it,
    /// such as control ending), for at most that long, then stopped.
    pub(crate) async fn close_held(&self, which: impl Fn(&Terminal) -> bool, drain: Option<Duration>) -> Vec<u16> {
        let numbers: Vec<u16> = {
            let channels = self.channels.lock().unwrap();
            channels.iter().filter(|(_, c)| c.terminal().is_some_and(|t| which(t))).map(|(n, _)| *n).collect()
        };
        let mut closed = Vec::new();
        for (n, channel) in self.hold_closing(&numbers) {
            self.end_held(channel, drain).await;
            closed.push(n);
        }
        closed
    }

    /// The client asked to close `channel` (`ClientMsg::Close`): closed,
    /// then its `Closed` queued. One the daemon is closing already gets
    /// its `Closed` from there, once; one that isn't open, its `Closed`
    /// alone.
    pub(crate) async fn close_as_asked(&self, channel: u16) -> Result<()> {
        let closing = matches!(self.channels.lock().unwrap().get(&channel).map(|c| &c.lane), Some(Lane::Closing));
        if closing {
            return Ok(());
        }
        for (_, held) in self.hold_closing(&[channel]) {
            self.end_held(held, None).await;
        }
        self.out.send((channel, ServerMsg::Closed)).await?;
        self.closed(channel);
        Ok(())
    }

    /// Channel `n`, held by [`Conn::close_held`] or
    /// [`Conn::close_as_asked`], has had its `Closed` queued: its number is
    /// free again.
    pub(crate) fn closed(&self, n: u16) {
        let mut channels = self.channels.lock().unwrap();
        if matches!(channels.get(&n).map(|c| &c.lane), Some(Lane::Closing)) {
            channels.remove(&n);
        }
    }

    /// Every channel but the chat watches, stopped at once: what a
    /// connection the daemon hangs up does first, so it drives, watches and
    /// puts nothing while its chat watches say why they ended
    /// ([`Conn::end_chat_watches`]).
    pub(crate) async fn close_all_but_chat_watches(&self) {
        let numbers: Vec<u16> = {
            let channels = self.channels.lock().unwrap();
            channels.iter().filter(|(_, c)| !matches!(c.lane, Lane::Chat)).map(|(n, _)| *n).collect()
        };
        for (_, channel) in self.hold_closing(&numbers) {
            self.end_held(channel, None).await;
        }
    }

    /// Every chat watch of this connection's, let end by itself first (one
    /// whose role went, or whose session ended, says so) for at most
    /// `drain`, then stopped: what it is told before it closes.
    pub(crate) async fn end_chat_watches(&self, drain: Duration) {
        let watches = self.chat_watches();
        let ending = self.hold_closing(&watches).into_iter().map(|(_, watch)| self.end_held(watch, Some(drain)));
        futures_util::future::join_all(ending).await;
    }

    /// Every chat watch of this connection's stopped at once, saying
    /// nothing, each waited for until it has: nothing of theirs follows
    /// what is sent next.
    pub(crate) async fn stop_chat_watches(&self) {
        let watches = self.hold_closing(&self.chat_watches());
        futures_util::future::join_all(watches.into_iter().map(|(_, watch)| self.end_held(watch, None))).await;
    }

    /// Every chat watch of this connection's, let end by itself first for
    /// at most `drain` (one whose session was taken says so), the rest then
    /// each told `Closed`, within `drain` more at most: a connection ended
    /// while its key is let in still, whose other chats are its own to
    /// watch again (#231).
    pub(crate) async fn close_chat_watches(&self, drain: Duration) {
        let watches = self.hold_closing(&self.chat_watches());
        let ending = watches.into_iter().map(|(n, watch)| async move { (n, self.end_held(watch, Some(drain)).await) });
        let ended = futures_util::future::join_all(ending).await;
        let closing = async {
            for (n, _) in ended.into_iter().filter(|(_, by_itself)| !by_itself) {
                if self.out.send((n, ServerMsg::Closed)).await.is_err() {
                    return;
                }
                self.closed(n);
            }
        };
        let _ = tokio::time::timeout(drain, closing).await;
    }

    fn chat_watches(&self) -> Vec<u16> {
        let channels = self.channels.lock().unwrap();
        channels.iter().filter(|(_, c)| matches!(c.lane, Lane::Chat)).map(|(n, _)| *n).collect()
    }

    /// Each of `numbers` that is open, held as closing in its place: what
    /// was there. Reports waiting for them are forgotten with them.
    fn hold_closing(&self, numbers: &[u16]) -> Vec<(u16, Channel)> {
        let held = || Channel { lane: Lane::Closing, credit: Credit::new(), _task: None };
        let closed: Vec<(u16, Channel)> = {
            let mut channels = self.channels.lock().unwrap();
            let mut take = |n: &u16| channels.get_mut(n).map(|open| (*n, std::mem::replace(open, held())));
            numbers.iter().filter_map(&mut take).collect()
        };
        // The gate's lock is never taken under the channels'.
        let mut gate = self.looking.lock().unwrap();
        for (n, _) in &closed {
            gate.waiting.remove(n);
        }
        closed
    }

    /// A channel held as closing stops: its terminal unwatched, and its
    /// task, let end by itself for at most `drain`, stopped. Whether it
    /// ended by itself.
    async fn end_held(&self, channel: Channel, drain: Option<Duration>) -> bool {
        if let Some(t) = channel.terminal() {
            t.unwatch(self.id);
        }
        let Some(mut task) = channel._task else { return false };
        // A task waited to its end is never polled again.
        let ended = match drain {
            Some(within) => tokio::time::timeout(within, task.wait()).await.is_ok(),
            None => false,
        };
        if !ended {
            task.stop().await;
        }
        ended
    }
}

#[cfg(test)]
mod tests;
