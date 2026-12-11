//! A checked end in major 1: refused naming everyone on the terminal as
//! the listing counts them until each is named; decided and sent in one
//! step, so an attach meanwhile waits for it; who ended and removed a
//! terminal, as each viewer is told it; and refused in legacy.

use super::roles::api_with_two;
use super::*;
use yori_proto::{Change, Person, PersonId, Refusal, SessionInfo, TerminalState, Watcher};

/// A connection on this machine's own socket, as its owner, said hello
/// as `name`.
async fn owner_named(daemon: &Arc<Daemon>, name: &str) -> One {
    let hello = m1::Hello { name: name.into(), capabilities: vec![capability::SESSIONS.into()] };
    One::greeted(daemon, LetIn::Granted(Grant::Machine), 1 << 20, hello).await
}

/// A connection over the network with `key`, trusted as `name` with `role`
/// in `session`.
async fn keyed(daemon: &Arc<Daemon>, key: &DeviceKey, name: &str, session: u64, role: Role) -> One {
    daemon.trust_member(&key.public(), name, session, role).await.unwrap();
    One::let_in(daemon, LetIn::Admitted(daemon.admit(&key.public()).unwrap()), 1 << 20).await
}

/// Attach `terminal`: its channel, once attached.
async fn attach(one: &mut One, terminal: &str) -> u16 {
    one.send(0, &ClientMsg::Attach { id: 0, terminal: terminal.into(), cols: 80, rows: 24 }).await;
    loop {
        if let (channel, ServerMsg::Attached { .. }) = one.told().await {
            return channel;
        }
    }
}

/// The sessions as a fresh subscription lists them to `one`.
async fn listing(one: &mut One) -> Vec<SessionInfo> {
    let ServerMsg::Snapshot { sessions, .. } =
        one.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await
    else {
        panic!("not a snapshot")
    };
    sessions
}

/// Everyone on `terminal` but this connection, as its listing counts
/// them: each member's `counted_as`, once, in the listing's order.
fn others_in(sessions: &[SessionInfo], terminal: u64) -> Vec<Watcher> {
    let mut others: Vec<Watcher> = Vec::new();
    let members = sessions.iter().flat_map(|s| &s.members);
    for m in members.filter(|m| m.watching.contains(&terminal) && !m.this_connection) {
        let counted = m.counted_as.clone().expect("every member is counted");
        if !others.iter().any(|o| o.id == counted.id) {
            others.push(counted);
        }
    }
    others
}

async fn end_checked(one: &mut One, terminal: &str, others: &[PersonId]) -> ServerMsg {
    let others = others.to_vec();
    one.ask(|id| ClientMsg::EndChecked { id, terminal: terminal.into(), others }).await
}

fn watched(answer: ServerMsg) -> Vec<Watcher> {
    match answer {
        ServerMsg::Refused { refusal: Refusal::Watched { people }, .. } => people,
        other => panic!("not refused as watched: {other:?}"),
    }
}

