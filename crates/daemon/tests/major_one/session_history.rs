//! Each session's history in major 1: read by an Owner of the machine,
//! on its socket and as a trusted device, the same entries legacy reads;
//! each new one told to an Owner's subscription as it is recorded, never
//! to a member's; a session removed listed with its history kept; and a
//! member refused in legacy's words.

use super::roles::{Refusal, api_with_two, refused_in_each};
use super::*;
use yori_proto::{Change, Happened, HistoryEntry, MAX_HISTORY_PAGE, TerminalState};

/// The newest page of `session`'s history, as `msg` asks for it.
fn page_of(session: &str) -> impl FnOnce(u64) -> ClientMsg {
    let session = session.to_string();
    move |id| ClientMsg::SessionHistory { id, session, before: None, limit: MAX_HISTORY_PAGE }
}

/// The entries of `answer`, a page of a history.
fn entries(answer: ServerMsg) -> Vec<HistoryEntry> {
    match answer {
        ServerMsg::SessionHistory { entries, more: false, .. } => entries,
        other => panic!("not a whole history: {other:?}"),
    }
}

/// Subscribed to every session it may see.
async fn subscribed(one: &mut One) {
    let listed = one.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(matches!(listed, ServerMsg::Snapshot { .. }), "{listed:?}");
}

/// The next new entry `one`'s subscription is told that `wanted` holds of,
/// what came before it passed over: its session and the entry.
async fn until_added(one: &mut One, wanted: impl Fn(&Happened) -> bool) -> (u64, HistoryEntry) {
    loop {
        if let (0, ServerMsg::HistoryAdded { session, entry }) = one.told().await
            && wanted(&entry.what)
        {
            return (session, entry);
        }
    }
}

fn ended(terminal: u64) -> impl Fn(&Happened) -> bool {
    move |what| matches!(what, Happened::TerminalEnded { terminal: t, .. } if *t == terminal)
}

/// Until `one`'s subscription lists `terminal` as exited, as a `Remove`
/// asks it to be.
async fn until_exited(one: &mut One, terminal: u64) {
    loop {
        if let (0, ServerMsg::Event { change: Change::Terminal { terminal: t, .. }, .. }) = one.told().await
            && t.id == terminal
            && matches!(t.state, TerminalState::Exited { .. })
        {
            return;
        }
    }
}

#[tokio::test]
async fn an_owner_reads_a_history_in_major_1_and_is_told_each_new_entry() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (mut alice, api) = api_with_two(&home, &daemon).await;
    let mut kai = One::owner(&daemon).await;
    subscribed(&mut kai).await;
    // Members, of every role: a session's own Owner among them, who owns
    // not the machine.
    let mut members = Vec::new();
    for role in [Role::Owner, Role::Editor, Role::Viewer] {
        let mut member = One::member(&daemon, api.id, role).await;
        subscribed(&mut member).await;
        members.push((role, member));
    }

    // The same entries in either major, oldest first.
    let in_one = entries(kai.ask(page_of("api")).await);
    assert_eq!(in_one, entries(alice.ask(page_of("api")).await));
    let numbers: Vec<u64> = in_one.iter().map(|e| e.number).collect();
    assert_eq!(numbers, (1..=in_one.len() as u64).collect::<Vec<_>>());
    let [first, second] = [0, 1].map(|n| api.terminals[n].id);
    for t in [first, second] {
        let started = |e: &HistoryEntry| matches!(e.what, Happened::TerminalStarted { terminal, .. } if terminal == t);
        assert!(in_one.iter().any(started), "{t}'s start isn't recorded: {in_one:?}");
    }
    // An older page: those before the second.
    let before = kai.ask(|id| ClientMsg::SessionHistory { id, session: "api".into(), before: Some(2), limit: 1 }).await;
    assert_eq!(entries(before), in_one[..1]);

    // Told to the owner as it is recorded; no member, asking after, was
    // told anything of it.
    let done = alice.ask(|id| ClientMsg::Kill { id, terminal: "api/2".into() }).await;
    assert!(matches!(done, ServerMsg::Done { .. }), "{done:?}");
    let (session, entry) = until_added(&mut kai, ended(second)).await;
    assert_eq!(session, api.id);
    assert_eq!(entries(kai.ask(page_of("api")).await).last(), Some(&entry), "the newest entry, as told");
    for (role, member) in &mut members {
        never_told_an_entry(member, *role).await;
    }
}

/// Everything `member` was told up to the answer to a request it asks
/// now holds no new history entry.
async fn never_told_an_entry(member: &mut One, role: Role) {
    member.next += 1;
    let id = member.next;
    member.send(0, &ClientMsg::Status { id }).await;
    loop {
        match member.told().await {
            (_, ServerMsg::HistoryAdded { .. }) => panic!("a member, {role:?} of the session, was told a new entry"),
            (0, msg) if msg.id() == Some(id) => return,
            _ => {}
        }
    }
}

