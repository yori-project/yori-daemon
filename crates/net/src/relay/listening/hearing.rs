//! What a listener's socket gives quinn to hear: what
//! the relay passed, and what the UDP socket heard that is the
//! listener's, read in turn. What the UDP socket heard from the relay is
//! the endpoint beside it's, and a probe is its paths'.

use super::*;

impl ListenSocket {
    /// Give quinn what the relay passed, a packet to each of `bufs`: how
    /// many. At most as many events are read as there are `bufs`.
    fn take_relayed(&self, cx: &mut Context, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta]) -> usize {
        let mut relayed = self.relayed.lock().unwrap();
        let relayed = &mut *relayed;
        let now = Instant::now();
        let mut given = 0;
        for _ in 0..bufs.len().min(meta.len()) {
            let Some(at) = relayed.at.as_mut() else { return given };
            let Poll::Ready(event) = at.events.poll_next(cx) else { return given };
            match event {
                Some(Event::Packet { dial, packet }) => {
                    let Some(from) = relayed.arrivals.heard(dial, now) else { continue };
                    let datagram = Datagram { from, bytes: packet, ecn: None };
                    given += usize::from(inbox::give(&datagram, &mut bufs[given], &mut meta[given]));
                }
                Some(Event::Arrived { dial, address }) => relayed.arrive(dial, canonical(address), now, self.quiet),
                Some(Event::Ended { dial }) => relayed.arrivals.end(dial),
                Some(Event::Limiting) => self.said.note("limiting", || LIMITING.to_string()),
                Some(Event::Unanswered) => self.unanswered.send_modify(|said| *said += 1),
                None => {
                    relayed.lose();
                    self.listening.send_replace(false);
                    self.lost.notify_one();
                }
            }
        }
        // More may wait, and nothing registered this task to be woken
        // for it.
        cx.waker().wake_by_ref();
        given
    }

    /// Give quinn what there is to hear now, from the UDP socket and,
    /// when the listener has come to one (`relay`), from its relay: how
    /// many datagrams. Whichever was read second at the last look is
    /// read first at this one, and the other fills what room is left.
    pub(super) fn look(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
        relay: bool,
    ) -> io::Result<usize> {
        let relay_first = relay && self.relay_first.fetch_xor(true, Ordering::Relaxed);
        let mut given = if relay_first { self.take_relayed(cx, bufs, meta) } else { 0 };
        if given < bufs.len() {
            match self.hear_direct(cx, &mut bufs[given..], &mut meta[given..]) {
                Poll::Ready(Ok(heard)) => given += heard,
                // Said at the next look, once what was heard is given.
                Poll::Ready(Err(e)) if given == 0 => return Err(e),
                Poll::Ready(Err(_)) | Poll::Pending => {}
            }
        }
        if relay && !relay_first && given < bufs.len() {
            given += self.take_relayed(cx, &mut bufs[given..], &mut meta[given..]);
        }
        Ok(given)
    }

    /// Give quinn what the UDP socket heard that is this endpoint's: how
    /// many datagrams, once there is one.
    fn hear_direct(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        loop {
            let heard = std::task::ready!(self.udp.poll_recv(cx, bufs, meta))?;
            let kept = self.keep_direct(bufs, meta, heard);
            if kept > 0 {
                return Poll::Ready(Ok(kept));
            }
        }
    }

    /// Of the `heard` datagrams the UDP socket gave, keep for quinn those
    /// that are this endpoint's, at the front of `bufs`: how many. What
    /// came from the relay goes to the endpoint beside this one, and
    /// what claims a stable address is dropped: nothing on a network
    /// comes from one.
    fn keep_direct(&self, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta], heard: usize) -> usize {
        let mut kept = 0;
        for at in 0..heard {
            let from = meta[at].addr;
            if is_stable(from) {
                continue;
            }
            if self.beside.hears_from(from) {
                pass_beside(&self.beside, &bufs[at], &meta[at]);
                continue;
            }
            // A probe is answered and taken out; what is left comes as it
            // came: a connection straight here is one of its own.
            if self.paths.sort(&mut bufs[at], &mut meta[at], &self.gated, SocketId::default()) == Kept::Nothing {
                continue;
            }
            if kept != at {
                let (front, back) = bufs.split_at_mut(at);
                front[kept][..meta[at].len].copy_from_slice(&back[0][..meta[at].len]);
                meta[kept] = meta[at];
            }
            kept += 1;
        }
        kept
    }
}

/// Hand the datagrams in one buffer of the UDP socket's to the endpoint
/// beside this one.
fn pass_beside(beside: &Beside, buf: &IoSliceMut<'_>, meta: &RecvMeta) {
    for bytes in buf[..meta.len].chunks(meta.stride.max(1)) {
        beside.heard(Datagram { from: meta.addr, bytes: Bytes::copy_from_slice(bytes), ecn: meta.ecn }, meta.dst_ip);
    }
}