/// Who `one`'s listing says ended `terminal`, once it says it exited.
async fn ended_by(one: &mut One, terminal: u64) -> Option<Person> {
    loop {
        let sessions = listing(one).await;
        let listed = sessions.iter().flat_map(|s| &s.terminals).find(|t| t.id == terminal).expect("still listed");
        if let TerminalState::Exited { ended_by, .. } = &listed.state {
            return ended_by.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// This machine's name, as anyone may ask it.
async fn machine_name(one: &mut One) -> String {
    match one.ask(|id| ClientMsg::Key { id, new: false }).await {
        ServerMsg::Key { key, .. } => key.name,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_checked_end_is_refused_naming_everyone_on_it_until_each_is_named() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_legacy, api) = api_with_two(&home, &daemon).await;
    let two = api.terminals[1].id;
    let mut alice = owner_named(&daemon, "alice").await;
    let laptop_key = DeviceKey::generate().unwrap();
    let trusted =
        alice.ask(|id| ClientMsg::TrustAdd { id, key: *laptop_key.public().as_bytes(), name: "laptop".into() }).await;
    assert!(matches!(trusted, ServerMsg::Trusted { .. }), "{trusted:?}");
    let mut laptop = One::let_in(&daemon, LetIn::Admitted(daemon.admit(&laptop_key.public()).unwrap()), 1 << 20).await;
    let (kai_key, sam_key) = (DeviceKey::generate().unwrap(), DeviceKey::generate().unwrap());
    let mut kai = keyed(&daemon, &kai_key, "kai", api.id, Role::Editor).await;
    let mut kai_again = keyed(&daemon, &kai_key, "kai", api.id, Role::Editor).await;
    let mut sam = keyed(&daemon, &sam_key, "sam", api.id, Role::Viewer).await;
    for one in [&mut laptop, &mut kai, &mut kai_again, &mut sam] {
        attach(one, "api/2").await;
    }

    let people = watched(end_checked(&mut alice, "api/2", &[]).await);
    assert_eq!(people, others_in(&listing(&mut alice).await, two), "whom the listing counts, in its order");
    let kai_id = PersonId::Member(yori_net::fingerprint(kai_key.public().as_bytes()));
    let sam_id = PersonId::Member(yori_net::fingerprint(sam_key.public().as_bytes()));
    // In member id order, which is random: each is found by name.
    let ids: Vec<PersonId> = people.iter().map(|w| w.id).collect();
    let mut named: Vec<(&str, PersonId)> = people.iter().map(|w| (w.name.as_str(), w.id)).collect();
    named.sort_by_key(|(name, _)| *name);
    assert!(
        matches!(named[..], [("kai", k), ("laptop", PersonId::Connection(_)), ("sam", s)] if k == kai_id && s == sam_id),
        "her other device by itself; kai once for both his connections: {people:?}"
    );
    let some = watched(end_checked(&mut alice, "api/2", &[kai_id, sam_id]).await);
    assert_eq!(some, people, "naming some, refused naming everyone");
    assert!(matches!(end_checked(&mut alice, "api/2", &ids).await, ServerMsg::Done { .. }));

    // Who ended it, as each is told: alice herself, on this device; her
    // other device, her; a member, this machine's owners by its name.
    let machine = machine_name(&mut kai).await;
    let shown = |name: &str, fingerprint, you, this_device| Person { name: name.into(), fingerprint, you, this_device };
    assert_eq!(ended_by(&mut alice, two).await, Some(shown("alice", None, true, true)));
    assert_eq!(ended_by(&mut laptop, two).await, Some(shown("alice", None, true, false)));
    assert_eq!(ended_by(&mut kai, two).await, Some(shown(&machine, None, false, false)));
}

#[tokio::test]
async fn a_member_names_this_machines_owners_as_one_person_by_its_name() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_legacy, api) = api_with_two(&home, &daemon).await;
    let mut alice = owner_named(&daemon, "alice").await;
    let mut kai = keyed(&daemon, &DeviceKey::generate().unwrap(), "kai", api.id, Role::Editor).await;
    let mut alice_again = owner_named(&daemon, "alice").await;
    // Kai's own terminal, which alice watches from two windows.
    let started = kai
        .ask(|id| ClientMsg::Start {
            id,
            session: "api".into(),
            name: None,
            command: Some(vec!["cat".into()]),
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    let ServerMsg::Created { terminal, .. } = started else { panic!("{started:?}") };
    attach(&mut alice, &terminal).await;
    attach(&mut alice_again, &terminal).await;
    let machine = machine_name(&mut kai).await;
    let people = watched(end_checked(&mut kai, &terminal, &[]).await);
    assert_eq!(people, [Watcher { id: PersonId::Owners, name: machine }]);
    assert!(matches!(end_checked(&mut kai, &terminal, &[PersonId::Owners]).await, ServerMsg::Done { .. }));
    // An end of a terminal kai didn't start is not his to ask.
    let refused = end_checked(&mut kai, "api/1", &[]).await;
    assert!(matches!(refused, ServerMsg::Refused { refusal: Refusal::NotAllowed, .. }), "{refused:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attach_racing_a_checked_end_waits_until_the_end_is_sent() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_legacy, api) = api_with_two(&home, &daemon).await;
    let mut alice = owner_named(&daemon, "alice").await;
    let mut kai = keyed(&daemon, &DeviceKey::generate().unwrap(), "kai", api.id, Role::Editor).await;
    // Checked with nobody on it, then held before it is sent.
    let hold = daemon.pause_before_ending_sent();
    let ending = tokio::spawn(async move { end_checked(&mut alice, "api/2", &[]).await });
    timeout(WAIT, hold.reached.notified()).await.expect("the end never stopped before sending");
    let attaching = tokio::spawn(async move { attach(&mut kai, "api/2").await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!attaching.is_finished(), "attached between the check and the send");
    hold.let_go();
    assert!(matches!(timeout(WAIT, ending).await.unwrap().unwrap(), ServerMsg::Done { .. }));
    timeout(WAIT, attaching).await.expect("never attached once the end was sent").unwrap();
}

/// A newcomer watching the terminal but not yet in its session is never
/// named: the checked end waits for their attach to join, and its asker's
/// subscription is told them as a member watching it before the refusal.
#[tokio::test(flavor = "multi_thread")]
async fn a_checked_end_names_a_newcomer_only_once_the_askers_listing_has_them() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_legacy, api) = api_with_two(&home, &daemon).await;
    let two = api.terminals[1].id;
    let mut alice = owner_named(&daemon, "alice").await;
    listing(&mut alice).await;
    let kai_key = DeviceKey::generate().unwrap();
    let mut kai = keyed(&daemon, &kai_key, "kai", api.id, Role::Editor).await;
    let hold = daemon.pause_before_joining();
    // Kai's connection is handed back, so kai stays on it.
    let attaching = tokio::spawn(async move {
        attach(&mut kai, "api/2").await;
        kai
    });
    timeout(WAIT, hold.reached.notified()).await.expect("the attach never stopped before joining");
    let ending = tokio::spawn(async move {
        alice.send(0, &ClientMsg::EndChecked { id: 9, terminal: "api/2".into(), others: Vec::new() }).await;
        told_until_answered(&mut alice, 9).await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Let go before asserting, so a failure doesn't leave the attach held.
    let decided_early = ending.is_finished();
    hold.let_go();
    assert!(!decided_early, "decided while a watcher wasn't yet a member");
    let (answer, before) = timeout(WAIT, ending).await.unwrap().unwrap();
    let kai_id = PersonId::Member(yori_net::fingerprint(kai_key.public().as_bytes()));
    assert_eq!(watched(answer).iter().map(|w| w.id).collect::<Vec<_>>(), [kai_id]);
    let listed = |c: &Change| matches!(c, Change::Member { member, .. } if member.watching.contains(&two) && member.counted_as.as_ref().is_some_and(|w| w.id == kai_id));
    assert!(before.iter().any(listed), "the refusal came before kai was listed: {before:?}");
    let _kai = timeout(WAIT, attaching).await.unwrap().unwrap();
}

/// What `one` is told on channel 0 until request `id` is answered: the
/// answer, and the changes its subscription was told before it.
async fn told_until_answered(one: &mut One, id: u64) -> (ServerMsg, Vec<Change>) {
    let mut changes = Vec::new();
    loop {
        match one.told().await {
            (0, ServerMsg::Event { change, .. }) => changes.push(change),
            (0, msg) if msg.id() == Some(id) => return (msg, changes),
            _ => {}
        }
    }
}

#[tokio::test]
async fn a_terminal_removed_says_who_removed_it_before_its_session_goes() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_legacy, api) = api_with_two(&home, &daemon).await;
    let mut alice = owner_named(&daemon, "alice").await;
    let mut kai = keyed(&daemon, &DeviceKey::generate().unwrap(), "kai", api.id, Role::Editor).await;
    let machine = machine_name(&mut kai).await;
    listing(&mut kai).await;
    for (terminal, t) in [("api/1", &api.terminals[0]), ("api/2", &api.terminals[1])] {
        assert!(matches!(end_checked(&mut alice, terminal, &[]).await, ServerMsg::Done { .. }));
        ended_by(&mut alice, t.id).await;
        let removed = alice.ask(|id| ClientMsg::Remove { id, terminal: terminal.into() }).await;
        assert!(matches!(removed, ServerMsg::Done { .. }), "{removed:?}");
    }
    // Kai is told each removal, by this machine's owners by its name, and
    // only then that the session went.
    let owners = Some(Person { name: machine, fingerprint: None, you: false, this_device: false });
    let mut told = Vec::new();
    while !matches!(told.last(), Some(Change::SessionRemoved { .. })) {
        if let (0, ServerMsg::Event { change, .. }) = kai.told().await
            && matches!(change, Change::TerminalRemoved { .. } | Change::SessionRemoved { .. })
        {
            told.push(change);
        }
    }
    let (one, two) = (api.terminals[0].id, api.terminals[1].id);
    assert_eq!(
        told,
        [
            Change::TerminalRemoved { session: api.id, terminal: one, by: owners.clone() },
            Change::TerminalRemoved { session: api.id, terminal: two, by: owners },
            Change::SessionRemoved { session: api.id },
        ]
    );
}

#[tokio::test]
async fn a_checked_end_heard_in_legacy_is_refused_and_ends_nothing() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (mut alice, api) = api_with_two(&home, &daemon).await;
    let refused = alice.ask(|id| ClientMsg::EndChecked { id, terminal: "api/2".into(), others: Vec::new() }).await;
    let ServerMsg::Error { message, .. } = refused else { panic!("{refused:?}") };
    assert_eq!(message, "a checked end needs a client of Yori 0.1.4 or later: nothing was ended");
    let listed = alice.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    let ServerMsg::Snapshot { sessions, .. } = listed else { panic!("{listed:?}") };
    let running = sessions.iter().flat_map(|s| &s.terminals).find(|t| t.id == api.terminals[1].id).unwrap();
    assert_eq!(running.state, TerminalState::Running);
}

/// Start `argv` in the session `api`: its address and id.
async fn start_in_api(one: &mut One, argv: &[&str]) -> (String, u64) {
    let command = Some(argv.iter().map(|a| a.to_string()).collect());
    let start = |id| ClientMsg::Start {
        id,
        session: "api".into(),
        name: None,
        command,
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal, .. } = one.ask(start).await else { panic!("not started") };
    let id = id_of(one, &terminal).await;
    (terminal, id)
}

/// The id of the terminal at `address`, as `one`'s listing has it.
async fn id_of(one: &mut One, address: &str) -> u64 {
    let (session, number) = address.split_once('/').expect("an address");
    let sessions = listing(one).await;
    let listed = sessions.iter().find(|s| s.name == session).expect("its session is listed");
    listed.terminals.iter().find(|t| t.number.to_string() == number).expect("it is listed").id
}

#[tokio::test]
async fn the_first_end_sent_names_who_ended_it_and_a_session_ended_whole_names_its_caller() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_legacy, api) = api_with_two(&home, &daemon).await;
    let mut alice = owner_named(&daemon, "alice").await;
    let mut bob = owner_named(&daemon, "bob").await;
    // It ignores the hang-up and the terminate, so it runs on after
    // alice's end while bob's is sent too.
    let (stubborn, id) = start_in_api(&mut alice, &["/bin/sh", "-c", "trap '' HUP TERM; exec cat"]).await;
    assert!(matches!(end_checked(&mut alice, &stubborn, &[]).await, ServerMsg::Done { .. }));
    let again = bob.ask(|id| ClientMsg::Kill { id, terminal: stubborn.clone() }).await;
    assert!(matches!(again, ServerMsg::Done { .. }), "still running, so sent again: {again:?}");
    let by = ended_by(&mut bob, id).await.expect("ended by someone");
    // Both on this machine's own socket: to bob, alice's device is his.
    assert_eq!((by.name.as_str(), by.you, by.this_device), ("alice", true, true), "the first end sent");

    let killed = bob.ask(|id| ClientMsg::KillAll { id, session: "api".into() }).await;
    assert!(matches!(killed, ServerMsg::Done { .. }), "{killed:?}");
    for t in &api.terminals {
        let by = ended_by(&mut bob, t.id).await.expect("ended by someone");
        assert_eq!((by.name.as_str(), by.this_device), ("bob", true));
    }
}

