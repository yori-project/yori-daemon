use super::*;
use std::time::Duration;
use yori_proto::major::Major;

const WAIT: Duration = Duration::from_secs(10);

/// One end's halves of a stream between two ends.
type Halves = (Writer, Reader);

/// A stream between two ends, in memory, on a connection of major 1:
/// each end's halves.
fn link() -> (Halves, Halves) {
    link_in(Major::One)
}

/// A stream between two ends, in memory, on a connection of `major`.
fn link_in(major: Major) -> (Halves, Halves) {
    let (a, b) = tokio::io::duplex(8 << 10);
    let ((a_read, a_write), (b_read, b_write)) = (tokio::io::split(a), tokio::io::split(b));
    let halves = |write, read| (Framed::new(Box::new(write) as _, major), Framed::new(Box::new(read) as _, major));
    (halves(a_write, a_read), halves(b_write, b_read))
}

/// What the protocol reads from `pipe` until it has `len` bytes.
async fn read(pipe: &mut DuplexStream, len: usize) -> Vec<u8> {
    let mut got = vec![0u8; len];
    tokio::time::timeout(WAIT, pipe.read_exact(&mut got)).await.expect("the bytes never came").unwrap();
    got
}

fn counting(from: u32, to: u32) -> Vec<u8> {
    (from..to).flat_map(u32::to_be_bytes).collect()
}

/// Move both pumps to a new stream between them, on a connection of
/// `major`, as two ends of a connection that moved do: the listener says
/// what it has delivered (`Resumed`) and reads on; the dialer stops
/// reading, goes on from what the listener said, and says what it
/// delivered (`Moved`); the listener then stops reading the old stream and
/// goes on from that.
async fn moves(dialer: &Pump, listener: &Pump, major: Major) {
    let ((d_send, d_recv), (l_send, l_recv)) = link_in(major);
    let resumed = listener.delivered();
    let moved = dialer.stop_reading().await.unwrap();
    dialer.go_on(d_send, d_recv, resumed);
    listener.stop_reading().await.unwrap();
    listener.go_on(l_send, l_recv, moved);
}

#[tokio::test]
async fn bytes_go_both_ways_in_order_and_the_end_follows_them() {
    let ((d_send, d_recv), (l_send, l_recv)) = link();
    let (_dialer, mut d) = Pump::start(d_send, d_recv);
    let (_listener, mut l) = Pump::start(l_send, l_recv);
    let (up, down) = (counting(0, 100_000), counting(500_000, 520_000));
    let writing = async {
        d.write_all(&up).await.unwrap();
        d.shutdown().await.unwrap();
    };
    let (_, got) = tokio::join!(writing, read(&mut l, up.len()));
    assert!(got == up);
    l.write_all(&down).await.unwrap();
    assert!(read(&mut d, down.len()).await == down);
    let mut more = Vec::new();
    tokio::time::timeout(WAIT, l.read_to_end(&mut more)).await.unwrap().unwrap();
    assert!(more.is_empty(), "the end came after the bytes, and nothing after it");
}

#[tokio::test]
async fn bytes_written_through_a_move_arrive_once_and_in_order() {
    // In each major, and moved onto a connection that settled another.
    for (began, moved) in [(Major::Legacy, Major::Legacy), (Major::One, Major::One), (Major::Legacy, Major::One)] {
        let ((d_send, d_recv), (l_send, l_recv)) = link_in(began);
        let (dialer, mut d) = Pump::start(d_send, d_recv);
        let (listener, mut l) = Pump::start(l_send, l_recv);
        d.write_all(&counting(0, 10_000)).await.unwrap();
        let first = read(&mut l, 40_000).await;
        // More goes, and the connection moves while some of it is on its way.
        d.write_all(&counting(10_000, 20_000)).await.unwrap();
        moves(&dialer, &listener, moved).await;
        d.write_all(&counting(20_000, 30_000)).await.unwrap();
        let rest = read(&mut l, 80_000).await;
        assert!([first, rest].concat() == counting(0, 30_000), "{began:?} to {moved:?}");
        // And the other way, after the move.
        l.write_all(b"back").await.unwrap();
        assert_eq!(read(&mut d, 4).await, b"back");
    }
}

