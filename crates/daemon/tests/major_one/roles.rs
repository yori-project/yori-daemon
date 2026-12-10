//! Members in major 1: refused what legacy refuses them, in the same
//! words, and told of a change major 1 doesn't carry yet as one to read
//! again, as an owner is.

use super::*;
use yori_proto::{Arrange, Change, Part, SessionInfo, Tab};

/// The session `api`, made by this machine's owner in legacy in the
/// home's folder `api`, with `cat` in `api/1` and `api/2`: the owner's
/// connection, and the session.
async fn api_with_two(home: &Scratch, daemon: &Arc<Daemon>) -> (Legacy, SessionInfo) {
    let folder = home.0.join("api");
    std::fs::create_dir(&folder).unwrap();
    let mut alice = Legacy::owner(daemon).await;
    let created = alice.ask(|id| cat(id, folder.to_str())).await;
    assert!(matches!(created, ServerMsg::Created { .. }), "{created:?}");
    let start = |id| ClientMsg::Start {
        id,
        session: "api".into(),
        name: None,
        command: Some(vec!["cat".into()]),
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let started = alice.ask(start).await;
    assert!(matches!(started, ServerMsg::Created { .. }), "{started:?}");
    let listed = alice.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    let ServerMsg::Snapshot { mut sessions, .. } = listed else { panic!("{listed:?}") };
    (alice, sessions.remove(0))
}

/// `Create` of a session running `cat` in `cwd`, so named after it.
fn cat(id: u64, cwd: Option<&str>) -> ClientMsg {
    ClientMsg::Create {
        id,
        name: None,
        command: Some(vec!["cat".into()]),
        cwd: cwd.map(Into::into),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    }
}

/// The error each major answers a member with `role` in `session` for
/// `msg`: legacy's first, then major 1's.
pub(super) async fn refused_in_each(
    daemon: &Arc<Daemon>,
    session: u64,
    role: Role,
    msg: fn(u64) -> ClientMsg,
) -> [String; 2] {
    let mut legacy = Legacy::granted(daemon, Grant::sessions([(session, role)])).await;
    let mut one = One::let_in(daemon, LetIn::Granted(Grant::sessions([(session, role)])), 1 << 20).await;
    [legacy.ask(msg).await, one.ask(msg).await].map(|answer| match answer {
        ServerMsg::Error { message, .. } => message,
        other => panic!("not refused: {other:?}"),
    })
}

/// A member's role, a request it sends and words its refusal holds.
type Refusal = (Role, fn(u64) -> ClientMsg, &'static str);

#[tokio::test]
async fn a_member_is_refused_in_major_1_what_legacy_refuses_it_in_the_same_words() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_alice, api) = api_with_two(&home, &daemon).await;
    let refusals: [Refusal; 5] = [
        (Role::Editor, |id| ClientMsg::Status { id }, "only an owner of this machine can see its status"),
        (Role::Viewer, |id| ClientMsg::Status { id }, "only an owner of this machine can see its status"),
        (Role::Editor, |id| cat(id, None), "only an owner can start new sessions"),
        (Role::Editor, |id| ClientMsg::Kill { id, terminal: "api/1".into() }, "editors can end only the terminals"),
        (Role::Viewer, |id| ClientMsg::Kill { id, terminal: "api/1".into() }, "viewers can't end terminals"),
    ];
    for (role, msg, words) in refusals {
        let [legacy, one] = refused_in_each(&daemon, api.id, role, msg).await;
        assert!(one.contains(words), "{role:?}: {one}");
        assert_eq!(one, legacy, "{role:?}");
    }
}

#[tokio::test]
async fn a_viewers_keys_go_nowhere_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_alice, api) = api_with_two(&home, &daemon).await;
    let mut vera = One::member(&daemon, api.id, Role::Viewer).await;
    vera.send(0, &ClientMsg::Attach { id: 0, terminal: "api/1".into(), cols: 80, rows: 24 }).await;
    let channel = loop {
        if let (channel, ServerMsg::Attached { .. }) = vera.told().await {
            break channel;
        }
    };
    vera.send(channel, &ClientMsg::Input(b"from-vera\r".to_vec().into())).await;
    let nowhere = |m: &ServerMsg| matches!(m, ServerMsg::Notice(proto::Notice::KeysGoNowhere { .. }));
    vera.until_on(channel, nowhere).await;
}

#[tokio::test]
async fn an_owner_reads_a_terminal_taken_private_as_a_change_to_read_again_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (mut alice, api) = api_with_two(&home, &daemon).await;
    let _bob = One::member(&daemon, api.id, Role::Editor).await;
    let mut kai = One::owner(&daemon).await;
    let listed = kai.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(matches!(listed, ServerMsg::Snapshot { .. }), "{listed:?}");
    // An owner's events in legacy, to tell the move's seq by.
    let mut watching = Legacy::owner(&daemon).await;
    let watched = watching.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(matches!(watched, ServerMsg::Snapshot { .. }), "{watched:?}");

    let moved = alice.ask(|id| ClientMsg::MovePrivate { id, terminal: "api/1".into() }).await;
    assert!(matches!(moved, ServerMsg::MovedPrivate { .. }), "{moved:?}");
    let taken = until_event(&mut watching, |c| matches!(c, Change::TakenPrivate { .. })).await;
    assert_eq!(until_change_unread(&mut kai).await, taken, "the change major 1 doesn't carry, by its seq");
}

#[tokio::test]
async fn a_member_reads_a_structure_change_as_a_change_to_read_again_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (mut alice, api) = api_with_two(&home, &daemon).await;
    let mut bob = One::member(&daemon, api.id, Role::Editor).await;
    let listed = bob.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(matches!(listed, ServerMsg::Snapshot { .. }), "{listed:?}");
    // Bob's events in legacy, to tell the structure change's seq by.
    let mut legacy_bob = Legacy::granted(&daemon, Grant::sessions([(api.id, Role::Editor)])).await;
    let watched = legacy_bob.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(matches!(watched, ServerMsg::Snapshot { .. }), "{watched:?}");

    let tabs = vec![Tab { id: 10, parts: vec![Part::Pane { id: 11, terminal: api.terminals[0].id }] }];
    let session = api.name.clone();
    let arranged = alice.ask(|id| ClientMsg::Arrange { id, session, edit: Arrange::Begin { tabs } }).await;
    assert!(matches!(arranged, ServerMsg::Done { .. }), "{arranged:?}");
    let structure = until_event(&mut legacy_bob, |c| matches!(c, Change::Structure { .. })).await;
    assert_eq!(until_change_unread(&mut bob).await, structure, "the change major 1 doesn't carry, by its seq");
}

/// The seq of the next event on `legacy`'s subscription whose change is
/// `wanted`.
async fn until_event(legacy: &mut Legacy, wanted: fn(&Change) -> bool) -> u64 {
    loop {
        if let (0, ServerMsg::Event { seq, change }) = legacy.next().await
            && wanted(&change)
        {
            return seq;
        }
    }
}

/// The seq of the next event `one` can't read the change of, what came
/// before it passed over.
async fn until_change_unread(one: &mut One) -> u64 {
    loop {
        if let Told::ChangeUnread { seq, .. } = one.next_told().await {
            return seq;
        }
    }
}
