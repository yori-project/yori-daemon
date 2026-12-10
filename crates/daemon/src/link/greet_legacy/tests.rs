//! Greeting a holder of legacy: the daemon's hello as legacy says it, and a
//! holder that hangs up between its terminals and where they started.

use super::*;
use crate::link::{Approach, Handshake, Link};
use crate::log::Log;
use crate::state::LEGACY_MAJOR;
use std::time::Duration;

/// A holder of legacy at revision 9 that says its hello and its terminals,
/// then hangs up: the daemon's hello it read, once it has.
async fn hangs_up_after_its_terminals<R, W>(r: R, w: W) -> legacy::Hello
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
    let daemons: legacy::Hello = recv(&mut rd).await.unwrap().expect("the daemon's hello");
    let hello = legacy::Hello {
        generation: legacy::GENERATION,
        revision: 9,
        version: "0.1.1".into(),
        build: "legacyholder".into(),
        pid: 1,
        instance: 5,
    };
    send(&mut wr, &hello).await.unwrap();
    let held = legacy::Held {
        id: 1,
        name: "old/1".into(),
        command: "sh".into(),
        pid: 2,
        cols: 80,
        rows: 24,
        start: 0,
        end: 0,
        exited: None,
    };
    send(&mut wr, &legacy::FromHolder::Terminals(vec![held])).await.unwrap();
    daemons
}

#[tokio::test]
async fn a_holder_that_hangs_up_between_its_terminals_and_where_they_started_is_reached_again() {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (r, w) = tokio::io::split(theirs);
    let holder = tokio::spawn(hangs_up_after_its_terminals(r, w));
    let approach = Approach {
        hello: Hello::new("0.1.2", "aaaaaaaaaaaa"),
        version: "0.1.2+a1b2c3d".into(),
        wait: Duration::from_secs(30),
        log: Log::stderr(),
    };
    let (r, w) = tokio::io::split(ours);
    let Handshake::Unspoken(unspoken) = Link::connect(r, w, &approach, LEGACY_MAJOR, None).await else {
        panic!("adopted without where its terminals started")
    };
    assert!(unspoken.why.contains("hung up before saying where its terminals started"), "{}", unspoken.why);
    assert!(!unspoken.never, "it may yet answer");
    assert_eq!(unspoken.introduced.map(|i| (i.revision, i.hello.instance)), Some((9, 5)));
    let said = holder.await.unwrap();
    assert_eq!((said.version.as_str(), said.revision), ("0.1.2+a1b2c3d", legacy::REVISION), "legacy's whole version");
}
