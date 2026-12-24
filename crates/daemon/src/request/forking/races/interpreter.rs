use super::*;
use crate::holder::program::source::ProcessSnapshot;

impl Scene<'_> {
    pub(super) async fn interpreter_replaced(&self) {
        let process = self.source.program_session().unwrap();
        let before = ProcessSnapshot::capture(process).unwrap();
        std::fs::write(self.home.join("replacement"), "echo replacement-ready\nread -r remaining\n").unwrap();
        let mut events = self.source.subscribe_for_tests();
        self.source
            .link()
            .send(ToHolder::Input { id: self.source.holder_id(), bytes: b"replace-interpreter\n".to_vec() });
        let mut output = Vec::new();
        while !String::from_utf8_lossy(&output).contains("replacement-ready") {
            match events.recv().await.unwrap() {
                Event::Output(bytes) => output.extend_from_slice(&bytes),
                Event::Exited { .. } | Event::Lost => panic!("replacement stand-in exited"),
                _ => {}
            }
        }
        let after = ProcessSnapshot::capture(process).unwrap();
        assert_eq!(before.session, after.session);
        assert_eq!(before.group, after.group);
        assert_eq!(before.started, after.started);
        assert!(before.recheck().is_err(), "same-PID interpreter replacement retained its old snapshot");
    }
}
