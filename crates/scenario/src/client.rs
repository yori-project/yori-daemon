//! A protocol client: one connection to a daemon, in protocol version 5,
//! and a [`View`] of everything the daemon has shown it, kept current by a
//! reader task. Each terminal it attaches is on a channel of its own, whose
//! credit the reader grants back as it feeds the bytes to that terminal's
//! screen (unless the person [`stops reading`](Client::stops_reading) it).
//!
//! A client that subscribes keeps the sessions it is told about in its
//! view ([`Subscription`]): the snapshot, with every event applied in turn,
//! and anything out of order (a repeated, missing or older `seq`) noted.
//!
//! Waiting is driven by messages: every message that changes the view
//! bumps a `watch` counter, and a waiter re-checks its condition only when
//! the counter moves. Nothing here sleeps or polls on a clock.

mod connecting;
mod messages;
mod replies;
mod speech;
mod subscription;
mod term_view;
mod view;

pub(crate) use replies::{Reply, Transfer, TransferEnd};
pub(crate) use speech::Opened;
pub(crate) use subscription::{Begun, Subscription};
pub(crate) use term_view::{Stretch, TermView};
pub(crate) use view::View;

use crate::machine::runtime::Grants;
use crate::transcript::ScreenRecord;
use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use yori_proto::major::Major;
use yori_proto::{self as proto, ClientMsg, Presence, Role, SessionInfo};

/// Every person's window is this size. Fixed, so screens don't depend on
/// the machine running the scenario.
pub(crate) const COLS: u16 = 80;
pub(crate) const ROWS: u16 = 24;