#[tokio::test]
async fn what_was_on_its_way_on_a_path_that_died_comes_by_the_next() {
    // The dialer writes into a stream whose far end the test holds: what
    // goes into it never reaches the listener, as on a path that died.
    let ((d_send, d_recv), (_far_send, mut far_recv)) = link();
    let (dialer, mut d) = Pump::start(d_send, d_recv);
    let ((gone_send, gone_recv), (l_send, l_recv)) = link();
    drop((gone_send, gone_recv));
    let (listener, mut l) = Pump::start(l_send, l_recv);
    let writing = tokio::spawn(async move {
        d.write_all(&counting(0, 50_000)).await.unwrap();
        d
    });
    let mut lost = [0u8; 4096];
    tokio::time::timeout(WAIT, far_recv.stream.read_exact(&mut lost))
        .await
        .expect("nothing went into the path")
        .unwrap();
    // The connection moves: all of it comes, what was lost too.
    moves(&dialer, &listener, Major::One).await;
    assert!(read(&mut l, 200_000).await == counting(0, 50_000));
    let mut d = writing.await.unwrap();
    l.write_all(b"ok").await.unwrap();
    assert_eq!(read(&mut d, 2).await, b"ok");
}

#[tokio::test]
async fn moves_one_after_another_lose_and_repeat_nothing() {
    let ((d_send, d_recv), (l_send, l_recv)) = link();
    let (dialer, mut d) = Pump::start(d_send, d_recv);
    let (listener, mut l) = Pump::start(l_send, l_recv);
    let mut sent = 0u32;
    for n in 0..5 {
        d.write_all(&counting(sent, sent + 3_000)).await.unwrap();
        l.write_all(&counting(sent, sent + 1_000)).await.unwrap();
        sent += 3_000;
        // Each move to a connection of the other major.
        moves(&dialer, &listener, [Major::Legacy, Major::One][n % 2]).await;
    }
    assert!(read(&mut l, sent as usize * 4).await == counting(0, sent));
    let back: Vec<u8> = (0..5).flat_map(|n| counting(n * 3_000, n * 3_000 + 1_000)).collect();
    assert!(read(&mut d, back.len()).await == back);
}

#[tokio::test]
async fn bytes_that_come_again_are_passed_over_and_a_stream_that_ends_waits_for_the_next() {
    let ((d_send, d_recv), (mut far_send, far_recv)) = link();
    let (pump, mut protocol) = Pump::start(d_send, d_recv);
    far_send.write(Frame::Data { at: 0, bytes: b"hello".to_vec() }).await.unwrap();
    far_send.write(Frame::Data { at: 2, bytes: b"llo world".to_vec() }).await.unwrap();
    assert_eq!(read(&mut protocol, 11).await, b"hello world");
    // The stream ends, as an old one does once its far end moved on.
    drop((far_send, far_recv));
    let ((mine_send, mine_recv), (mut far_send, _far_recv)) = link();
    pump.go_on(mine_send, mine_recv, 0);
    far_send.write(Frame::Data { at: 0, bytes: b"hello world!".to_vec() }).await.unwrap();
    assert_eq!(read(&mut protocol, 1).await, b"!");
    assert_eq!(*pump.broken().borrow(), None);
}

#[tokio::test]
async fn a_frame_of_a_kind_a_later_release_added_is_passed_over() {
    let ((d_send, d_recv), (mut far_send, _far_recv)) = link();
    let (pump, mut protocol) = Pump::start(d_send, d_recv);
    // A case of `MoveFrame`'s `oneof` this build lacks: field 40, two bytes.
    let later = [0, 0, 0, 5, 0xc2, 0x02, 2, 8, 1];
    far_send.stream.write_all(&later).await.unwrap();
    far_send.write(Frame::Data { at: 0, bytes: b"after it".to_vec() }).await.unwrap();
    assert_eq!(read(&mut protocol, 8).await, b"after it");
    assert_eq!(*pump.broken().borrow(), None);
}

