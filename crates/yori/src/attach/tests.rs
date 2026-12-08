//! `yori attach` against daemons the test plays (the client crate's fakes,
//! `yori_client::fake`): of this version, and older ones, which say less. Who
//! has control is heard from the scripts the app's pane hears in its own test
//! (`yori_client::fake::control_script`), and asserted as the same
//! literal sequences there.

use super::keys::{Action, act, type_in};
use super::shown::Shown;
use super::*;
use yori_client::Role;
use yori_client::fake::control_script::{
    self, as_the_asker, as_the_driver, attached, every_version, hear_until, mark, presence,
};
use yori_client::fake::{self, CHANNEL, proto};

/// A fake daemon of each version is that version, as its client reads it.
#[tokio::test]
async fn a_fake_daemon_of_each_version_is_read_as_that_version() {
    for version in every_version() {
        assert_eq!(proto::daemon_version(proto::PROTOCOL_VERSION, &fake::capabilities(version)), version);
        let (_client, d) = fake::client(version, 1).await.unwrap();
        assert_eq!(d.speaks(), version);
    }
}

/// What attach's status came to, hearing one daemon of `version` play a
/// control script.
struct Heard {
    /// What it said of control, in order.
    news: Vec<String>,
    /// Each list of askers the title showed, in order.
    askers: Vec<Vec<String>>,
    status: Status,
}

/// `steps` played by a daemon of `version`, heard by attach's status.
async fn heard(version: u32, steps: Vec<Vec<proto::ServerMsg>>) -> Heard {
    let mut status = Status::new("pair".into(), None);
    let (mut news, mut askers) = (Vec::new(), Vec::new());
    control_script::play(version, steps, |event| {
        let noted = status.note.clone();
        status.hear(event);
        if control_script::is_control_news(event) && status.note != noted {
            news.push(status.note.clone().unwrap_or_default());
        }
        let names: Vec<String> = status.presence.askers().into_iter().map(|m| m.name.clone()).collect();
        if !names.is_empty() {
            askers.push(names);
        }
    })
    .await;
    Heard { news, askers, status }
}

/// The driver's side, on a daemon of every version: the
/// same askers and news as the app's pane says
/// (`model::pane_hears_control`).
#[tokio::test]
async fn attach_hears_who_has_control_as_the_driver() {
    for version in every_version() {
        let heard = heard(version, as_the_driver()).await;
        let first = heard.askers.first().map(|a| a.iter().map(String::as_str).collect::<Vec<_>>());
        match version {
            // The daemon says who is you, the order of asks and how
            // control moved.
            v if v >= proto::TELLS_SINCE => {
                assert_eq!(first.as_deref(), Some(&["mia", "kai"][..]), "{version}");
                assert_eq!(
                    heard.news,
                    ["kai handed back: you drive", "mia asked to drive: no answer, so the ask ended"]
                );
            }
            // Older daemons say less:
            // the asks in the order listed, nothing of who moved control;
            // a daemon of 17 knows no asks at all.
            18 | 19 => {
                assert_eq!(first.as_deref(), Some(&["kai", "mia"][..]), "{version}");
                assert_eq!(heard.news, ["mia asked to drive: no answer, so the ask ended"], "{version}");
            }
            _ => assert!(heard.askers.is_empty() && heard.news.is_empty(), "{version}"),
        }
        let you = heard.status.presence.watchers.iter().filter(|m| m.is_you).count();
        assert_eq!(you, 1, "{version}: alice alone is you");
        assert!(heard.status.presence.is_driving());
        assert_eq!(heard.status.line(&shown_at((80, 24))), "yori pair · you drive · with kai, mia · ^] ? keys");
    }
}

