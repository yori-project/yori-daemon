//! Datagrams waiting for an endpoint whose socket isn't the operating
//! system's: what a relay passed for a dialed connection, and what the
//! listener's UDP socket heard for the connection to its relay. One
//! endpoint reads each inbox, and is woken when something is put in it.

use bytes::Bytes;
use quinn::udp::{EcnCodepoint, RecvMeta};
use std::collections::VecDeque;
use std::io::IoSliceMut;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

/// The most datagrams an inbox keeps for an endpoint that reads too
/// slowly; past it they are dropped, as a network drops them.
const KEPT: usize = 1024;

/// One datagram, and where it came from.
#[derive(Clone, Debug)]
pub(crate) struct Datagram {
    pub from: SocketAddr,
    pub bytes: Bytes,
    pub ecn: Option<EcnCodepoint>,
}

#[derive(Debug, Default)]
pub(crate) struct Inbox {
    waiting: Mutex<Waiting>,
}

#[derive(Debug, Default)]
struct Waiting {
    datagrams: VecDeque<Datagram>,
    reader: Option<Waker>,
}

impl Inbox {
    /// Keep `datagram` for the endpoint, and wake it.
    pub(crate) fn put(&self, datagram: Datagram) {
        let reader = {
            let mut waiting = self.waiting.lock().unwrap();
            if waiting.datagrams.len() >= KEPT {
                return;
            }
            waiting.datagrams.push_back(datagram);
            waiting.reader.take()
        };
        if let Some(reader) = reader {
            reader.wake();
        }
    }

    /// Give the endpoint what waits, one datagram to each of `bufs`: how
    /// many were given, or the endpoint is woken when one comes.
    pub(crate) fn poll_take(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<usize> {
        let mut waiting = self.waiting.lock().unwrap();
        let mut given = 0;
        while given < bufs.len().min(meta.len()) {
            let Some(datagram) = waiting.datagrams.pop_front() else { break };
            if give(&datagram, &mut bufs[given], &mut meta[given]) {
                given += 1;
            }
        }
        if given > 0 {
            return Poll::Ready(given);
        }
        waiting.reader = Some(cx.waker().clone());
        Poll::Pending
    }
}

/// Write `datagram` into `buf` as one received datagram. `false`: it is
/// bigger than the endpoint takes, and is dropped.
pub(crate) fn give(datagram: &Datagram, buf: &mut IoSliceMut<'_>, meta: &mut RecvMeta) -> bool {
    let len = datagram.bytes.len();
    if len > buf.len() {
        return false;
    }
    buf[..len].copy_from_slice(&datagram.bytes);
    *meta = RecvMeta { addr: datagram.from, len, stride: len, ecn: datagram.ecn, dst_ip: None };
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::Wake;

    struct Woken(AtomicUsize);

    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn datagram(bytes: &'static [u8]) -> Datagram {
        Datagram { from: "192.0.2.1:9".parse().unwrap(), bytes: Bytes::from_static(bytes), ecn: None }
    }

    /// What `inbox` gives an endpoint with `room` buffers of 8 bytes.
    fn take(inbox: &Inbox, woken: &Arc<Woken>, room: usize) -> Poll<Vec<Vec<u8>>> {
        let waker = Waker::from(woken.clone());
        let mut storage = vec![[0u8; 8]; room];
        let mut bufs: Vec<IoSliceMut<'_>> = storage.iter_mut().map(|b| IoSliceMut::new(b)).collect();
        let mut meta = vec![RecvMeta::default(); room];
        let given = inbox.poll_take(&mut Context::from_waker(&waker), &mut bufs, &mut meta);
        given.map(|n| (0..n).map(|i| bufs[i][..meta[i].len].to_vec()).collect())
    }

    #[test]
    fn datagrams_come_out_in_order_and_the_reader_is_woken_for_the_next() {
        let (inbox, woken) = (Inbox::default(), Arc::new(Woken(AtomicUsize::new(0))));
        assert!(take(&inbox, &woken, 2).is_pending());
        inbox.put(datagram(b"one"));
        assert_eq!(woken.0.load(Ordering::Relaxed), 1);
        inbox.put(datagram(b"two"));
        inbox.put(datagram(b"three"));
        assert_eq!(take(&inbox, &woken, 2), Poll::Ready(vec![b"one".to_vec(), b"two".to_vec()]));
        assert_eq!(take(&inbox, &woken, 2), Poll::Ready(vec![b"three".to_vec()]));
        assert!(take(&inbox, &woken, 2).is_pending());
    }

    #[test]
    fn a_datagram_bigger_than_the_endpoint_takes_is_dropped() {
        let (inbox, woken) = (Inbox::default(), Arc::new(Woken(AtomicUsize::new(0))));
        inbox.put(datagram(b"more than eight bytes"));
        inbox.put(datagram(b"fits"));
        assert_eq!(take(&inbox, &woken, 2), Poll::Ready(vec![b"fits".to_vec()]));
    }

    #[test]
    fn an_inbox_nobody_reads_keeps_only_so_many() {
        let (inbox, woken) = (Inbox::default(), Arc::new(Woken(AtomicUsize::new(0))));
        for _ in 0..KEPT + 10 {
            inbox.put(datagram(b"x"));
        }
        let mut taken = 0;
        while let Poll::Ready(some) = take(&inbox, &woken, 64) {
            taken += some.len();
        }
        assert_eq!(taken, KEPT);
    }
}
