//! Holders of each protocol major adopted by a daemon that starts: one of
//! this build (major 1), reached by the major file beside its socket, or
//! by its terminal's record once that file is gone, and one of legacy at
//! revision 9 and older, which writes no such file. Each is driven after:
//! input, output, a resize and its program's exit. And the major files of
//! holders that are gone, removed, and a holder of major 1 whose list of
//! terminals passes what a daemon gathers, refused and logged.

use super::*;
use tokio::sync::mpsc::UnboundedReceiver;
use yori_daemon::holder::major_file;

/// How a daemon starting after another knows a holder of this build's major.
#[derive(Debug, Clone, Copy)]
enum Known {
    /// Its major file is gone: its terminal's record says it.
    Record,
    /// No record survived the crash: the major file beside its socket.
    MajorFile,
    /// No record of its own survived the crash, and its pid was a holder of
    /// legacy's, whose record says legacy: the major file it wrote says
    /// otherwise, and goes first.
    MajorFileOverAnOlderRecord,
}

#[tokio::test]
async fn a_holder_of_major_one_is_adopted_and_driven_after_a_restart() {
    for known in [Known::Record, Known::MajorFile, Known::MajorFileOverAnOlderRecord] {
        let home = Scratch::new();
        let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
        let mut alice = Client::connect(&old).await;
        alice.create("work", &["/bin/sh"]).await;
        crash(&home.0, &mut alice, known).await;

        let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
        let mut bob = Client::connect(&new).await;
        bob.attach("work").await;
        bob.send(ClientMsg::Resize { id: 0, cols: 100, rows: 30 }).await;
        bob.send(ClientMsg::Input(b"echo said-$((6*7)); stty size\r".to_vec().into())).await;
        bob.until_screen_shows("said-42").await;
        bob.until_screen_shows("30 100").await;
        // A record a crash lost is made again from its holder's word, in
        // the background.
        let recorded: &[u32] = match known {
            Known::Record | Known::MajorFile => &[1],
            // The older holder's record is kept, as any is whose holder
            // hasn't answered.
            Known::MajorFileOverAnOlderRecord => &[state::LEGACY_MAJOR, 1],
        };
        eventually(WAIT, async || holds(holder_majors(&home.0) == recorded))
            .await
            .unwrap_or_else(|()| panic!("{known:?}: recorded {:?}", holder_majors(&home.0)));
        let status = bob.status().await;
        let holder = status.holders.iter().find(|h| h.terminals == 1).expect("its holder");
        assert_eq!((holder.generation, holder.revision, holder.problem.as_deref()), (1, 9, None), "{known:?}");
        bob.send(ClientMsg::Input(b"exit 4\r".to_vec().into())).await;
        until_exited(&mut bob, "work", Some(4)).await;
    }
}

