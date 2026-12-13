//! The holder's writer: a message past the frame limit ends the daemon's
//! connection, said in the log, and nothing after it is sent.

use super::*;
use std::sync::Mutex;

#[tokio::test]
async fn a_message_past_the_frame_limit_ends_the_connection_and_is_said() {
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let into = said.clone();
    let log = Log::to(move |m| into.lock().unwrap().push(m.to_string()));
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (out, writer) = spawn_writer(hp::writer(ours), log);
    out.send(FromHolder::Output { id: 1, at: 0, bytes: vec![b'x'; hp::MAX_FRAME] }).await.unwrap();
    let _ = out.send(FromHolder::Busy).await;
    let mut rd = hp::reader(theirs);
    assert!(recv_frame(&mut rd).await.unwrap().is_none(), "nothing sent, and the connection ends");
    drop(writer);
    let said = said.lock().unwrap().join("\n");
    assert!(said.contains("past the frame limit, so the daemon's connection ends"), "{said}");
}

#[test]
fn interactive_terminal_output_overtakes_bulk_sibling_flood_in_holder_scheduler() {
    let mut sched = HolderScheduler::default();
    sched.push(FromHolder::Output { id: 1, at: 0, bytes: vec![b'a'; 16 * 1024] });
    sched.push(FromHolder::Output { id: 1, at: 16 * 1024, bytes: vec![b'b'; 16 * 1024] });
    sched.push(FromHolder::Output { id: 2, at: 0, bytes: b"k".to_vec() });
    sched.push(FromHolder::Wrote { id: 2, bytes: 1 });

    assert_eq!(sched.pop(), Some(FromHolder::Output { id: 2, at: 0, bytes: b"k".to_vec() }));
    assert_eq!(sched.pop(), Some(FromHolder::Wrote { id: 2, bytes: 1 }));
    assert_eq!(sched.pop(), Some(FromHolder::Output { id: 1, at: 0, bytes: vec![b'a'; 16 * 1024] }));
    assert_eq!(sched.pop(), Some(FromHolder::Output { id: 1, at: 16 * 1024, bytes: vec![b'b'; 16 * 1024] }));
}
