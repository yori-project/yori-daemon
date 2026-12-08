//! The state a link's tasks share: opening and closing its fronts, queueing
//! what arrives under the link's conditions, the flows back to each sender,
//! and refusals.

use super::forwarding::answers;
use super::front::Front;
use super::{
    FLOWS, Flow, LOOPBACK_V4, LOOPBACK_V6, Out, PROBE_EVERY, PROBE_WAIT, QUEUE_BYTES, QUEUE_DATAGRAMS, Queued, Shared,
    bind, bind_std, loopback,
};
use anyhow::Result;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::net::UdpSocket;
use tokio::time::Instant;
use yori_net::quic::NotListening;

impl Shared {
    /// Stop its tasks and give up its sockets. It never panics, even on a
    /// lock a panicking thread left poisoned: it runs from destructors.
    pub(super) fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        for t in self.tasks.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            t.abort();
        }
        for flows in &self.flows {
            for (_, f) in flows.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                f.task.abort();
                if let Ok(at) = f.back.local_addr() {
                    self.own.remove(at);
                }
            }
        }
        for f in &self.fronts {
            f.socket.lock().unwrap_or_else(|e| e.into_inner()).take();
            f.held.lock().unwrap_or_else(|e| e.into_inner()).take();
            f.silent.lock().unwrap_or_else(|e| e.into_inner()).clear();
            self.own.remove(f.at);
        }
        for w in &self.ways {
            let mut w = w.lock().unwrap_or_else(|e| e.into_inner());
            w.queue.clear();
            w.bytes = 0;
        }
    }

    pub(super) fn bump(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// The conditions or the dead paths changed: before this returns, a
    /// closed front that may no longer be closed is open again, and one
    /// that stays closed refuses no sender whose path died.
    pub(super) fn retell(&self) {
        for i in 0..2 {
            let mut socket = self.fronts[i].socket.lock().unwrap();
            if socket.is_none() {
                match self.may_close() {
                    true => self.hush(i),
                    false => self.open(i, &mut socket),
                }
            }
        }
    }

    /// Open front `i`, closed until now, whose socket's lock is held.
    fn open(&self, i: usize, socket: &mut Option<Arc<UdpSocket>>) {
        if socket.is_none()
            && !self.closed.load(Ordering::Acquire)
            && let Ok(opened) = Front::open(self.fronts[i].at)
        {
            *socket = Some(Arc::new(opened));
            self.fronts[i].silent.lock().unwrap().clear();
            self.fronts[i].opened.notify_one();
        }
    }

    /// Close front `i`, unless a way was cut meanwhile. Whether it closed.
    pub(super) fn close_front(&self, i: usize) -> bool {
        let mut socket = self.fronts[i].socket.lock().unwrap();
        // Looked at with the socket's lock held, as a cut's reopening
        // takes it: a cut either stops this or opens it again after.
        if !self.may_close() || self.closed.load(Ordering::Acquire) {
            return false;
        }
        socket.take();
        self.hush(i);
        true
    }

    /// Front `i` is closed: every sender whose path died has a socket
    /// that takes what it sends there.
    fn hush(&self, i: usize) {
        let dead: Vec<SocketAddr> = self.dead.lock().unwrap().iter().copied().collect();
        let mut silent = self.fronts[i].silent.lock().unwrap();
        for sender in dead {
            if !silent.contains_key(&sender)
                && let Ok(socket) = self.fronts[i].silent_for(sender)
            {
                silent.insert(sender, socket);
            }
        }
    }

    /// A datagram from end `s`'s side came from where it may not: counted
    /// and dropped.
    pub(super) fn refuse(&self, s: usize) {
        {
            let mut w = self.ways[s].lock().unwrap();
            w.counts.arrived += 1;
            w.counts.refused += 1;
        }
        self.bump();
    }

    /// What way `s` was sent came on a dead path ([`Link::cuts_the_path_of`]).
    pub(super) fn cut(&self, s: usize) {
        {
            let mut w = self.ways[s].lock().unwrap();
            w.counts.arrived += 1;
            w.counts.cut += 1;
        }
        self.bump();
    }

    /// A datagram sent by end `s` arrived: drop it or queue it to go out
    /// of `out` to `to`.
    pub(super) fn arrive(&self, s: usize, out: Out, to: Option<SocketAddr>, bytes: &[u8]) {
        {
            let mut w = self.ways[s].lock().unwrap();
            w.counts.arrived += 1;
            let c = w.conditions;
            if c.cut {
                w.counts.cut += 1;
            } else {
                // Drawn for every datagram that isn't cut, lossy or not, so
                // which of them a loss takes depends on the seed and the
                // traffic alone.
                let lose = w.losing.unit() < c.loss;
                let jitter = c.jitter.mul_f64(w.jittering.unit());
                match to {
                    _ if lose => w.counts.lost += 1,
                    None => w.counts.unreachable += 1,
                    Some(_) if w.queue.len() >= QUEUE_DATAGRAMS || w.bytes + bytes.len() > QUEUE_BYTES => {
                        w.counts.overflowed += 1
                    }
                    Some(to) => {
                        let mut due = Instant::now() + c.latency + jitter;
                        if let Some(last) = w.last_due {
                            due = due.max(last);
                        }
                        w.last_due = Some(due);
                        w.bytes += bytes.len();
                        w.queue.push_back(Queued { due, refusal: false, out, to, bytes: bytes.to_vec() });
                        drop(w);
                        self.wake[s].notify_one();
                        self.bump();
                        return;
                    }
                }
            }
        }
        self.bump();
    }

    /// The flow through front `i` for `peer`, made if it's new: a socket
    /// of the link's own, which sends to end `i` and passes its answers
    /// back out of the front.
    pub(super) fn flow(self: &Arc<Self>, i: usize, peer: SocketAddr, to: SocketAddr) -> Result<Arc<UdpSocket>> {
        let mut flows = self.flows[i].lock().unwrap();
        let now = Instant::now();
        match flows.get_mut(&peer) {
            Some(f) if f.to == to => {
                f.used = now;
                return Ok(f.back.clone());
            }
            // The end listens somewhere else now: a flow of its own for
            // there, so what each hears of its end is about that address.
            Some(_) => {
                if let Some(f) = flows.remove(&peer) {
                    f.task.abort();
                    if let Ok(at) = f.back.local_addr() {
                        self.own.remove(at);
                    }
                }
            }
            None => {}
        }
        if flows.len() >= FLOWS
            && let Some(oldest) = flows.iter().min_by_key(|(_, f)| f.used).map(|(a, _)| *a)
            && let Some(f) = flows.remove(&oldest)
        {
            f.task.abort();
            if let Ok(at) = f.back.local_addr() {
                self.own.remove(at);
            }
            self.evicted.fetch_add(1, Ordering::Relaxed);
        }
        let any = if to.is_ipv6() { LOOPBACK_V6 } else { LOOPBACK_V4 };
        let back = bind_std(any)?;
        // Asked for before anything is sent from it.
        let not_listening = NotListening::watch(&back, to);
        let back = Arc::new(UdpSocket::from_std(back)?);
        self.own.add(back.local_addr()?);
        let task = tokio::spawn(answers(self.clone(), i, back.clone(), peer, to, not_listening)).abort_handle();
        flows.insert(peer, Flow { back: back.clone(), to, task, used: now });
        Ok(back)
    }

    /// End `i` answered a datagram "port unreachable" from `to`: its
    /// refusal sets out on its way, as a datagram it sent would, behind
    /// what it sent before. Lost with the way's loss, dropped by its cut
    /// or its full queue; in no count, being no datagram. Not if the end
    /// has moved since: that was about where it listened before.
    pub(super) fn refused_by(&self, i: usize, to: SocketAddr) {
        if self.targets[i].get() != Some(to) || self.closed.load(Ordering::Acquire) {
            return;
        }
        let mut w = self.ways[i].lock().unwrap();
        let c = w.conditions;
        if c.cut {
            return;
        }
        let lose = w.losing.unit() < c.loss;
        let jitter = c.jitter.mul_f64(w.jittering.unit());
        if lose || w.queue.len() >= QUEUE_DATAGRAMS {
            return;
        }
        let mut due = Instant::now() + c.latency + jitter;
        if let Some(last) = w.last_due {
            due = due.max(last);
        }
        w.last_due = Some(due);
        w.queue.push_back(Queued { due, refusal: true, out: Out::Front(i), to, bytes: Vec::new() });
        drop(w);
        self.wake[i].notify_one();
    }

    /// Whether a front may be closed now: neither way is cut (through a
    /// cut nothing is heard, a refusal least of all).
    pub(super) fn may_close(&self) -> bool {
        self.ways.iter().all(|w| !w.lock().unwrap().conditions.cut)
    }

    /// Where end `i` listens, if that is somewhere the link may send.
    pub(super) fn target(&self, i: usize) -> Option<SocketAddr> {
        self.targets[i].get().filter(|to| loopback(*to).is_ok() && !self.own.has(*to))
    }

    /// Whether end `i` answers a byte sent to it now "port unreachable",
    /// asked through `probe` (kept between askings, made again when the
    /// end has moved). An end said to listen nowhere does.
    pub(super) async fn refuses_now(&self, i: usize, probe: &mut Option<(SocketAddr, UdpSocket)>) -> bool {
        let Some(to) = self.target(i) else {
            *probe = None;
            return true;
        };
        if probe.as_ref().is_none_or(|(at, _)| *at != to) {
            let any = if to.is_ipv6() { LOOPBACK_V6 } else { LOOPBACK_V4 };
            // Connected, so the OS tells it of the answer as an error of
            // the socket's, on every system.
            *probe = match bind(any) {
                Ok(socket) if socket.connect(to).await.is_ok() => Some((to, socket)),
                _ => None,
            };
        }
        // No socket to ask with: nothing is known, so nothing changes.
        let Some((_, socket)) = probe else { return true };
        // Whatever an earlier byte was answered is forgotten first.
        let _ = socket.take_error();
        if socket.send(&[0]).await.is_err() {
            return true;
        }
        tokio::time::sleep(PROBE_WAIT).await;
        matches!(socket.take_error(), Ok(Some(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused)
    }

    pub(super) fn touch(&self, i: usize, peer: SocketAddr) {
        if let Some(f) = self.flows[i].lock().unwrap().get_mut(&peer) {
            f.used = Instant::now();
        }
    }

    /// Front `i` is closed: resolves once it is open again. A cut opens
    /// it at once ([`Shared::retell`]); otherwise it opens once its end
    /// no longer answers a byte, sent every [`PROBE_EVERY`], "port
    /// unreachable".
    pub(super) async fn stays_closed(&self, i: usize, probe: &mut Option<(SocketAddr, UdpSocket)>) {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(PROBE_EVERY) => {
                    if !self.refuses_now(i, probe).await {
                        let mut socket = self.fronts[i].socket.lock().unwrap();
                        self.open(i, &mut socket);
                    }
                }
                _ = self.fronts[i].opened.notified() => {}
            }
            if self.fronts[i].socket().is_some() || self.closed.load(Ordering::Acquire) {
                return;
            }
        }
    }
}
