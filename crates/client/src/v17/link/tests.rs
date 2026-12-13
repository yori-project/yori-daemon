use super::*;

/// A write that fails, the daemon having stopped reading as it closes the
/// connection, ends only the writing for a while: what the daemon still
/// sends is read to its end, its last message among it (`LetInNoMore`,
/// #231), and the reader ends the link. A daemon that stopped reading and
/// keeps the connection open never has it end that way: the link ends
/// `close_reason_wait` after the write failed, so the client dials again.
#[tokio::test(start_paused = true)]
async fn a_failed_write_leaves_the_link_to_its_reader_for_the_close_reason_wait_then_ends_it() {
    let (ours, theirs) = tokio::io::duplex(64);
    drop(theirs);
    let (_, wr) = tokio::io::split(ours);
    let (out, frames) = tokio::sync::mpsc::channel(4);
    let (urgent, urgent_rx) = tokio::sync::mpsc::channel(4);
    let link = std::sync::Arc::new(Link {
        me: 1,
        sees_all: false,
        capabilities: Vec::new(),
        build: std::sync::Mutex::new(None),
        files_not_read: std::sync::Mutex::new(None),
        forwards: std::sync::Mutex::new(None),
        speech: Speech::Legacy,
        out,
        urgent,
        waiting: std::sync::Mutex::new(std::collections::HashMap::new()),
        routes: std::sync::Mutex::new(std::collections::HashMap::new()),
        closing: std::sync::Mutex::new(std::collections::HashMap::new()),
        gone: tokio::sync::watch::channel(false).0,
        _quic: None,
        cut_off: std::sync::Mutex::new(None),
    });
    let started = tokio::time::Instant::now();
    let writing = tokio::spawn(write(yori_proto::writer(Box::new(wr)), frames, urgent_rx, link.clone()));
    link.out.send(bytes::Bytes::from_static(b"a frame")).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), writing).await.unwrap().unwrap();
    assert!(link.is_gone(), "the link was never ended");
    let waited = started.elapsed();
    let wait = yori_proto::timers::get().close_reason_wait;
    assert!(waited >= wait, "the link was ended {waited:?} on, before its reader had {wait:?} to end it");
}

#[tokio::test]
async fn urgent_frames_overtake_queued_normal_frames() {
    let (ours, theirs) = tokio::io::duplex(4096);
    let (_, wr) = tokio::io::split(ours);
    let (rd, _) = tokio::io::split(theirs);
    let mut rd = yori_proto::reader(rd);
    let (out, frames) = tokio::sync::mpsc::channel(8);
    let (urgent, urgent_rx) = tokio::sync::mpsc::channel(8);
    let link = std::sync::Arc::new(Link {
        me: 1,
        sees_all: false,
        capabilities: Vec::new(),
        build: std::sync::Mutex::new(None),
        files_not_read: std::sync::Mutex::new(None),
        forwards: std::sync::Mutex::new(None),
        speech: Speech::Legacy,
        out,
        urgent,
        waiting: std::sync::Mutex::new(std::collections::HashMap::new()),
        routes: std::sync::Mutex::new(std::collections::HashMap::new()),
        closing: std::sync::Mutex::new(std::collections::HashMap::new()),
        gone: tokio::sync::watch::channel(false).0,
        _quic: None,
        cut_off: std::sync::Mutex::new(None),
    });
    link.out.send(bytes::Bytes::from_static(b"bulk-1")).await.unwrap();
    link.out.send(bytes::Bytes::from_static(b"bulk-2")).await.unwrap();
    link.urgent.send(bytes::Bytes::from_static(b"key-1")).await.unwrap();
    let writing = tokio::spawn(write(yori_proto::writer(Box::new(wr)), frames, urgent_rx, link.clone()));
    let first = yori_proto::recv_frame(&mut rd).await.unwrap().unwrap();
    let second = yori_proto::recv_frame(&mut rd).await.unwrap().unwrap();
    let third = yori_proto::recv_frame(&mut rd).await.unwrap().unwrap();
    assert_eq!(&first[..], b"key-1");
    assert_eq!(&second[..], b"bulk-1");
    assert_eq!(&third[..], b"bulk-2");
    link.end();
    let _ = writing.await;
}