/// A crash of the daemon `c` is connected to, leaving only what `known`
/// says to tell its holder's major by.
async fn crash(home: &Path, c: &mut Client, known: Known) {
    match known {
        Known::Record => {
            assert!(matches!(c.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
            std::fs::remove_file(state::restart_file(home)).unwrap();
            std::fs::remove_file(yori_daemon::holder::major_file(&holder_socket(home))).unwrap();
        }
        Known::MajorFile => crash_with_no_records(home, c).await,
        Known::MajorFileOverAnOlderRecord => {
            crash_with_no_records(home, c).await;
            let socket = holder_socket(home).file_name().map(std::path::PathBuf::from);
            let older = state::TerminalRecord {
                socket,
                instance: legacy_holder::INSTANCE,
                terminal: 1,
                name: "gone/1".into(),
                token: yori_daemon::holder::sweep::new_token().unwrap(),
                program_session: None,
                cgroup: None,
                session: None,
                seen: Vec::new(),
                turns: 0,
                conversation: None,
                holder_major: state::LEGACY_MAJOR,
                starter: yori_daemon::RecordedStarter::Unnamed,
                ending_by: None,
            };
            let records = state::Terminals { records: vec![older], ..Default::default() };
            state::save_terminals(home, &records, &mut Default::default()).unwrap();
        }
    }
}

#[tokio::test]
async fn a_holder_of_legacy_is_adopted_and_driven_after_a_restart() {
    for revision in [legacy::REVISION, 5, 1] {
        let home = Scratch::new();
        let mut said = legacy_holder_in(&home.0, revision);

        // Each daemon finds it by having no record and no major file.
        let first = daemon(&home.0, build("aaaaaaaaaaaa")).await;
        let mut alice = Client::connect(&first).await;
        let status = alice.status().await;
        let holder = status.holders.iter().find(|h| h.build == "legacyholder").expect("its holder");
        assert_eq!((holder.generation, holder.revision, holder.problem.as_deref()), (1, revision, None));
        alice.attach("old").await;
        alice.until_screen_shows(legacy_holder::READY.trim()).await;
        assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));

        // The next, after a planned restart, drives it.
        let next = daemon(&home.0, build("bbbbbbbbbbbb")).await;
        let mut bob = Client::connect(&next).await;
        bob.attach("old").await;
        bob.send(ClientMsg::Resize { id: 0, cols: 100, rows: 30 }).await;
        bob.until_screen_shows("resized-100x30").await;
        bob.send(ClientMsg::Input(b"hi\r".to_vec().into())).await;
        bob.until_screen_shows("echo:hi").await;
        bob.end("old").await;
        until_exited(&mut bob, "old", Some(legacy_holder::EXIT_CODE)).await;

        let mut heard = Vec::new();
        while let Ok(msg) = said.try_recv() {
            heard.push(msg);
        }
        assert!(heard.contains(&legacy::ToHolder::Input { id: 1, bytes: b"hi\r".to_vec() }), "{heard:?}");
        assert!(heard.contains(&legacy::ToHolder::Kill { id: 1 }), "{heard:?}");
        // Nothing past its revision: `Nudge` came in revision 2.
        let nudged = heard.iter().any(|m| matches!(m, legacy::ToHolder::Nudge { .. }));
        assert!(revision >= 2 || !nudged, "{heard:?}");
    }
}

/// A holder of legacy at `revision` in `home`, holding `old/1`: what a
/// daemon says to it.
pub(super) fn legacy_holder_in(home: &Path, revision: u32) -> UnboundedReceiver<legacy::ToHolder> {
    std::fs::create_dir_all(home.join("holders")).unwrap();
    let listener = tokio::net::UnixListener::bind(home.join("holders").join("4343.sock")).unwrap();
    let (tx, said) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(legacy_holder::serve(listener, revision, "old/1".into(), tx));
    said
}

#[tokio::test]
async fn a_holder_whose_major_this_daemon_cant_tell_or_doesnt_speak_is_reported_and_left_running() {
    for (written, why) in
        [("7\n", "it speaks protocol major 7; this daemon speaks protocol majors 0 to 1"), ("seven\n", "can't be told")]
    {
        let home = Scratch::new();
        std::fs::create_dir_all(home.0.join("holders")).unwrap();
        let socket = home.0.join("holders").join("4545.sock");
        let _listener = tokio::net::UnixListener::bind(&socket).unwrap();
        std::fs::write(yori_daemon::holder::major_file(&socket), written).unwrap();

        let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
        let mut alice = Client::connect(&d).await;
        let status = alice.status().await;
        let reported = status.holders.iter().find(|h| h.pid == Some(4545)).expect("the holder is reported");
        let problem = reported.problem.as_deref().unwrap_or_default();
        assert!(problem.contains(why), "{problem}");
        assert!(socket.exists(), "its socket is left alone");
    }
}

/// The protocol major each terminal's record says its holder speaks.
fn holder_majors(home: &Path) -> Vec<u32> {
    let (records, _) = state::load_terminals(home).unwrap().value().unwrap();
    let mut majors: Vec<u32> = records.records.iter().map(|r| r.holder_major).collect();
    majors.sort();
    majors
}

/// Until session `session`'s terminal is listed exited with `code`.
async fn until_exited(c: &mut Client, session: &str, code: Option<u32>) {
    let exited = yori_proto::TerminalState::Exited { code, ended_by: None };
    eventually(WAIT, async || {
        let now = listed(c).await;
        if now.iter().any(|(s, _, state, _)| s == session && *state == exited) { Ok(()) } else { Err(now) }
    })
    .await
    .unwrap_or_else(|now| panic!("{session} never exited with {code:?}: {now:?}"));
}

