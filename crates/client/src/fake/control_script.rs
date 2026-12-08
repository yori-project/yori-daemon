//! Who has control, as a daemon the test plays tells it on one terminal, and
//! the playing of it on a daemon of every version. The app's pane and `yori
//! attach` each hear these scripts in their own test and assert the same
//! literal sequences of what they say: the scripts and the playing are here
//! once, so what the two hear can't drift apart.

use super::{CHANNEL, FakeDaemon, proto};
use crate::{Attachment, Client, Event, Size};
use std::time::Duration;

/// Every version a daemon may speak to this build, 17 to its own (no version
/// keeps a client from a daemon), but the numbers no version has: a daemon is
/// never read as speaking one.
pub fn every_version() -> impl Iterator<Item = u32> {
    (17..=proto::PROTOCOL_VERSION).filter(|version| !proto::NO_VERSIONS.contains(version))
}

/// The driver's side: Alice drives, Mia then Kai ask; she hands over to
/// Kai, who hands back; Mia's ask goes unanswered.
pub fn as_the_driver() -> Vec<Vec<proto::ServerMsg>> {
    let by = person(1, "alice");
    vec![
        vec![presence(1, &[3, 2])],
        vec![presence(2, &[3]), moved(Some((1, "alice")), Some((2, "kai")), proto::ControlHow::Handed { by })],
        vec![presence(1, &[3]), moved(Some((2, "kai")), Some((1, "alice")), proto::ControlHow::HandedBack)],
        vec![proto::ServerMsg::AskWithdrawn { by: 3, outcome: proto::AskOutcome::Unanswered }, presence(1, &[])],
    ]
}

/// The asker's side, and control moved every way: Alice, an editor, asks
/// Kai, who turns her down, then doesn't answer; Mia drives and her ask
/// moves to Mia, who hands her control; Kai takes it, then stops; an ask
/// turned down with nobody named or driving, an asker not in the
/// presence, and Alice made a viewer.
pub fn as_the_asker() -> Vec<Vec<proto::ServerMsg>> {
    use proto::{AskOutcome, ControlHow};
    let (alice, kai, mia) = (Some((1, "alice")), Some((2, "kai")), Some((3, "mia")));
    vec![
        vec![presence_of(&ASKING, Some(2), &[1])],
        vec![ask_ended(AskOutcome::TurnedDown { by: Some(person(2, "kai")) })],
        vec![presence_of(&ASKING, Some(2), &[1]), ask_ended(AskOutcome::Unanswered)],
        vec![
            presence_of(&ASKING, Some(3), &[1]),
            moved(kai, mia, ControlHow::Handed { by: person(2, "kai") }),
            ask_ended(AskOutcome::Moved { to: 3 }),
        ],
        vec![presence_of(&ASKING, Some(1), &[]), moved(mia, alice, ControlHow::Handed { by: person(3, "mia") })],
        vec![presence_of(&ASKING, Some(2), &[]), moved(alice, kai, ControlHow::Took)],
        vec![
            presence_of(&ASKING, None, &[]),
            moved(kai, None, ControlHow::Released),
            ask_ended(AskOutcome::TurnedDown { by: None }),
        ],
        vec![presence_of(&ASKING, Some(1), &[]), moved(None, alice, ControlHow::FirstKey)],
        vec![proto::ServerMsg::AskWithdrawn { by: 9, outcome: AskOutcome::Unanswered }],
        vec![
            presence_of(&MADE_VIEWER, None, &[]),
            moved(alice, None, ControlHow::Lowered { by: Some(person(2, "kai")), owner: true }),
        ],
    ]
}

/// `steps` played by a daemon of `version` to an attachment, `each` handed
/// every event it hears: each step sent and heard to its end before the
/// next (an attachment keeps only the latest of who asks while it waits
/// to be read), leaving out what a daemon of that version never sends.
pub async fn play(version: u32, steps: Vec<Vec<proto::ServerMsg>>, mut each: impl FnMut(&Event)) {
    let (_client, mut d, mut a) = attached(version).await;
    for (n, step) in steps.into_iter().enumerate() {
        for msg in step.into_iter().filter(|msg| sent_by(version, msg)) {
            d.send(CHANNEL, &msg).await;
        }
        let end = format!("step {n}").into_bytes();
        mark(&mut d, &end).await;
        hear_until(&mut a, &end, &mut each).await;
    }
}

/// Whether `event` is news of control, which each client puts in words.
pub fn is_control_news(event: &Event) -> bool {
    matches!(event, Event::ControlMoved(_) | Event::AskEnded(_) | Event::AskWithdrawn { .. })
}

