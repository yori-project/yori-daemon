//! The state files across restarts when a later release of the file major
//! wrote them: what this release can't understand is never taken over,
//! acted on or lost, and a file it is done with leaves nothing behind. And
//! what each terminal's record says of its holder. The later release's
//! bytes are made by hand, at field numbers this release doesn't have.

use super::*;
use support::later_sessions::{LATER_FIELD, LATER_STARTER, bytes, file_of, later_sessions, number};

/// What the later release's parts hold, to find them in a file.
const LATER_IMAGE: &str = "a later release's image";
const LATER_NOTE: &str = "a later release's note";

fn holds_text(path: &Path, text: &str) -> bool {
    std::fs::read(path).unwrap().windows(text.len()).any(|w| w == text.as_bytes())
}

/// A later release's restart file whose one screen, of `terminal` of
/// holder `instance`, is saved as a kind of image this release doesn't
/// know: kept whole, never shown. With `unreachable`, also the screen of
/// terminal 1 of holder 77, on that holder's socket, and a note of the
/// later release's in a field of the file's own.
fn later_restart(instance: u64, terminal: u64, unreachable: Option<&str>) -> Vec<u8> {
    let image = bytes(LATER_FIELD, LATER_IMAGE.as_bytes());
    let screen = [number(1, terminal), bytes(7, &image)].concat();
    let holder = [number(1, instance), bytes(2, &screen)].concat();
    let mut body = [bytes(2, &[]), bytes(3, &holder)].concat();
    if let Some(socket) = unreachable {
        let redraw = bytes(2, b"building");
        let parts = [number(1, 1), bytes(3, b"far/1"), number(4, 80), number(5, 24), bytes(7, &redraw)];
        let screen = [parts.concat(), bytes(10, socket.as_bytes()), bytes(11, &[])].concat();
        body.extend(bytes(3, &[number(1, 77), bytes(2, &screen)].concat()));
        body.extend(bytes(LATER_FIELD, LATER_NOTE.as_bytes()));
    }
    file_of(body)
}

/// A holder that listens but can't be reached, on `socket` in `home`:
/// its socket lets nobody connect.
fn unreachable_holder(home: &Path, socket: &str) -> std::os::unix::net::UnixListener {
    use std::os::unix::fs::PermissionsExt as _;
    let path = home.join("holders").join(socket);
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    listener
}

/// The id of a later release's terminal in the files made by hand.
const LATER_TERMINAL: u64 = 7;

/// A later release's sessions file: session `session` called `name`, with
/// [`LATER_TERMINAL`], whose starter is of a kind this release doesn't
/// know (kept whole, never brought back), and `helper`, a terminal of
/// this release's started as its helper, not to outlive it.
fn helper_of_a_later_terminal(session: u64, name: &str, helper: u64) -> Vec<u8> {
    let starter = bytes(LATER_FIELD, LATER_STARTER.as_bytes());
    let parent = [number(1, LATER_TERMINAL), number(2, 1), bytes(4, b"cat"), bytes(9, &starter)].concat();
    let this_machine = bytes(1, &[]);
    let child =
        [number(1, helper), number(2, 2), bytes(4, b"cat"), bytes(9, &this_machine), number(11, LATER_TERMINAL)];
    let record = [number(1, session), bytes(2, name.as_bytes()), bytes(3, &parent), bytes(3, &child.concat())].concat();
    file_of(bytes(2, &record))
}

#[tokio::test]
async fn a_later_releases_restart_file_taken_over_leaves_nothing_behind_for_the_next_handover() {
    let home = Scratch::new();
    let first = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&first).await;
    alice.create("pair", &["cat"]).await;
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    let saved = state::load_restart(&home.0).unwrap().value().unwrap();
    let (instance, terminal) = (saved.screens[0].instance, saved.screens[0].terminal);
    std::fs::write(state::restart_file(&home.0), later_restart(instance, terminal, None)).unwrap();

    // Its terminal is taken over, screen and all, so the file is done with.
    let second = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&second).await;
    assert_eq!(listed(&mut bob).await.len(), 1, "the terminal came back");
    assert!(!state::restart_file(&home.0).exists(), "the file taken over is removed");
    // The next hand-over saves that same terminal's screen: a new file,
    // nothing of the later release's carried into it.
    let answer = bob.hand_over(build("cccccccccccc"), false, false).await;
    assert!(matches!(answer, ServerMsg::HandoverOk { .. }), "{answer:?}");
    assert!(!holds_text(&state::restart_file(&home.0), LATER_IMAGE), "the later release's screen is gone");

    let third = daemon(&home.0, build("cccccccccccc")).await;
    Client::connect(&third).await.end("pair").await;
}