#[tokio::test]
async fn a_starting_daemon_removes_the_major_files_of_holders_that_are_gone_but_not_a_newer_holders() {
    let home = Scratch::new();
    let holders = home.0.join("holders");
    std::fs::create_dir_all(&holders).unwrap();
    // A holder that never listened, or whose socket went.
    let stray = holders.join("5050.major");
    std::fs::write(&stray, "1\n").unwrap();
    // Two dead holders' sockets: one with its own major file, one whose
    // pid a new holder took, which wrote its file and listens next.
    let dead = dead_socket_with_major(&holders.join("5151.sock"), Later::No);
    let reused = dead_socket_with_major(&holders.join("5252.sock"), Later::Yes);

    let _d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    assert!(!stray.exists(), "a major file with no socket");
    assert!(!dead.exists() && !major_file(&dead).exists(), "a dead holder's socket and major file");
    assert!(!reused.exists() && major_file(&reused).exists(), "the new holder's major file stays");
}

/// Whether a major file was written after its socket.
enum Later {
    Yes,
    No,
}

/// A dead holder's socket at `socket`, with a major file beside it written
/// a second before it, or a second after.
fn dead_socket_with_major(socket: &Path, later: Later) -> PathBuf {
    drop(std::os::unix::net::UnixListener::bind(socket).unwrap());
    let made = std::fs::symlink_metadata(socket).unwrap().modified().unwrap();
    let made = match later {
        Later::Yes => made + Duration::from_secs(1),
        Later::No => made - Duration::from_secs(1),
    };
    std::fs::File::create(major_file(socket)).unwrap().set_modified(made).unwrap();
    socket.to_path_buf()
}

#[tokio::test]
async fn a_holder_whose_list_of_terminals_passes_the_bound_is_refused_and_logged() {
    let home = Scratch::new();
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    let socket = home.0.join("holders").join("4747.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    std::fs::write(major_file(&socket), "1\n").unwrap();
    let holder = tokio::spawn(holder_with_too_long_a_list(listener));

    let (d, said) = daemon_logging(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    let status = alice.status().await;
    let reported = status.holders.iter().find(|h| h.build == "bbbbbbbbbbbb").expect("the holder is reported");
    let problem = reported.problem.as_deref().unwrap_or_default();
    assert!(problem.contains("list of terminals is longer than the 16 MiB"), "{problem}");
    assert_eq!(reported.terminals, 0, "none of its list is adopted");
    let said = said.lock().unwrap().join("\n");
    assert!(said.contains("4747.sock isn't answering (its list of terminals is longer"), "{said}");
    holder.abort();
}

/// A holder of major 1 that, to each daemon in turn, says its hello and
/// then pieces of its list, every one saying more follow, until the
/// daemon stops reading.
async fn holder_with_too_long_a_list(listener: tokio::net::UnixListener) {
    use yori_proto::holder::m1::{encode_from_holder, encode_hello_from_holder};
    use yori_proto::holder::settling::{self, Answered};
    let piece = (1..150).map(|id| hp::Held {
        id,
        name: format!("work/{id}"),
        command: "sh".into(),
        pid: 2,
        cols: 80,
        rows: 24,
        start: 0,
        end: 0,
        exited: None,
        started_in: Some("/".repeat(hp::MAX_FOLDER)),
        token: None,
    });
    let frame = encode_from_holder(FromHolder::Terminals { held: piece.collect(), more: true });
    while let Ok((stream, _)) = listener.accept().await {
        let (r, w) = stream.into_split();
        let Ok(Answered::Major { mut rd, mut wr }) = settling::answer(r, w).await else { continue };
        let _ = proto::recv_frame(&mut rd).await;
        let hello = encode_hello_from_holder(&Hello::new("0.1.2", "bbbbbbbbbbbb"));
        let _ = proto::send_frame(&mut wr, hello.into()).await;
        while proto::send_frame(&mut wr, frame.clone().into()).await.is_ok() {}
    }
}