#[tokio::test]
async fn a_trusted_device_reads_a_history_in_major_1_as_an_owner_does() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (mut alice, _api) = api_with_two(&home, &daemon).await;
    let laptop = DeviceKey::generate().unwrap();
    let trusted =
        alice.ask(|id| ClientMsg::TrustAdd { id, key: *laptop.public().as_bytes(), name: "laptop".into() }).await;
    assert!(matches!(trusted, ServerMsg::Trusted { .. }), "{trusted:?}");
    let mut far = One::let_in(&daemon, LetIn::Admitted(daemon.admit(&laptop.public()).unwrap()), 1 << 20).await;
    let read = entries(far.ask(page_of("api")).await);
    assert_eq!(read, entries(alice.ask(page_of("api")).await));
    let listed = far.ask(|id| ClientMsg::SessionsEnded { id }).await;
    assert!(matches!(&listed, ServerMsg::SessionsEnded { sessions, .. } if sessions.is_empty()), "{listed:?}");
}

#[tokio::test]
async fn a_session_removed_is_listed_in_major_1_with_its_history_kept() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (mut alice, api) = api_with_two(&home, &daemon).await;
    let mut kai = One::owner(&daemon).await;
    subscribed(&mut kai).await;
    for (address, terminal) in [("api/1", api.terminals[0].id), ("api/2", api.terminals[1].id)] {
        let done = kai.ask(|id| ClientMsg::Kill { id, terminal: address.into() }).await;
        assert!(matches!(done, ServerMsg::Done { .. }), "{done:?}");
        until_exited(&mut kai, terminal).await;
    }
    // Told of its end too, though it is listed no more: perhaps before
    // the last `Remove` is answered.
    let removed = kai.ask(|id| ClientMsg::Remove { id, terminal: "api/1".into() }).await;
    assert!(matches!(removed, ServerMsg::Done { .. }), "{removed:?}");
    kai.next += 1;
    let id = kai.next;
    kai.send(0, &ClientMsg::Remove { id, terminal: "api/2".into() }).await;
    let (mut answered, mut told) = (false, None);
    while !answered || told.is_none() {
        match kai.told().await {
            (0, ServerMsg::Done { id: done }) if done == id => answered = true,
            (0, ServerMsg::HistoryAdded { session, entry }) if entry.what == Happened::SessionEnded => {
                told = Some(session);
            }
            (0, msg) => assert_ne!(msg.id(), Some(id), "{msg:?}"),
            _ => {}
        }
    }
    assert_eq!(told, Some(api.id));
    let ServerMsg::SessionsEnded { sessions, .. } = kai.ask(|id| ClientMsg::SessionsEnded { id }).await else {
        panic!("not the sessions ended")
    };
    let [gone] = sessions.as_slice() else { panic!("{sessions:?}") };
    let by_id = entries(kai.ask(page_of(&yori_proto::id_address(api.id))).await);
    assert_eq!((gone.id, gone.name.as_str(), gone.entries), (api.id, "api", by_id.len() as u64));
    assert_eq!(by_id.last().map(|e| &e.what), Some(&Happened::SessionEnded));
    assert_eq!(
        without_enders(by_id),
        entries(alice.ask(page_of(&yori_proto::id_address(api.id))).await),
        "as legacy reads it"
    );
}

/// `entries` as legacy carries them: who ended a terminal isn't said there.
fn without_enders(mut entries: Vec<HistoryEntry>) -> Vec<HistoryEntry> {
    for entry in &mut entries {
        if let Happened::TerminalEnded { by, .. } = &mut entry.what {
            *by = None;
        }
    }
    entries
}

#[tokio::test]
async fn a_member_of_any_role_is_refused_a_history_in_major_1_in_legacys_words() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_alice, api) = api_with_two(&home, &daemon).await;
    let refusals: [Refusal; 6] = [
        (Role::Owner, |id| page_of("api")(id), "no session called \"api\""),
        (Role::Editor, |id| page_of("api")(id), "no session called \"api\""),
        (Role::Viewer, |id| page_of("api")(id), "no session called \"api\""),
        (Role::Owner, |id| ClientMsg::SessionsEnded { id }, "only an owner of this machine can see the histories"),
        (Role::Editor, |id| ClientMsg::SessionsEnded { id }, "only an owner of this machine can see the histories"),
        (Role::Viewer, |id| ClientMsg::SessionsEnded { id }, "only an owner of this machine can see the histories"),
    ];
    for (role, msg, words) in refusals {
        let [legacy, one] = refused_in_each(&daemon, api.id, role, msg).await;
        assert!(one.contains(words), "{role:?}: {one}");
        assert_eq!(one, legacy, "{role:?}");
    }
}
