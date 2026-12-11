//! A session's layout, the pins and the private move in major 1: changed
//! by whom legacy lets change them and told to every subscriber who may
//! see them, refused to the rest in legacy's words, and the pinned items a
//! later release wrote counted as kept unseen.

use super::roles::{Refusal, api_with_two, refused_in_each};
use super::*;
use yori_proto::{Arrange, Change, Part, PinEdit, Pins, SessionInfo, Tab};

/// One edit to the session `api`'s layout, request `id`.
fn arrange(id: u64, edit: Arrange) -> ClientMsg {
    ClientMsg::Arrange { id, session: "api".into(), edit }
}

/// Subscribed to every session it may see: their listings, and the pins
/// if it is sent them.
async fn snapshot(one: &mut One) -> (Vec<SessionInfo>, Option<Pins>) {
    match one.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await {
        ServerMsg::Snapshot { sessions, pins, .. } => (sessions, pins),
        other => panic!("not a snapshot: {other:?}"),
    }
}

/// The next change on `one`'s subscription that `wanted` holds of, what
/// came before it passed over.
async fn until_change(one: &mut One, wanted: fn(&Change) -> bool) -> Change {
    loop {
        if let (0, ServerMsg::Event { change, .. }) = one.told().await
            && wanted(&change)
        {
            return change;
        }
    }
}

fn is_structure(change: &Change) -> bool {
    matches!(change, Change::Structure { .. })
}

#[tokio::test]
async fn an_owner_and_an_editor_change_a_layout_in_major_1_and_its_subscribers_are_told() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_alice, api) = api_with_two(&home, &daemon).await;
    let mut bob = One::member(&daemon, api.id, Role::Editor).await;
    let mut kai = One::owner(&daemon).await;
    // Another owner's subscription, told every change: an edit's own asker
    // is told it before the answer, which `ask` passes over.
    let mut watching = One::owner(&daemon).await;
    snapshot(&mut watching).await;
    snapshot(&mut bob).await;
    let [first, second] = [0, 1].map(|n| api.terminals[n].id);

    let begun = vec![Tab { id: 10, parts: vec![Part::Pane { id: 11, terminal: first }] }];
    let done = kai.ask(|id| arrange(id, Arrange::Begin { tabs: begun.clone() })).await;
    assert!(matches!(done, ServerMsg::Done { .. }), "{done:?}");
    for one in [&mut watching, &mut bob] {
        let Change::Structure { session, structure } = until_change(one, is_structure).await else { unreachable!() };
        assert_eq!((session, &structure.tabs), (api.id, &begun));
    }
    let add = Arrange::AddTab { tab: 20, pane: 21, terminal: second, before: None };
    let done = bob.ask(|id| arrange(id, add)).await;
    assert!(matches!(done, ServerMsg::Done { .. }), "an Editor changes it too: {done:?}");
    let Change::Structure { structure, .. } = until_change(&mut watching, is_structure).await else { unreachable!() };
    assert_eq!(structure.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(), [10, 20]);

    let folder = home.0.join("api").display().to_string();
    let done =
        kai.ask(|id| ClientMsg::EditPins { id, edit: PinEdit::Pin { pin: 1, path: folder, before: None } }).await;
    assert!(matches!(done, ServerMsg::Done { .. }), "{done:?}");
    let pinned = until_change(&mut watching, |c| matches!(c, Change::Pins(_))).await;
    let Change::Pins(pins) = pinned else { unreachable!() };
    assert_eq!((pins.pinned.len(), pins.kept_unseen), (1, 0), "{pins:?}");
    // A fresh snapshot is the one plus its events; a member's has no pins.
    let (sessions, owners_pins) = snapshot(&mut kai).await;
    assert_eq!((&sessions[0].structure, owners_pins), (&structure, Some(pins)));
    let (sessions, members_pins) = snapshot(&mut bob).await;
    assert_eq!((&sessions[0].structure, members_pins), (&structure, None));
}

#[tokio::test]
async fn a_member_is_refused_the_layout_the_pins_and_the_private_move_in_major_1_in_legacys_words() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_alice, api) = api_with_two(&home, &daemon).await;
    let _bob = One::member(&daemon, api.id, Role::Editor).await;
    let refusals: [Refusal; 4] = [
        (Role::Viewer, |id| arrange(id, Arrange::CloseTab { tab: 10 }), "only owners and editors change api's layout"),
        (
            Role::Editor,
            |id| arrange(id, Arrange::Begin { tabs: Vec::new() }),
            "api's tabs come from its owner's device first",
        ),
        (
            Role::Owner,
            |id| ClientMsg::EditPins { id, edit: PinEdit::Unpin { item: 1 } },
            "only an owner of this machine can pin its folders",
        ),
        (
            Role::Editor,
            |id| ClientMsg::MovePrivate { id, terminal: "api/1".into() },
            "only an owner of api can move api/1 to a private session",
        ),
    ];
    for (role, msg, words) in refusals {
        let [legacy, one] = refused_in_each(&daemon, api.id, role, msg).await;
        assert_eq!(one, words, "{role:?}");
        assert_eq!(one, legacy, "{role:?}");
    }
    // A member who owns the session gives it its first tabs.
    let mut olga = One::member(&daemon, api.id, Role::Owner).await;
    let tabs = vec![Tab { id: 10, parts: vec![Part::Pane { id: 11, terminal: api.terminals[0].id }] }];
    let done = olga.ask(|id| arrange(id, Arrange::Begin { tabs })).await;
    assert!(matches!(done, ServerMsg::Done { .. }), "{done:?}");
}