/// What a pump makes of the stream carrying `frame` (or `garbage`, raw).
async fn breaks_on(wire: Vec<u8>) -> String {
    let ((mine_send, mine_recv), (mut far_send, _far_recv)) = link();
    let (pump, _protocol) = Pump::start(mine_send, mine_recv);
    let mut broken = pump.broken();
    far_send.stream.write_all(&wire).await.unwrap();
    let why = tokio::time::timeout(WAIT, broken.wait_for(Option::is_some)).await.expect("it never broke").unwrap();
    why.clone().unwrap()
}

/// `frame` as major 1 writes it.
async fn wire(frame: Frame) -> Vec<u8> {
    let mut wire = Framed::new(Vec::new(), Major::One);
    wire.write(frame).await.unwrap();
    wire.stream
}

#[tokio::test]
async fn a_stream_that_carries_what_none_does_breaks_its_connection() {
    let gap = breaks_on(wire(Frame::Data { at: 4, bytes: b"x".to_vec() }).await).await;
    assert_eq!(gap, "bytes from 4 came with 0 delivered");
    let ack = breaks_on(wire(Frame::Ack(1)).await).await;
    assert_eq!(ack, "it acknowledged 1 bytes of 0 written");
    let finish = breaks_on(wire(Frame::Finish { at: 3 }).await).await;
    assert_eq!(finish, "it finished at byte 3 with 0 delivered");
    let resume = breaks_on(wire(Frame::Moved { delivered: 0 }).await).await;
    assert_eq!(resume, "Moved { delivered: 0 } came where the protocol's bytes go");
    let garbage = breaks_on(vec![0, 0, 0, 2, 0xff, 0xff]).await;
    assert!(!garbage.is_empty());
}

#[tokio::test]
async fn the_end_written_on_a_path_that_died_comes_by_the_next() {
    // The protocol wrote ten bytes and its last; the other end delivered
    // the bytes, but the end was lost with the path, and the move goes on
    // from before what the other end acknowledged.
    let ((mine_send, mine_recv), (_far_send, _far_recv)) = link();
    let (pump, mut protocol) = Pump::start(mine_send, mine_recv);
    protocol.write_all(&[7; 10]).await.unwrap();
    protocol.shutdown().await.unwrap();
    tokio::time::timeout(WAIT, async {
        while !pump.shared.finished() {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    pump.shared.acked(10).unwrap();
    let ((mine_send, mine_recv), (_far_send, mut far_recv)) = link();
    pump.go_on(mine_send, mine_recv, 0);
    let frame = tokio::time::timeout(WAIT, far_recv.read()).await.expect("nothing came").unwrap();
    assert_eq!(frame, Some(Frame::Finish { at: 10 }));
}

#[tokio::test]
async fn a_move_that_says_more_was_delivered_than_was_written_breaks_the_stream() {
    let ((mine_send, mine_recv), _far) = link();
    let (pump, _protocol) = Pump::start(mine_send, mine_recv);
    let mut broken = pump.broken();
    let ((mine_send, mine_recv), _far) = link();
    pump.go_on(mine_send, mine_recv, 100);
    let why = tokio::time::timeout(WAIT, broken.wait_for(Option::is_some)).await.expect("it never broke").unwrap();
    assert_eq!(why.as_deref(), Some("it acknowledged 100 bytes of 0 written"));
}

#[tokio::test]
async fn the_other_end_acknowledges_the_last_bytes_once_the_end_follows_them() {
    // #245: an acknowledgement came only every 64 KiB, so the end that
    // wrote a short last message and finished never knew it was
    // delivered, and its holder waited for the connection's end instead.
    let ((d_send, d_recv), (l_send, l_recv)) = link();
    let (listener, mut l) = Pump::start(l_send, l_recv);
    let (_dialer, mut d) = Pump::start(d_send, d_recv);
    let mut delivered = listener.all_delivered();
    l.write_all(b"let in no more").await.unwrap();
    l.shutdown().await.unwrap();
    assert!(!*delivered.borrow(), "delivered before the other end read it");
    let mut got = Vec::new();
    tokio::time::timeout(WAIT, d.read_to_end(&mut got)).await.unwrap().unwrap();
    assert_eq!(got, b"let in no more");
    tokio::time::timeout(WAIT, delivered.wait_for(|all| *all)).await.expect("never acknowledged").unwrap();
}