/// The asker's side, and control moved every way, on a daemon of every
/// version: the same news as the app's pane says
/// (`model::pane_hears_control`). Who isn't known is "someone".
#[tokio::test]
async fn attach_hears_who_has_control_as_the_asker() {
    for version in every_version() {
        let heard = heard(version, as_the_asker()).await;
        let asks = ["kai said not now", "kai didn't answer", "mia drives now: you asked them instead"];
        let expected: Vec<&str> = match version {
            v if v >= proto::TELLS_SINCE => asks
                .into_iter()
                .chain([
                    "mia handed you control: your keys go here",
                    "kai took control",
                    "nobody drives pair now",
                    "someone said not now",
                    "someone asked to drive: no answer, so the ask ended",
                    "kai made you a viewer: you watch pair",
                ])
                .collect(),
            18 | 19 => asks
                .into_iter()
                .chain(["someone said not now", "someone asked to drive: no answer, so the ask ended"])
                .collect(),
            _ => Vec::new(),
        };
        assert_eq!(heard.news, expected, "{version}");
        assert!(!heard.status.presence.is_driving() && heard.status.presence.role() == Some(Role::Viewer), "{version}");
    }
}

/// `^] d` is a detach as the daemon counts it, never a connection
/// dropped: the channel's `Close` reaches the daemon and its `Closed` is
/// waited for before the client goes, even with events the window never
/// read waiting in the attachment. The daemon answers only once it has
/// read the `Close`, so a client that went first fails here.
#[tokio::test]
async fn detaching_closes_the_channel_before_the_client_goes_whatever_waits_unread() {
    for version in [proto::PROTOCOL_VERSION, 17] {
        let (client, mut d, a) = attached(version).await;
        for n in 0..32u8 {
            d.send(CHANNEL, &proto::ServerMsg::Output(bytes::Bytes::from(vec![b'a' + n % 26; 64]))).await;
        }
        let leaving = tokio::spawn(async move {
            a.close().await;
            client.close().await;
        });
        while !matches!(d.next_on(CHANNEL).await, proto::ClientMsg::Close) {}
        d.send(CHANNEL, &proto::ServerMsg::Closed).await;
        tokio::time::timeout(Duration::from_secs(10), leaving).await.expect("it left").unwrap();
    }
}

/// A paste bigger than everything that can wait for a slow link (the
/// attachment's queue, the connection's, the transport's) arrives whole
/// and in order: the keys wait for room, holding up what reads them,
/// never dropped. The daemon here reads only as the client is held up.
#[tokio::test]
async fn a_paste_bigger_than_the_queue_over_a_slow_link_arrives_whole_and_in_order() {
    let (_client, mut d, a) = attached(proto::PROTOCOL_VERSION).await;
    let chunks: Vec<Vec<u8>> = (0..20_000u32).map(|n| format!("{n:05}.").into_bytes()).collect();
    assert!(chunks.len() > yori_client::Attachment::QUEUE * 8);
    let want = chunks.concat();
    let typing = tokio::spawn(async move {
        for chunk in chunks {
            assert_eq!(type_in(&a, chunk, "studio").await, None, "no key is dropped");
        }
        a
    });
    let mut got = Vec::new();
    while got.len() < want.len() {
        if let proto::ClientMsg::Input(keys) = d.next_on(CHANNEL).await {
            got.extend_from_slice(&keys);
        }
    }
    assert_eq!(got, want);
    let _a = tokio::time::timeout(Duration::from_secs(10), typing).await.expect("typed").unwrap();
}

