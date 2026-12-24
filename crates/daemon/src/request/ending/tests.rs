//! A checked end refused as watched is answered only once the asker's
//! subscription has been sent the listing it was decided on, so the
//! asker's list already has everyone it names.

use crate::grant::MadeFrom;
use crate::link::{Link, Speaks};
use crate::terminal::{FirstScreen, InHolder, Terminal, new_screen};
use crate::{Conn, Daemon, Grant, Peer};
use futures_util::FutureExt as _;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::{mpsc, watch};
use yori_proto::holder::ToHolder;
use yori_proto::{Change, PersonId, Refusal, Role, ServerMsg};

/// A connection `id` with `grant`, from `peer`, and what it is sent.
fn conn(id: u64, grant: Grant, peer: Peer) -> (Conn, mpsc::Receiver<(u16, ServerMsg)>) {
    let (out, told) = mpsc::channel(64);
    let conn = Conn {
        checked_paste: Arc::default(),
        id,
        changing_keys: Arc::default(),
        name: "a test's".into(),
        capabilities: Arc::new([]),
        grant,
        peer,
        out,
        channels: Arc::default(),
        handed_over: Arc::new(AtomicU64::new(0)),
        subscription: Arc::default(),
        hangup: Arc::new(watch::channel(None).0),
        flushes: Arc::default(),
        looking: Arc::default(),
        caller: MadeFrom::Outside,
    };
    (conn, told)
}

/// A running terminal, `api/1`, in a holder that is only a link, and
/// what that link sends its holder.
fn running(d: &Daemon) -> (Arc<Terminal>, UnboundedReceiver<ToHolder>) {
    let (link, outbox) = Link::to_outbox(Speaks::One);
    let mut sessions = d.sessions.lock().unwrap();
    let place = sessions.begin_new("api", None).unwrap();
    let screen = new_screen(80, 24).unwrap();
    let t = Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link, id: 1 },
        FirstScreen { screen, applied: 0, approximate: None },
    );
    sessions.started(t.clone());
    (t, outbox)
}

#[tokio::test]
async fn watched_is_answered_only_once_the_askers_listing_names_the_watcher() {
    let d = Daemon::new();
    let (t, _outbox) = running(&d);
    let (alice, _alice_told) = conn(1, Grant::Machine, Peer::ThisMachine);
    let (wake, _) = d.events.subscribe(alice.id, Grant::Machine, None, None);
    let key = yori_net::DeviceKey::generate().unwrap().public();
    let kai_grant = Grant::sessions([(t.session(), Role::Editor)]);
    let (kai, _kai_told) = conn(2, kai_grant, Peer::Key { key, network: false });
    d.attach(&kai, 1, "api/1", 80, 24, None).await.unwrap();

    let mut ending = std::pin::pin!(d.end_checked(&alice, 9, "api/1", &[]));
    assert!(ending.as_mut().now_or_never().is_none(), "answered before alice's listing has kai");
    let crate::events::Next::Events(sent) = d.events.next(alice.id, &wake) else { panic!("kai's coming not queued") };
    assert!(sent.iter().any(|(_, c)| matches!(c, Change::Member { .. })), "kai's coming not among {sent:?}");
    // Asking again says the batch was sent.
    d.events.next(alice.id, &wake);
    let ServerMsg::Refused { refusal: Refusal::Watched { people }, .. } = ending.await else { panic!("not watched") };
    let named: Vec<PersonId> = people.into_iter().map(|w| w.id).collect();
    assert_eq!(named, [PersonId::Member(key.fingerprint())]);
}