#[tokio::test]
async fn a_handover_writes_a_new_restart_file_while_one_a_later_release_wrote_is_still_kept() {
    let home = Scratch::new();
    let first = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&first).await;
    alice.create("pair", &["cat"]).await;
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    let saved = state::load_restart(&home.0).unwrap().value().unwrap();
    let (instance, terminal) = (saved.screens[0].instance, saved.screens[0].terminal);
    let restart = later_restart(instance, terminal, Some("4242.sock"));
    std::fs::write(state::restart_file(&home.0), restart).unwrap();
    let _far = unreachable_holder(&home.0, "4242.sock");

    // An unreachable terminal's screen keeps the file, and with it the
    // later release's note; the screen of the terminal taken over goes.
    let second = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&second).await;
    assert_eq!(listed(&mut bob).await.len(), 2, "both terminals listed");
    let file = state::restart_file(&home.0);
    assert!(holds_text(&file, LATER_NOTE) && !holds_text(&file, LATER_IMAGE), "kept as the file is");
    // A hand-over describes the terminals running now: a new file.
    let answer = bob.hand_over(build("cccccccccccc"), false, false).await;
    assert!(matches!(answer, ServerMsg::HandoverOk { .. }), "{answer:?}");
    assert!(!holds_text(&state::restart_file(&home.0), LATER_NOTE), "nothing of the file read is carried");

    let third = daemon(&home.0, build("cccccccccccc")).await;
    Client::connect(&third).await.end("pair").await;
}

#[tokio::test]
async fn a_terminal_whose_entry_a_later_release_wrote_is_left_in_its_holder_and_its_entry_kept() {
    let home = Scratch::new();
    let first = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&first).await;
    alice.create("pair", &["cat"]).await;
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    let sessions = state::load_sessions(&home.0).unwrap().value().unwrap();
    let (session, entry) = (sessions.sessions[0].id, sessions.sessions[0].terminals[0].id);
    std::fs::write(state::sessions_file(&home.0), later_sessions(session, "pair", entry, false)).unwrap();
    let (records, _) = state::load_terminals(&home.0).unwrap().value().unwrap();

    let (second, said) = daemon_logging(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&second).await;
    let ids: Vec<u64> = kept(&mut bob).await.into_iter().flat_map(|s| s.2).map(|t| t.0).collect();
    assert!(!ids.contains(&entry), "never adopted: {ids:?}");
    assert!(said.lock().unwrap().iter().any(|line| line.contains("later release's")), "said in the log");
    // A change of the sessions is written, the entry kept as it was read.
    bob.create("other", &["cat"]).await;
    eventually(WAIT, async || {
        let names: Vec<String> =
            state::load_sessions(&home.0).unwrap().value().unwrap().sessions.into_iter().map(|s| s.name).collect();
        holds(names.contains(&"other".to_string()))
    })
    .await
    .expect("the change was never written");
    assert!(holds_text(&state::sessions_file(&home.0), LATER_STARTER), "the later release's entry is kept");
    // Its holder, and its record, are left for a release that understands it.
    let (now, _) = state::load_terminals(&home.0).unwrap().value().unwrap();
    assert!(now.records.iter().any(|r| r.token == records.records[0].token), "its record is kept");
    bob.end("other").await;
}

#[tokio::test]
async fn the_last_screen_of_an_entry_a_later_release_wrote_is_kept() {
    let home = Scratch::new();
    state::make_dir(&home.0).unwrap();
    let (theirs, nobodys) = (0x33, 0x44);
    for id in [theirs, nobodys] {
        state::save_screen(&home.0, id, b"last screen").unwrap();
    }
    std::fs::write(state::sessions_file(&home.0), later_sessions(42, "api", theirs, true)).unwrap();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    Client::connect(&d).await.status().await;
    let screen = |id: u64| state::screens_dir(&home.0).join(format!("{id:016x}.screen"));
    assert!(screen(theirs).exists(), "the later release's terminal's screen is kept");
    assert!(!screen(nobodys).exists(), "one no entry names is removed");
}

#[tokio::test]
async fn each_terminals_record_says_the_protocol_major_its_holder_speaks() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("pair", &["cat"]).await;
    let (records, _) = state::load_terminals(&home.0).unwrap().value().unwrap();
    // A holder this build starts speaks major 1.
    assert_eq!(records.records.iter().map(|r| r.holder_major).collect::<Vec<_>>(), [1]);
    alice.end("pair").await;
}

/// A trust store giving a member a role in session `session`.
fn member_of(home: &Path, session: u64) -> yori_net::PublicKey {
    let kai = yori_net::DeviceKey::generate().unwrap().public();
    let mut trust = yori_net::trust::Trust::default();
    trust.give(kai, "kai", session, yori_net::trust::TrustRole::Editor, None, 1).unwrap();
    yori_net::trust::save(home, &trust).unwrap();
    kai
}