/// `^] d` with the attachment's queue full (a paste the link hasn't
/// taken yet): the close waits for room, so it goes out after the keys
/// and before the client does, every key first.
#[tokio::test]
async fn detaching_with_the_queue_full_still_closes_the_channel_after_every_key() {
    let (client, mut d, a) = attached(proto::PROTOCOL_VERSION).await;
    // Nothing read: the queue fills. (The close may still find room,
    // once the daemon starts reading: what this proves is the order,
    // every key and then the close before the client goes.)
    let mut queued = Vec::new();
    loop {
        let keys = format!("{:06}", queued.len() / 6).into_bytes();
        match a.input(keys.clone()) {
            Ok(()) => queued.extend(keys),
            Err(yori_client::Error::Busy) => break,
            Err(e) => panic!("{e}"),
        }
        assert!(queued.len() < 6 << 20, "the queue never filled");
    }
    let leaving = tokio::spawn(async move {
        a.close().await;
        client.close().await;
    });
    let mut got = Vec::new();
    loop {
        match d.next_on(CHANNEL).await {
            proto::ClientMsg::Input(keys) => got.extend_from_slice(&keys),
            proto::ClientMsg::Close => break,
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(got, queued, "every key, then the close");
    d.send(CHANNEL, &proto::ServerMsg::Closed).await;
    tokio::time::timeout(Duration::from_secs(10), leaving).await.expect("it left").unwrap();
}

/// `^] d` just as the terminal ends, with events the window never read
/// waiting: its channel is closed already, so the close is answered at
/// once rather than after its wait for a `Closed`.
#[tokio::test]
async fn detaching_as_the_terminal_ends_returns_at_once() {
    let (_client, mut d, a) = attached(proto::PROTOCOL_VERSION).await;
    for _ in 0..300 {
        d.send(CHANNEL, &proto::ServerMsg::Output(bytes::Bytes::from_static(b"x"))).await;
    }
    d.send(CHANNEL, &proto::ServerMsg::Exited { code: Some(0) }).await;
    // The attachment has taken the end: it closes the channel itself.
    while !matches!(d.next_on(CHANNEL).await, proto::ClientMsg::Close) {}
    // Well inside the 2 s a close waits for a `Closed` that never comes.
    tokio::time::timeout(Duration::from_secs(2), a.close()).await.expect("answered at once");
}

/// One terminal of session `pair`: `build` (id `id`), `state`.
fn listing(id: u64, state: proto::TerminalState) -> Vec<proto::SessionInfo> {
    let build = proto::TerminalInfo {
        id,
        number: 2,
        name: Some("build".into()),
        command: "make".into(),
        folder: None,
        title: None,
        cols: 80,
        rows: 24,
        state,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: None,
        started_by: None,
        agent: None,
        parent: None,
        conversation: None,
    };
    vec![proto::SessionInfo {
        id: 1,
        name: "pair".into(),
        members: Vec::new(),
        terminals: vec![build],
        structure: Default::default(),
        role: None,
        shared: false,
    }]
}

/// Attached as `asked` while the list says `listed`; the connection
/// ends: what the attachment attaches as on the next.
async fn attached_again_as(asked: &str, listed: Vec<proto::SessionInfo>) -> String {
    let version = proto::PROTOCOL_VERSION;
    let (client, mut d) = fake::client_listing(version, 1, listed.clone()).await.unwrap();
    let _a = fake::attach(&client, &mut d, asked, "pair/build", Size::new(80, 24), b"$ ").await.unwrap();
    let mut again = fake::reconnect(&client, version, 1, listed).await.unwrap();
    loop {
        if let (0, proto::ClientMsg::Attach { terminal, .. }) = again.next().await {
            return terminal;
        }
    }
}

/// After a restart a terminal is attached again by its id, never by
/// an address another may have taken: one attached by its id keeps it
/// whatever the list says at its address (here a removed `pair/build`,
/// the new one not listed yet); one attached by its address takes the
/// id the list gives a running terminal there, and keeps the address
/// when only an ended one is listed.
#[tokio::test]
async fn a_terminal_is_attached_again_by_its_own_id_never_by_a_stale_listing() {
    let new = proto::id_address(0xaa);
    let removed = listing(0x0b, proto::TerminalState::Exited { code: Some(0) });
    assert_eq!(attached_again_as(&new, removed.clone()).await, new);
    assert_eq!(attached_again_as("pair/build", removed).await, "pair/build");
    let running = listing(0x07, proto::TerminalState::Running);
    assert_eq!(attached_again_as("pair/build", running).await, proto::id_address(0x07));
}

/// From protocol 22 the daemon names the terminal's id in `Attached`:
/// one attached by its
/// address is attached again by that id, whatever the list says there
/// (here it lags: a removed `pair/build` still listed running, the new
/// one not yet). A daemon of 21 sends no id, and the list's rule holds
/// (its known limit: the stale one).
#[tokio::test]
async fn from_22_a_terminal_is_attached_again_by_the_id_its_daemon_named() {
    let stale = listing(0x0b, proto::TerminalState::Running);
    for (version, want) in [(21, 0x0b), (22, 0xaa), (proto::PROTOCOL_VERSION, 0xaa)] {
        let (client, mut d) = fake::client_listing(version, 1, stale.clone()).await.unwrap();
        let size = Size::new(80, 24);
        let _a =
            fake::attach_named(&client, &mut d, "pair/build", "pair/build", Some(0xaa), size, b"$ ").await.unwrap();
        let mut again = fake::reconnect(&client, version, 1, stale.clone()).await.unwrap();
        let asked = loop {
            if let (0, proto::ClientMsg::Attach { terminal, .. }) = again.next().await {
                break terminal;
            }
        };
        assert_eq!(asked, proto::id_address(want), "a daemon of {version}");
    }
}

fn shown_at(size: (u16, u16)) -> Shown {
    let mut s = Shown::new(size).unwrap();
    s.window = size;
    s
}

/// Hand back, hand over, take and "Not now" go as each version takes
/// them: from 20 the daemon hands back; to 19 and 17 `^] r` only stops
/// driving; to 17, which knows no asks, nobody is shown asking.
#[tokio::test]
async fn each_key_asks_a_daemon_of_its_version_what_it_can_do() {
    for version in every_version() {
        let (_client, mut d, mut a) = attached(version).await;
        let mut status = Status::new("pair".into(), None);
        d.send(CHANNEL, &presence(1, &[2])).await;
        mark(&mut d, b"m").await;
        hear_until(&mut a, b"m", |e| {
            status.hear(e);
        })
        .await;
        let line = status.line(&shown_at((80, 24)));
        match version {
            17 => assert_eq!(line, "yori pair · you drive · with kai, mia · ^] ? keys", "17 sends no asks"),
            _ => assert_eq!(line, "yori pair · you drive · with kai, mia · kai asks to drive: ^] y · ^] ? keys"),
        }
        assert_eq!(act(&status, &a, Action::Release), None);
        let released = d.next_on(CHANNEL).await;
        match version {
            v if v >= proto::TELLS_SINCE => {
                assert!(matches!(released, proto::ClientMsg::HandBack { .. }), "{version}: {released:?}")
            }
            _ => assert!(matches!(released, proto::ClientMsg::ReleaseControl { .. }), "{version}: {released:?}"),
        }
        if version == 17 {
            assert_eq!(act(&status, &a, Action::HandOver).as_deref(), Some("nobody asks to drive this"));
            continue;
        }
        assert_eq!(act(&status, &a, Action::HandOver), None);
        assert!(matches!(d.next_on(CHANNEL).await, proto::ClientMsg::GiveControl { to: 2, .. }));
        assert_eq!(act(&status, &a, Action::NotNow), None);
        assert!(matches!(d.next_on(CHANNEL).await, proto::ClientMsg::TurnDown { by: 2, .. }));
        // Watching now, Kai driving: `^] t` takes (an owner), or cancels
        // while asking.
        d.send(CHANNEL, &presence(2, &[1])).await;
        mark(&mut d, b"n").await;
        hear_until(&mut a, b"n", |e| {
            status.hear(e);
        })
        .await;
        assert_eq!(act(&status, &a, Action::HandOver).as_deref(), Some("you don't drive this"));
        assert_eq!(act(&status, &a, Action::Take), None);
        assert!(matches!(d.next_on(CHANNEL).await, proto::ClientMsg::CancelAsk { .. }));
    }
}