#[tokio::test]
async fn an_owner_moves_a_terminal_private_in_major_1_and_who_may_see_where_is_told_it_was_taken() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (mut alice, api) = api_with_two(&home, &daemon).await;
    // A third terminal, so that each move leaves the session one.
    let third = alice.ask(|id| ClientMsg::Start {
        id,
        session: "api".into(),
        name: None,
        command: Some(vec!["cat".into()]),
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    });
    let ServerMsg::Created { terminal: third, .. } = third.await else { panic!("not started") };
    let mut bob = One::member(&daemon, api.id, Role::Editor).await;
    let mut kai = One::owner(&daemon).await;
    let mut watching = One::owner(&daemon).await;
    snapshot(&mut watching).await;
    snapshot(&mut bob).await;
    let first = api.terminals[0].id;

    let moved = kai.ask(|id| ClientMsg::MovePrivate { id, terminal: "api/1".into() }).await;
    let ServerMsg::MovedPrivate { session: to, .. } = moved else { panic!("not moved: {moved:?}") };
    let taken = until_change(&mut watching, |c| matches!(c, Change::TakenPrivate { .. })).await;
    let Change::TakenPrivate { session, terminal, to: told_to, .. } = taken else { unreachable!() };
    assert_eq!((session, terminal, told_to), (api.id, first, Some(to)));
    // Bob can't see kai's private session: to him it is a terminal removed.
    let gone = until_change(&mut bob, |c| matches!(c, Change::TerminalRemoved { .. } | Change::TakenPrivate { .. }));
    assert_eq!(gone.await, Change::TerminalRemoved { session: api.id, terminal: first, by: None });

    // A member who owns the session moves one too, and is told it went to
    // her own private session.
    let mut carol = One::member(&daemon, api.id, Role::Owner).await;
    snapshot(&mut carol).await;
    let (hers, told_to) = moved_and_told(&mut carol, third).await;
    assert_eq!(told_to, Some(hers));
    // Bob is never told of either private session.
    for private in [to, hers] {
        assert!(!sees_until_a_fresh_snapshot(&mut bob, private).await, "bob told of {private}");
    }
}

/// `terminal` moved private by `one`, asked on an id of its own: the
/// session the answer names, and where the change `TakenPrivate` told
/// `one` it went, whichever comes first.
async fn moved_and_told(one: &mut One, terminal: String) -> (u64, Option<u64>) {
    const ASKED: u64 = 99;
    one.send(0, &ClientMsg::MovePrivate { id: ASKED, terminal }).await;
    let (mut moved, mut told) = (None, None);
    while moved.is_none() || told.is_none() {
        match one.told().await {
            (0, ServerMsg::MovedPrivate { id: ASKED, session, .. }) => moved = Some(session),
            (0, ServerMsg::Event { change: Change::TakenPrivate { to, .. }, .. }) => told = Some(to),
            (0, ServerMsg::Error { id: Some(ASKED), message }) => panic!("not moved: {message}"),
            _ => {}
        }
    }
    (moved.unwrap(), told.unwrap())
}

/// Whether `one`, subscribing again, is told of session `session`: by an
/// event before the fresh snapshot, or in it.
async fn sees_until_a_fresh_snapshot(one: &mut One, session: u64) -> bool {
    const ASKED: u64 = 98;
    one.send(0, &ClientMsg::Subscribe { id: ASKED, session: None, after: None }).await;
    let mut told = false;
    loop {
        match one.told().await {
            (0, ServerMsg::Event { change: Change::SessionAdded(added), .. }) => told |= added.id == session,
            (0, ServerMsg::Snapshot { id: Some(ASKED), sessions, .. }) => {
                return told || sessions.iter().any(|s| s.id == session);
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn the_pinned_items_a_later_release_wrote_are_counted_kept_unseen_in_major_1() {
    use crate::structure::{folder, pinned, text_field};
    let home = Scratch::new();
    yori_daemon::state::make_dir(&home.0).unwrap();
    let later_item = pinned(2, &text_field(20, "a later kind"));
    let mut later = yori_daemon::structure::FORMAT.to_be_bytes().to_vec();
    for part in [folder(1, "/src/api"), later_item, folder(3, "/src/web")] {
        later.extend(part);
    }
    std::fs::write(yori_daemon::structure::file(&home.0), &later).unwrap();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let (_, pins) = snapshot(&mut kai).await;
    let pins = pins.expect("an owner's snapshot has the pins");
    assert_eq!((pins.pinned.len(), pins.kept_unseen), (2, 1), "{pins:?}");
}
