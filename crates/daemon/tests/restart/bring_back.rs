//! Kept terminals coming back as the daemon starts, when their programs
//! are gone without ending by themselves (a reboot, or their holder died).

use super::*;
use crate::orchestrate::client_in_terminal;

/// A kept terminal that can't come back as a fresh shell when the daemon
/// starts (no holder can be started for it) is listed `lost (kept)`, its
/// entry in the sessions file as it was, so the next start that can
/// brings it back.
#[tokio::test]
async fn a_kept_terminal_that_cant_come_back_is_kept_for_the_next_start() {
    // A daemon whose holders are processes of their own leaves the timers
    // as its environment says; this test's daemons and clients run short.
    yori_proto::timers::use_short();
    let home = Scratch::new();
    kept_in_the_sessions_file(&home.0, yori_daemon::RecordedStarter::Unnamed);

    // No holder can be started: the daemon's own binary is nowhere.
    let nowhere = Launch::Process { exe: home.0.join("no-such-yori") };
    let unable = started(Config::new(Some(home.0.clone()), None, build("aaaaaaaaaaaa"), nowhere, Vec::new())).await;
    let mut alice = Client::connect(&unable).await;
    let lost = ("work".to_string(), 1, yori_proto::TerminalState::LostKept, true);
    assert_eq!(listed(&mut alice).await, [lost], "listed as it couldn't come back");
    assert_eq!(on_disk(&home.0), [("work".to_string(), 1, true, false)], "its entry, as it was");
    unable.stop_writing();
    drop(alice);
    drop(unable);

    let able = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut bob = Client::connect(&able).await;
    let back = ("work".to_string(), 1, yori_proto::TerminalState::Running, true);
    assert_eq!(listed(&mut bob).await, [back], "it never came back");
    bob.end("work").await;
}

/// A kept terminal its entry says nobody known started comes back after a
/// reboot as a fresh shell started by nobody known: a call from inside it
/// is refused, never taken for the owner's.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_terminal_nobody_known_started_comes_back_with_its_calls_refused() {
    let home = Scratch::new();
    kept_in_the_sessions_file(&home.0, yori_daemon::RecordedStarter::Unknown);
    let socket = home.0.join("d.sock");
    let (script, said) = (home.0.join("ask.sh"), home.0.join("said"));
    let quoted: Vec<String> = client_in_terminal(&socket, "caller").iter().map(|a| format!("'{a}'")).collect();
    std::fs::write(&script, format!("exec {} > '{}' 2>&1\n", quoted.join(" "), said.display())).unwrap();

    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    tokio::spawn(d.clone().serve_unix(Daemon::bind_unix(&socket).unwrap()));
    let mut alice = Client::connect(&d).await;
    let back = ("work".to_string(), 1, yori_proto::TerminalState::Running, true);
    assert_eq!(listed(&mut alice).await, [back], "it never came back");
    alice.attach("work").await;
    alice.send(ClientMsg::Input(format!("/bin/sh '{}'\r", script.display()).into_bytes().into())).await;
    let shown = eventually(WAIT, async || {
        let shown = std::fs::read_to_string(&said).unwrap_or_default();
        if shown.contains("ASKED ALL") || shown.contains("is refused") { Ok(shown) } else { Err(shown) }
    })
    .await
    .unwrap_or_else(|shown| panic!("its call never finished: {shown}"));
    let refused = "nothing says who started work/1, the terminal this runs in, so a call from inside it is refused; run it from another terminal";
    assert!(shown.contains(refused), "let in: {shown}");
    alice.end("work").await;
}

/// The sessions file in `home` keeps one terminal, `work/1`, started by
/// `started_by`, whose program is gone: kept, in the folder `work`.
fn kept_in_the_sessions_file(home: &Path, started_by: yori_daemon::RecordedStarter) {
    let folder = home.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(home.join("state")).unwrap();
    let entry = state::TerminalEntry {
        id: 0x1234,
        number: 1,
        name: None,
        command: "/bin/sh".into(),
        keep: true,
        folder: Some(folder.display().to_string()),
        ended: None,
        pending: false,
        started_by,
        token_hash: None,
        started_name: None,
        parent: None,
        outlive: false,
        conversation: None,
        mic_ready: false,
    };
    let session = state::SessionRecord { id: 0x99, name: "work".into(), terminals: vec![entry] };
    state::save_sessions(home, &state::SessionsFile { sessions: vec![session] }, &mut Default::default()).unwrap();
}
