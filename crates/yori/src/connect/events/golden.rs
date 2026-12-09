//! `yori connect --events` as 0.1.1 writes it, which the app reads: one
//! line of every kind of event, held to golden output
//! (`cli/connect-events.jsonl`).

use super::{Events, Finished, Step, Undone};
use crate::connect::remote::probe::Facts;

#[test]
fn release_writes_every_kind_of_event() {
    let dir = super::tests::scratch();
    let path = dir.join("events");
    let events = Events::open(Some(&path)).expect("the events file");
    events.reaching("alice@studio", "10.0.0.2", 2222);
    let facts = Facts { os: "Linux".into(), arch: "x86_64".into(), home: "/home/alice".into(), ..Facts::default() };
    events.looked("Linux x86_64, home /home/alice; no yori there yet", &facts);
    let running = Facts {
        version: Some("yori 0.1.1 (a1b2c3d)".into()),
        daemon: Some("daemon 0.1.1+a1b2c3d (build aaaaaaaaaaaa) (pid 7)".into()),
        running: vec!["api/1".into()],
        ..facts
    };
    events.looked("Linux x86_64, home /home/alice; yori 0.1.1 running", &running);
    events.plan("install", &["copy yori to alice@studio".into(), "start its daemon".into()], Some("then trust it"));
    events.question("go-on", "Go on?");
    events.answer("go-on", true);
    for step in [Step::Copy, Step::Start, Step::Restart, Step::Trust, Step::Record, Step::Dial] {
        events.begin(step, None);
        events.did(step, Some("done"));
    }
    events.done(&Finished {
        result: "installed",
        name: "studio".into(),
        fingerprint: Some("6cf2…d7c8".into()),
        rtt_ms: Some(2.25),
        warning: Some("its UDP port 4710 isn't reachable".into()),
    });
    let failed = anyhow::anyhow!("starting its daemon failed: no").context(Undone("nothing was left".into()));
    events.failed(&failed);
    drop(events);
    crate::golden::folder().check("cli/connect-events.jsonl", &std::fs::read(&path).expect("the events"));
    std::fs::remove_dir_all(&dir).expect("removing the scratch folder");
}
