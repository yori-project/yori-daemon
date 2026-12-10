//! The link's writer: a message it can't say to its holder ends the link,
//! said in the log, in either major.

use super::*;
use std::sync::Mutex as StdMutex;

#[tokio::test]
async fn a_message_past_the_frame_limit_ends_the_link_and_is_said() {
    for speaks in [Speaks::One, Speaks::Legacy { revision: legacy::REVISION }] {
        let said = Arc::new(StdMutex::new(Vec::<String>::new()));
        let into = said.clone();
        let log = Log::to(move |m| into.lock().unwrap().push(m.to_string()));
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (out, writer) = spawn_writer(hp::writer(ours), speaks, log);
        out.send(ToHolder::Input { id: 1, bytes: vec![b'x'; hp::MAX_FRAME] }).unwrap();
        let _ = out.send(ToHolder::Kill { id: 1 });
        writer.await.unwrap();
        let said = said.lock().unwrap().join("\n");
        assert!(said.contains("couldn't be said, so its link ends"), "{speaks:?}: {said}");
        assert!(said.contains("past the frame limit"), "{speaks:?}: {said}");
        let mut rd = hp::reader(theirs);
        assert!(yori_proto::recv_frame(&mut rd).await.unwrap().is_none(), "{speaks:?}: nothing after it");
    }
}
