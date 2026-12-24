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

/// `queued`, in the order the writer would write it.
fn written(queued: Vec<(u16, ServerMsg)>) -> Vec<(u16, ServerMsg)> {
    let (tx, mut rx) = mpsc::channel(queued.len());
    for msg in queued {
        tx.try_send(msg).unwrap();
    }
    let mut sched = Scheduler::default();
    std::iter::from_fn(|| {
        sched.drain_ready(&mut rx);
        sched.pop()
    })
    .collect()
}

fn small(bytes: &'static [u8]) -> ServerMsg {
    ServerMsg::Output(Bytes::from_static(bytes))
}

fn bulk() -> ServerMsg {
    ServerMsg::Output(Bytes::from(vec![0; INTERACTIVE_OUTPUT + 1]))
}

#[test]
fn what_isnt_a_streams_bytes_neither_passes_nor_is_passed() {
    let ended = || ServerMsg::Error { id: None, message: "ended".into() };
    for channel in [0, 1, 3] {
        let queued = vec![(2, bulk()), (channel, ended()), (1, small(b"after"))];
        assert_eq!(written(queued.clone()), queued, "on channel {channel}");
    }
}

#[test]
fn an_echo_still_passes_bulk_queued_after_what_keeps_its_place() {
    let kept = (0, ServerMsg::Done { id: 1 });
    let queued = vec![kept.clone(), (2, bulk()), (2, bulk()), (1, small(b"a"))];
    assert_eq!(written(queued), [kept, (1, small(b"a")), (2, bulk()), (2, bulk())]);
}

#[test]
fn a_flush_mark_comes_once_everything_before_it_is_written() {
    let queued = vec![(2, bulk()), (FLUSH, ServerMsg::Done { id: 77 }), (1, small(b"after"))];
    assert_eq!(written(queued.clone()), queued);
}