/// One connection to a daemon. Its reader and writer tasks are owned here
/// and stopped by [`Client::close`] or on drop, which hangs up the
/// connection (the daemon then removes this member, as for anyone who
/// disconnects).
pub(crate) struct Client {
    pub id: u64,
    /// The role the harness granted: Owner of the machine, or this role
    /// in each session the person joins ([`Client::grants`]).
    pub role: Role,
    /// A viewer's or editor's grant, which the harness (their transport)
    /// adds each session to as they join it, as an invite would; `None`
    /// for the machine's owners.
    pub grants: Option<Grants>,
    /// What the daemon said it can do, in its `Welcome`.
    pub capabilities: Vec<String>,
    /// The major its connection settled on: major 1 with a daemon of
    /// this build, legacy with one of 0.1.1.
    pub major: Major,
    /// Frames for the daemon, said in [`Client::major`].
    out: mpsc::UnboundedSender<Bytes>,
    /// The id the next request gets.
    next_id: AtomicU64,
    /// How many `TakeControl`s it has sent: a scenario can say driving came
    /// to it without asking.
    asked_for_control: AtomicU64,
    /// The loopback address it goes out from, when it crosses the run's
    /// network: its own path through the link.
    sends_from: Mutex<Option<std::net::SocketAddr>>,
    view: Arc<Mutex<View>>,
    changed: watch::Receiver<u64>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl Client {
    /// An id no request on this connection has had yet.
    pub fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub fn send(&self, channel: u16, msg: ClientMsg) -> Result<()> {
        if matches!(msg, ClientMsg::TakeControl { .. }) {
            self.asked_for_control.fetch_add(1, Ordering::Relaxed);
        }
        if let ClientMsg::AttachWithHistory { id, .. } = msg {
            self.view.lock().unwrap().with_history.insert(id);
        }
        let frame = speech::frame(self.major, channel, &msg)?;
        self.out.send(frame).ok().context("the connection to the daemon is closed")
    }

    /// It goes out from `from` across the run's network.
    pub fn sends_from(&self, from: std::net::SocketAddr) {
        *self.sends_from.lock().unwrap() = Some(from);
    }

    /// Where it goes out from across the run's network, if it does.
    pub fn sent_from(&self) -> Option<std::net::SocketAddr> {
        *self.sends_from.lock().unwrap()
    }

    /// How many times it has asked for control (sent `TakeControl`).
    pub fn asked_for_control(&self) -> u64 {
        self.asked_for_control.load(Ordering::Relaxed)
    }

    /// Send a request (on channel 0) without waiting for its answer;
    /// returns its id.
    pub fn send_request(&self, ask: impl FnOnce(u64) -> ClientMsg) -> Result<u64> {
        let id = self.next_id();
        self.send(0, ask(id))?;
        Ok(id)
    }

    /// Send `msg` on the channel of the terminal at `address`.
    pub fn send_to(&self, address: &str, msg: ClientMsg) -> Result<()> {
        let channel = self.with(|v| v.channel_of(address)).with_context(|| format!("{address} isn't attached"))?;
        self.send(channel, msg)
    }

    /// From now on, what arrives for the terminal at `address` waits unread
    /// and none of its credit is granted back, as for a client that can't
    /// keep up (S-020).
    pub fn stops_reading(&self, address: &str) -> Result<()> {
        let mut v = self.view.lock().unwrap();
        let channel = v.channel_of(address).with_context(|| format!("{address} isn't attached"))?;
        v.unread.entry(channel).or_default();
        Ok(())
    }

    /// Read what waited for the terminal at `address`, in order, granting
    /// its credit back, and carry on reading it.
    pub fn resumes_reading(&self, address: &str) -> Result<()> {
        let mut v = self.view.lock().unwrap();
        let channel = v.channel_of(address).with_context(|| format!("{address} isn't attached"))?;
        let waiting = v.unread.remove(&channel).unwrap_or_default();
        let mut back = Vec::new();
        for msg in waiting {
            back.extend(v.apply(channel, msg, Duration::ZERO));
        }
        drop(v);
        for m in back {
            self.send(channel, m)?;
        }
        Ok(())
    }

    /// The next reply's number: replies from here on belong to requests
    /// sent after now.
    pub fn mark(&self) -> usize {
        self.view.lock().unwrap().replied
    }

    /// Look at the view.
    pub fn with<T>(&self, f: impl FnOnce(&View) -> T) -> T {
        f(&self.view.lock().unwrap())
    }

    /// The terminal at `old` is at `new` now (it was taken into a private
    /// session): its channel, its screen and all it was
    /// shown go on under that address.
    pub fn readdress(&self, old: &str, new: &str) {
        let mut v = self.view.lock().unwrap();
        for a in v.channels.values_mut().filter(|a| *a == old) {
            *a = new.to_string();
        }
        for (a, _) in v.terminals.iter_mut().filter(|(a, _)| a == old) {
            *a = new.to_string();
        }
    }

    /// Wait until `cond` holds, re-checking each time a message arrives.
    /// `None` on timeout, or once the connection has closed and `cond`
    /// still doesn't hold.
    pub async fn wait_for<T>(&self, within: Duration, mut cond: impl FnMut(&View) -> Option<T>) -> Option<T> {
        let mut changed = self.changed.clone();
        let deadline = tokio::time::Instant::now() + within;
        loop {
            // Mark the current state seen before checking it, so a message
            // arriving during the check wakes the next wait.
            changed.borrow_and_update();
            {
                let v = self.view.lock().unwrap();
                if let Some(found) = cond(&v) {
                    return Some(found);
                }
                if v.closed.is_some() {
                    return None;
                }
            }
            match tokio::time::timeout_at(deadline, changed.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => return self.with(|v| cond(v)),
            }
        }
    }

    /// Send the request `ask` makes (on channel 0) and wait for its answer:
    /// its reply, or an error. `None` on timeout.
    pub async fn request(&self, ask: impl FnOnce(u64) -> ClientMsg, within: Duration) -> Result<Option<Reply>> {
        let id = self.send_request(ask)?;
        Ok(self.answer(id, within).await)
    }

    /// The answer to request `id`, once it comes. `None` on timeout.
    pub async fn answer(&self, id: u64, within: Duration) -> Option<Reply> {
        self.wait_for(within, |v| v.answer(id).cloned()).await
    }

    /// Subscribe (again: a fresh snapshot, since its grant may give it
    /// more now), then follow the events until the listing satisfies
    /// `done`. Returns the last listing, and whether `done` accepted it in
    /// time.
    pub async fn list_until(
        &self,
        within: Duration,
        mut done: impl FnMut(&[SessionInfo]) -> bool,
    ) -> Result<(Vec<SessionInfo>, bool)> {
        let deadline = tokio::time::Instant::now() + within;
        let subscribe = |id| ClientMsg::Subscribe { id, session: None, after: None };
        if !matches!(self.request(subscribe, within).await?, Some(Reply::Snapshot(_))) {
            return Ok((self.listing(), false));
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let agreed = self.wait_for(left, |v| v.subscription.as_ref().is_some_and(|s| done(&s.sessions)).then_some(()));
        Ok((self.listing(), agreed.await.is_some()))
    }

    /// Send `bytes` as the `Data` of upload `id` (a write or a put that is
    /// `Ready`), in pieces, each once it fits in the credit the daemon has
    /// granted back, as a client must. Stops early if the upload ends.
    pub async fn upload(&self, id: u64, bytes: &[u8], within: Duration) -> Result<()> {
        let deadline = tokio::time::Instant::now() + within;
        for piece in bytes.chunks(proto::DATA_CHUNK) {
            let cost = i64::try_from(proto::credit_for(piece.len())).unwrap_or(i64::MAX);
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let fits = self
                .wait_for(left, |v| {
                    let t = v.transfers.get(&id)?;
                    (t.end.is_some() || t.credit >= cost).then_some(())
                })
                .await;
            if fits.is_none() {
                bail!("the daemon granted no more credit for the upload within {}", secs(within));
            }
            let channel = {
                let mut v = self.view.lock().unwrap();
                let t = v.transfers.get_mut(&id).context("the upload isn't open")?;
                if t.end.is_some() {
                    return Ok(());
                }
                t.credit -= cost;
                t.channel.context("the upload's channel closed")?
            };
            self.send(channel, ClientMsg::Data(Bytes::copy_from_slice(piece)))?;
        }
        Ok(())
    }

    /// The sessions as its subscription says now (none before it subscribed).
    pub fn listing(&self) -> Vec<SessionInfo> {
        self.with(|v| v.subscription.as_ref().map(|s| s.sessions.clone()).unwrap_or_default())
    }

    /// Carry on from `sub`, what an earlier connection was told: a client
    /// that resumes applies the events it missed to what it had.
    pub fn carry_on_from(&self, sub: Subscription) {
        self.view.lock().unwrap().subscription = Some(sub);
    }

    /// Take what `old` (an earlier connection of the same person) showed
    /// of each terminal, so attaching one again here keeps what was seen
    /// before (its log, its redraws, its titles), as one app would.
    pub fn takes_the_terminals_of(&self, old: &Client) {
        let taken = std::mem::take(&mut old.view.lock().unwrap().terminals);
        self.view.lock().unwrap().terminals = taken;
    }

    /// What its subscription was told, if it subscribed.
    pub fn subscription(&self) -> Option<Subscription> {
        self.with(|v| v.subscription.clone())
    }
    /// Hang up: stop the reader and writer, which closes the connection.
    /// Never panics on a lock a panicking thread left poisoned: it runs from
    /// destructors.
    pub fn close(&self) {
        for task in self.tasks.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
            task.abort();
        }
    }

    /// What it was shown of each terminal. A session's first terminal goes by
    /// the session's name, as the story (and `yori attach`) calls it.
    pub fn records(&self) -> Vec<ScreenRecord> {
        self.with(|v| {
            v.terminals.iter().map(|(address, t)| t.record(address.strip_suffix("/1").unwrap_or(address))).collect()
        })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.close();
    }
}

/// `1.5 s`, `10 s`.
pub fn secs(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s.fract() == 0.0 { format!("{s:.0} s") } else { format!("{s:.2} s") }
}

/// Every terminal in the sessions the daemon listed, by address: `demo/1`.
pub(crate) fn names(list: &[SessionInfo]) -> Vec<String> {
    list.iter().flat_map(|s| s.terminals.iter().map(move |t| format!("{}/{}", s.name, t.number))).collect()
}

/// The terminal at `address` (`session/number`) is in the list.
pub(crate) fn listed(list: &[SessionInfo], address: &str) -> bool {
    names(list).iter().any(|a| a == address)
}

/// Members by id, for messages: `kai (editor)`.
pub(crate) fn member_names(p: &Presence) -> BTreeMap<u64, String> {
    p.members.iter().map(|m| (m.id, m.name.clone())).collect()
}
