use super::*;
use bytes::Bytes;

#[test]
fn interactive_output_overtakes_queued_bulk_frames_while_keeping_per_channel_order() {
    let mut sched = Scheduler::default();
    // Channel 2 floods 4 large 16 KiB output chunks.
    for i in 0u8..4 {
        let mut payload = vec![i; 16 * 1024];
        payload[0] = i;
        sched.push(2, ServerMsg::Output(Bytes::from(payload)));
    }
    // Channel 3 streams history.
    sched.push(3, ServerMsg::History { bytes: Bytes::from_static(b"hist-1"), last: false });
    sched.push(3, ServerMsg::History { bytes: Bytes::from_static(b"hist-2"), last: true });
    // Channel 1 has a 1-byte interactive keystroke echo.
    sched.push(1, ServerMsg::Output(Bytes::from_static(b"a")));
    sched.push(1, ServerMsg::Output(Bytes::from_static(b"b")));

    // Both interactive echoes go first, in order.
    assert_eq!(sched.pop(), Some((1, ServerMsg::Output(Bytes::from_static(b"a")))));
    assert_eq!(sched.pop(), Some((1, ServerMsg::Output(Bytes::from_static(b"b")))));

    // Bulk channels then alternate round-robin while keeping strict per-channel FIFO.
    let mut ch2 = Vec::new();
    let mut ch3 = Vec::new();
    let mut order = Vec::new();
    while let Some((ch, msg)) = sched.pop() {
        order.push(ch);
        match (ch, msg) {
            (2, ServerMsg::Output(b)) => ch2.push(b[0]),
            (3, ServerMsg::History { bytes: b, .. }) => ch3.push(b),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(order, vec![2, 3, 2, 3, 2, 2]);
    assert_eq!(ch2, vec![0, 1, 2, 3]);
    assert_eq!(ch3, vec![Bytes::from_static(b"hist-1"), Bytes::from_static(b"hist-2")]);
}

#[test]
fn flush_barrier_stops_draining_until_everything_before_it_is_popped() {
    let (tx, mut rx) = mpsc::channel(16);
    tx.try_send((2, ServerMsg::History { bytes: Bytes::from_static(b"before"), last: true })).unwrap();
    tx.try_send((FLUSH, ServerMsg::Done { id: 77 })).unwrap();
    tx.try_send((1, ServerMsg::Output(Bytes::from_static(b"after")))).unwrap();

    let mut sched = Scheduler::default();
    sched.drain_ready(&mut rx);
    assert_eq!(sched.flush, Some(77));
    assert_eq!(sched.pop(), Some((2, ServerMsg::History { bytes: Bytes::from_static(b"before"), last: true })));
    assert_eq!(sched.pop(), None, "nothing after the flush barrier is drained yet");

    // Once the flush fires, draining resumes for messages after it.
    assert_eq!(sched.flush.take(), Some(77));
    sched.drain_ready(&mut rx);
    assert_eq!(sched.pop(), Some((1, ServerMsg::Output(Bytes::from_static(b"after")))));
}
