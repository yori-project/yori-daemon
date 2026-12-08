//! The tasks that carry datagrams: each front's reader, the answers that come
//! back on each flow, and each way's delivery when its datagrams are due.

use super::{DATAGRAM, MAX_ERRORS, Out, Queued, Shared, loopback};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::net::UdpSocket;
use tokio::time::Instant;
use yori_net::quic::NotListening;

/// Front `i`: datagrams the other end sends towards end `i`. And when a
/// refusal from end `i` falls due while the end still refuses, the front
/// closes (the OS refuses what is sent to it) until it is to open again
/// ([`Shared::stays_closed`]).
pub(super) async fn front(shared: Arc<Shared>, i: usize) {
    let s = 1 - i;
    let mut buf = vec![0u8; DATAGRAM];
    let mut errors = 0;
    let mut probe = None;
    loop {
        let Some(socket) = shared.fronts[i].socket() else {
            if shared.closed.load(Ordering::Acquire) {
                return;
            }
            shared.stays_closed(i, &mut probe).await;
            continue;
        };
        let got = tokio::select! {
            got = socket.recv_from(&mut buf) => got,
            _ = shared.fronts[i].refused.notified() => {
                // Asked again now: a refusal that was on its way while
                // the end started listening again is about a daemon that
                // has gone, and one through a cut is never heard.
                if shared.may_close() && shared.target(i).is_some() && shared.refuses_now(i, &mut probe).await {
                    drop(socket);
                    shared.close_front(i);
                }
                continue;
            }
        };
        drop(socket);
        let (n, peer) = match got {
            Ok(got) => {
                errors = 0;
                got
            }
            Err(_) => {
                errors += 1;
                if errors >= MAX_ERRORS {
                    return;
                }
                continue;
            }
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        // From one of the network's own sockets: passing it on could send
        // it round for ever.
        if shared.own.has(peer) {
            shared.refuse(s);
            continue;
        }
        if shared.dead.lock().unwrap().contains(&peer) {
            shared.cut(s);
            continue;
        }
        let to = shared.targets[i].get().filter(|to| loopback(*to).is_ok() && !shared.own.has(*to));
        let out = match to.map(|to| shared.flow(i, peer, to)) {
            Some(Ok(back)) => back,
            // No end to reach, or no socket to reach it with.
            _ => {
                shared.arrive(s, Out::Front(i), None, &buf[..n]);
                continue;
            }
        };
        shared.arrive(s, Out::Flow(out), to, &buf[..n]);
    }
}

/// The flow for `peer` through front `i`: what end `i` answers from `to`,
/// sent back out of the front to `peer`; and, when what it answers is
/// "port unreachable", the front made to refuse.
pub(super) async fn answers(
    shared: Arc<Shared>,
    i: usize,
    back: Arc<UdpSocket>,
    peer: SocketAddr,
    to: SocketAddr,
    not_listening: NotListening,
) {
    let mut buf = vec![0u8; DATAGRAM];
    let mut errors = 0;
    loop {
        let got = tokio::select! {
            // What the end sent first goes first.
            biased;
            got = back.recv_from(&mut buf) => got,
            _ = not_listening.said() => {
                shared.refused_by(i, to);
                continue;
            }
        };
        let (n, from) = match got {
            Ok(got) => {
                errors = 0;
                got
            }
            Err(_) => {
                errors += 1;
                if errors >= MAX_ERRORS {
                    return;
                }
                continue;
            }
        };
        if !from.ip().is_loopback() {
            continue;
        }
        // Only end `i` answers through its flows: from where it listens now.
        if shared.targets[i].get() != Some(from) {
            shared.refuse(i);
            continue;
        }
        if shared.dead.lock().unwrap().contains(&peer) {
            shared.cut(i);
            continue;
        }
        shared.touch(i, peer);
        shared.arrive(i, Out::Front(i), Some(peer), &buf[..n]);
    }
}

/// Way `s`: send each queued datagram when it falls due, unless the way
/// is cut by then.
pub(super) async fn deliver(shared: Arc<Shared>, s: usize) {
    enum Next {
        Idle,
        At(Instant),
        Send(Queued),
        Cut,
    }
    loop {
        let next = {
            let mut w = shared.ways[s].lock().unwrap();
            match w.queue.front() {
                None => Next::Idle,
                Some(q) if q.due > Instant::now() => Next::At(q.due),
                Some(_) => {
                    let q = w.queue.pop_front().expect("a datagram at the front");
                    w.bytes -= q.bytes.len();
                    if q.refusal {
                        // The front asks its end again, and closes if it
                        // may: nothing is sent, and nothing counted.
                        if !w.conditions.cut {
                            shared.fronts[s].refused.notify_one();
                        }
                        continue;
                    }
                    if w.conditions.cut {
                        w.counts.cut += 1;
                        Next::Cut
                    } else {
                        Next::Send(q)
                    }
                }
            }
        };
        match next {
            Next::Idle => shared.wake[s].notified().await,
            Next::At(due) => {
                tokio::select! {
                    _ = tokio::time::sleep_until(due) => {}
                    _ = shared.wake[s].notified() => {}
                }
            }
            Next::Cut => shared.bump(),
            Next::Send(q) => {
                let out = match &q.out {
                    Out::Flow(back) => Some(back.clone()),
                    Out::Front(i) => shared.fronts[*i].sender(),
                };
                let sent = match out {
                    Some(out) => loopback(q.to).is_ok() && out.send_to(&q.bytes, q.to).await.is_ok(),
                    // The link is closed.
                    None => false,
                };
                {
                    let mut w = shared.ways[s].lock().unwrap();
                    if sent {
                        w.counts.delivered += 1;
                    } else {
                        w.counts.unreachable += 1;
                    }
                }
                shared.bump();
            }
        }
    }
}