/// Whether the trust store in `home` still gives `key` a role in `session`.
fn still_member_of(home: &Path, key: &yori_net::PublicKey, session: u64) -> bool {
    let yori_net::trust::TrustLoad::Read(trust) = yori_net::trust::load(home) else {
        panic!("the store can't be read")
    };
    trust.member(key).is_some_and(|member| member.sessions.iter().any(|given| given.session == session))
}

#[tokio::test]
async fn a_session_kept_for_a_later_releases_terminals_keeps_its_members() {
    let home = Scratch::new();
    state::make_dir(&home.0).unwrap();
    let kai = member_of(&home.0, 42);
    std::fs::write(state::sessions_file(&home.0), later_sessions(42, "api", 0x33, true)).unwrap();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    Client::connect(&d).await.status().await;
    assert!(still_member_of(&home.0, &kai, 42), "the session is there, though this release holds none of it");
}

#[tokio::test]
async fn while_the_sessions_cant_be_read_no_session_is_taken_for_gone() {
    let home = Scratch::new();
    state::make_dir(&home.0).unwrap();
    let kai = member_of(&home.0, 42);
    let newer = [(state::FILE_MAJOR + 1).to_be_bytes().to_vec(), b"a later file major".to_vec()].concat();
    std::fs::write(state::sessions_file(&home.0), newer).unwrap();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    Client::connect(&d).await.status().await;
    assert!(still_member_of(&home.0, &kai, 42), "nobody's role is taken away for it");
}

/// The ids of the sessions whose history says they ended, as `d` lists
/// them.
async fn ended_sessions(d: &Arc<Daemon>) -> Vec<u64> {
    let mut alice = Client::connect(d).await;
    alice.send(ClientMsg::SessionsEnded { id: 0 }).await;
    match alice.reply().await {
        ServerMsg::SessionsEnded { sessions, .. } => sessions.into_iter().map(|s| s.id).collect(),
        other => panic!("expected SessionsEnded, got {other:?}"),
    }
}

/// A daemon in `home` with the session `pair`, none of whose terminals
/// runs, handed over: its id, and its one terminal's.
async fn ended_and_handed_over(home: &Path) -> (u64, u64) {
    let first = daemon(home, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&first).await;
    alice.create("pair", &["cat"]).await;
    let session = first.session_id("pair").unwrap();
    alice.end("pair").await;
    support::later_sessions::until_ended_on_disk(home, session, WAIT).await;
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    let sessions = state::load_sessions(home).unwrap().value().unwrap();
    (session, sessions.sessions[0].terminals[0].id)
}

#[tokio::test]
async fn while_the_sessions_cant_be_read_no_sessions_history_says_it_ended() {
    let home = Scratch::new();
    let (session, _) = ended_and_handed_over(&home.0).await;
    let readable = support::later_sessions::needing_a_later_feature(&home.0);

    let earlier = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    assert_eq!(earlier.session_id("pair"), None, "the session came back without its file");
    assert_eq!(ended_sessions(&earlier).await, Vec::<u64>::new(), "its history says it ended");
    earlier.stop_writing();

    // The release that reads the file has the session, its history going on.
    std::fs::write(state::sessions_file(&home.0), readable).unwrap();
    let later = daemon(&home.0, build("cccccccccccc")).await;
    assert_eq!(later.session_id("pair"), Some(session));
    assert_eq!(ended_sessions(&later).await, Vec::<u64>::new(), "its history says it ended");
}

#[tokio::test]
async fn a_session_kept_for_a_later_releases_terminals_keeps_its_history_going() {
    let home = Scratch::new();
    let (session, entry) = ended_and_handed_over(&home.0).await;
    std::fs::write(state::sessions_file(&home.0), later_sessions(session, "pair", entry, true)).unwrap();

    let d = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    assert_eq!(d.session_id("pair"), None, "this release holds none of it");
    assert_eq!(ended_sessions(&d).await, Vec::<u64>::new(), "its history says it ended");
}

#[tokio::test]
async fn a_helper_of_a_later_releases_terminal_kept_whole_runs_on() {
    let home = Scratch::new();
    let first = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&first).await;
    alice.create("pair", &["cat"]).await;
    let session = first.session_id("pair").unwrap();
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    let helper = state::load_sessions(&home.0).unwrap().value().unwrap().sessions[0].terminals[0].id;
    std::fs::write(state::sessions_file(&home.0), helper_of_a_later_terminal(session, "pair", helper)).unwrap();

    // Its parent isn't this release's to run, and hasn't ended: it runs on.
    let second = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&second).await;
    let address = proto::id_address(helper);
    bob.attach(&address).await;
    bob.send(ClientMsg::Input(b"still-here\r".to_vec().into())).await;
    bob.until_screen_shows("still-here").await;
    bob.end(&address).await;
}