/// Until `one`'s listing has a terminal that `holds`: its id.
async fn until_terminal(one: &mut One, holds: impl Fn(&yori_proto::TerminalInfo) -> bool) -> u64 {
    loop {
        let sessions = listing(one).await;
        if let Some(t) = sessions.iter().flat_map(|s| &s.terminals).find(|t| holds(t)) {
            return t.id;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_helper_ended_with_its_parent_is_ended_by_whoever_ended_the_parent() {
    use crate::orchestrate::{Scratch as Socketed, client_in_terminal, daemon_on_socket};
    let scratch = Socketed::new("hend");
    let daemon = daemon_on_socket(&scratch);
    let mut alice = owner_named(&daemon, "alice").await;
    let folder = scratch.sub("api");
    let command = Some(client_in_terminal(&scratch.socket(), "run:a"));
    let create = |id| ClientMsg::Create {
        id,
        name: None,
        command,
        cwd: folder.to_str().map(Into::into),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal: parent, .. } = alice.ask(create).await else { panic!("not created") };
    let parent_id = id_of(&mut alice, &parent).await;
    let helper = until_terminal(&mut alice, |t| t.parent == Some(parent_id)).await;
    assert!(matches!(end_checked(&mut alice, &parent, &[]).await, ServerMsg::Done { .. }));
    let alice_here = Some(Person { name: "alice".into(), fingerprint: None, you: true, this_device: true });
    assert_eq!(ended_by(&mut alice, parent_id).await, alice_here);
    assert_eq!(ended_by(&mut alice, helper).await, alice_here, "its parent's ender");
}