/// Attached to `pair/1` on a daemon of `version`, as Alice.
pub async fn attached(version: u32) -> (Client, FakeDaemon, Attachment) {
    let (client, mut d) = super::client(version, 1).await.unwrap();
    let a = super::attach(&client, &mut d, "pair", "pair/1", Size::new(80, 24), b"$ ").await.unwrap();
    (client, d, a)
}

/// Alice an owner, Kai and Mia editors, all watching; `driver` drives,
/// and `asks` ask, in order.
pub fn presence(driver: u64, asks: &[u64]) -> proto::ServerMsg {
    presence_of(&DRIVEN_TO, Some(driver), asks)
}

/// Output `mark` sent on the terminal: [`hear_until`] reads to it.
pub async fn mark(d: &mut FakeDaemon, mark: &[u8]) {
    d.send(CHANNEL, &proto::ServerMsg::Output(bytes::Bytes::copy_from_slice(mark))).await;
}

/// The attachment's events up to the output `mark` (the daemon sends it
/// last), each handed to `each`.
pub async fn hear_until(a: &mut Attachment, mark: &[u8], mut each: impl FnMut(&Event)) {
    let heard = async {
        while let Some(event) = a.next().await {
            each(&event);
            if matches!(&event, Event::Output(b) if &b[..] == mark) {
                return;
            }
        }
        panic!("the attachment ended");
    };
    tokio::time::timeout(HEARD_WITHIN, heard).await.expect("the mark never came");
}

/// How long a step may take to be heard.
const HEARD_WITHIN: Duration = Duration::from_secs(10);

/// Whether a daemon of `version` sends `msg`: news of control came after
/// asks, and asks after 17.
fn sent_by(version: u32, msg: &proto::ServerMsg) -> bool {
    match msg {
        proto::ServerMsg::ControlMoved(_) => version >= proto::TELLS_SINCE,
        proto::ServerMsg::AskEnded { .. } | proto::ServerMsg::AskWithdrawn { .. } => version >= proto::ASKING_SINCE,
        _ => true,
    }
}

/// The people of these scripts: Alice (1, the attachment's person), Kai
/// (2) and Mia (3), each with a role.
type Cast = [(u64, &'static str, proto::Role); 3];

/// Alice an owner, Kai and Mia editors: Alice is driven to.
const DRIVEN_TO: Cast =
    [(1, "alice", proto::Role::Owner), (2, "kai", proto::Role::Editor), (3, "mia", proto::Role::Editor)];

/// Alice an editor, Kai an owner: Alice asks.
const ASKING: Cast =
    [(1, "alice", proto::Role::Editor), (2, "kai", proto::Role::Owner), (3, "mia", proto::Role::Editor)];

/// Alice made a viewer by Kai, an owner.
const MADE_VIEWER: Cast =
    [(1, "alice", proto::Role::Viewer), (2, "kai", proto::Role::Owner), (3, "mia", proto::Role::Editor)];

/// `cast`, all watching; `driver` drives, and `asks` ask, in order.
fn presence_of(cast: &Cast, driver: Option<u64>, asks: &[u64]) -> proto::ServerMsg {
    let members = cast
        .iter()
        .map(|&(id, name, role)| proto::Present {
            id,
            name: name.into(),
            fingerprint: (id != 1).then_some(proto::Fingerprint([id as u8; 8])),
            role,
            watching: true,
            driving: driver == Some(id),
            looking: false,
            asking: asks.contains(&id),
            you: id == 1,
            ask_order: asks.iter().position(|a| *a == id).map(|p| p as u32),
        })
        .collect();
    proto::ServerMsg::Presence(proto::Presence { members, driver, cols: 80, rows: 24 })
}

fn person(id: u64, name: &str) -> proto::Person {
    proto::Person {
        name: name.into(),
        fingerprint: (id != 1).then_some(proto::Fingerprint([id as u8; 8])),
        you: id == 1,
    }
}

fn moved(from: Option<(u64, &str)>, to: Option<(u64, &str)>, how: proto::ControlHow) -> proto::ServerMsg {
    proto::ServerMsg::ControlMoved(proto::ControlMove {
        from: from.map(|(id, name)| person(id, name)),
        to: to.map(|(id, name)| person(id, name)),
        how,
    })
}

fn ask_ended(outcome: proto::AskOutcome) -> proto::ServerMsg {
    proto::ServerMsg::AskEnded { outcome }
}
