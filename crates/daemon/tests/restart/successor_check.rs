//! The successor a hand-over names, checked by the running daemon before
//! anything changes: it must speak the major of every holder running
//! terminals and read every file this build reads, the restart file it
//! writes among them, needing no feature it lacks. A file this build
//! leaves alone blocks nothing. Each refusal names what blocks it, and
//! none yields to `--force`. Release order decides nothing. And a
//! hand-over said in legacy, refused whatever it says, since only 0.1.1
//! says one.

use super::holder_majors::legacy_holder_in;
use super::*;
use support::hand_over::{hand_over, successor};
use yori_daemon::holder::major_file;
use yori_proto::keeping::{Body, FileKind, Lies, Step};
use yori_proto::legacy::holder as legacy;
use yori_proto::{FileReading, Successor};

/// What a daemon says refusing a hand-over in legacy: the release it runs,
/// whose files 0.1.1 can't read.
fn going_back_refused() -> String {
    let running = version::release_of(version::current());
    format!("this machine runs Yori {running}, whose files 0.1.1 can't read: install 0.1.2 or later")
}

/// A kind of file the clients of a test daemon keep, in `notes/` of its
/// home, each starting `yorinote`: this build reads major 1 of it, knowing
/// `inks`.
fn notes() -> FileKind {
    const NOTES: &[Step] = &[Step::Each(|_| true)];
    let lies = Lies::Magic { folder: |home| home.join("notes"), path: NOTES, magic: b"yorinote", body: Body::Whole };
    FileKind { kind: "notes".into(), reads: 1..=1, first_major: 1, knows: vec!["inks".into()], lies }
}

/// A daemon in `home` whose clients keep [`notes`], with a terminal.
async fn keeping_notes(home: &Path) -> (Arc<Daemon>, Client) {
    let config = Config::new(Some(home.into()), None, build("aaaaaaaaaaaa"), Launch::InProcess, vec![notes()]);
    let d = started(config).await;
    let mut alice = Client::connect(&d).await;
    alice.create("work", &["cat"]).await;
    (d, alice)
}

/// A note at `name` in file major `major`, requiring each of `required`:
/// field 1 of its body.
fn note(home: &Path, name: &str, major: u32, required: &[&str]) -> PathBuf {
    std::fs::create_dir_all(home.join("notes")).unwrap();
    let path = home.join("notes").join(name);
    let body: Vec<u8> = required.iter().flat_map(|r| [&[0x0a, r.len() as u8][..], r.as_bytes()].concat()).collect();
    std::fs::write(&path, [&b"yorinote"[..], &major.to_be_bytes(), &body].concat()).unwrap();
    path
}

/// This build as the successor `bbbbbbbbbbbb`, its clients reading notes
/// in `majors`, knowing `features`.
fn reading_notes(majors: Vec<u32>, features: &[&str]) -> Successor {
    let mut successor = successor("bbbbbbbbbbbb");
    let features = features.iter().map(|f| f.to_string()).collect();
    successor.files.push(FileReading { kind: "notes".into(), majors, features });
    successor
}

/// This build as the successor `bbbbbbbbbbbb`, but for what `lacks` takes
/// away.
fn lacking(lacks: impl FnOnce(&mut Successor)) -> Successor {
    let mut successor = successor("bbbbbbbbbbbb");
    lacks(&mut successor);
    successor
}

/// `successor` refused by `d`, asked with `--force` and without, each
/// time in words that say `why`: nothing was saved for a next daemon.
async fn refused_even_forced(d: &Arc<Daemon>, home: &Path, successor: &Successor, why: &str) {
    for force in [false, true] {
        let asked = ClientMsg::Handover { id: 1, successor: successor.clone(), force, check: false };
        match Asker::on(d, Grant::Machine).await.ask(asked).await {
            ServerMsg::Error { message, .. } => assert!(message.contains(why), "forced: {force}\n{message}"),
            other => panic!("forced: {force}: {successor} was let take over: {other:?}"),
        }
    }
    assert!(!state::restart_file(home).exists(), "nothing was saved");
}

/// The address of the one terminal `c`'s daemon runs.
async fn only_terminal(c: &mut Client) -> String {
    let status = c.status().await;
    let [terminal] = &status.terminals[..] else { panic!("{:?}", status.terminals) };
    terminal.name.clone()
}

#[tokio::test]
async fn a_successor_that_reads_everything_takes_over_and_so_does_an_earlier_release_of_the_major() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("work", &["cat"]).await;
    // Release order decides nothing: an earlier release of the major
    // reads every file this one wrote.
    let earlier = Successor { release: "0.0.1".into(), ..successor("bbbbbbbbbbbb") };
    assert_eq!(hand_over(&d, earlier.clone(), true).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
    assert!(!state::restart_file(&home.0).exists(), "a check never hands over");
    assert_eq!(hand_over(&d, earlier, false).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
    drop(alice);

    let next = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&next).await;
    bob.attach("work").await;
    bob.end("work").await;
}

#[tokio::test]
async fn a_successor_that_doesnt_speak_a_running_holders_major_is_refused_naming_its_terminals() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("work", &["cat"]).await;
    let work = only_terminal(&mut alice).await;
    let speaks_no_major_one = lacking(|s| s.holder_majors.retain(|&major| major != 1));
    let why = format!("a holder of protocol major 1, which it doesn't speak, runs {work}: end them first");
    refused_even_forced(&d, &home.0, &speaks_no_major_one, &why).await;
    // It carries on as it was.
    alice.create("still-starts", &["cat"]).await;
    alice.end("work").await;
    alice.end("still-starts").await;
}

#[tokio::test]
async fn a_successor_that_doesnt_speak_legacy_is_refused_naming_the_terminals_of_legacys_holders() {
    let home = Scratch::new();
    let _said = legacy_holder_in(&home.0, legacy::REVISION);
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    let old = only_terminal(&mut alice).await;
    let speaks_no_legacy = lacking(|s| s.holder_majors.retain(|&major| major != 0));
    let why = format!("a holder of protocol major 0, which it doesn't speak, runs {old}: end them first");
    refused_even_forced(&d, &home.0, &speaks_no_legacy, &why).await;
    assert_eq!(hand_over(&d, successor("bbbbbbbbbbbb"), true).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
}

#[tokio::test]
async fn a_successor_that_doesnt_read_a_files_major_is_refused_naming_the_file() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("work", &["cat"]).await;
    let sessions = state::sessions_file(&home.0);
    assert!(sessions.exists());
    let reads_no_sessions = lacking(|s| s.files.retain(|f| f.kind != "sessions"));
    let why =
        format!("{} (sessions file) is in file major {}, which it doesn't read", sessions.display(), state::FILE_MAJOR);
    refused_even_forced(&d, &home.0, &reads_no_sessions, &why).await;
    alice.end("work").await;
}

/// A file this build leaves alone, of a later major or needing a feature
/// it lacks, stays as it is for the release that wrote it: it keeps no
/// successor out.
#[tokio::test]
async fn a_file_this_build_leaves_alone_keeps_no_successor_out() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("work", &["cat"]).await;
    // A history of a later file major.
    let history = yori_daemon::history::dir(&home.0);
    std::fs::create_dir_all(&history).unwrap();
    let later = [&b"yorihist"[..], &(state::FILE_MAJOR + 1).to_be_bytes(), &0u32.to_be_bytes()].concat();
    std::fs::write(history.join("00000000000000aa.log"), later).unwrap();
    // A last screen needing `inks`, which this build lacks: field 1, its
    // `required`, and nothing else.
    std::fs::create_dir_all(state::screens_dir(&home.0)).unwrap();
    let body = [&[0x0a, 4][..], b"inks"].concat();
    let screen = state::screens_dir(&home.0).join("0000000000000007.screen");
    std::fs::write(&screen, [&state::FILE_MAJOR.to_be_bytes()[..], &body].concat()).unwrap();
    // And the trust store needing it too.
    let trust = home.0.join("trust.json");
    std::fs::write(&trust, r#"{"format": 1, "required": ["inks"], "devices": []}"#).unwrap();
    assert_eq!(hand_over(&d, successor("bbbbbbbbbbbb"), true).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
    alice.end("work").await;
}

#[tokio::test]
async fn a_successor_lacking_a_feature_a_file_requires_is_refused_naming_the_file() {
    let home = Scratch::new();
    let (d, mut alice) = keeping_notes(&home.0).await;
    let inked = note(&home.0, "inked", 1, &["inks"]);
    let why = format!("{} (notes file) needs features it lacks: inks", inked.display());
    refused_even_forced(&d, &home.0, &reading_notes(vec![1], &[]), &why).await;
    // One that knows it takes over.
    let knows_inks = reading_notes(vec![1], &["inks"]);
    assert_eq!(hand_over(&d, knows_inks, true).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
    alice.end("work").await;
}

/// A file of a kind only clients open, in a major this build reads, is
/// checked as the daemon's own are; one that doesn't read as its kind, or
/// isn't where its kind's files are, is not.
#[tokio::test]
async fn a_successor_that_doesnt_read_a_file_clients_keep_is_refused_naming_it() {
    let home = Scratch::new();
    let (d, mut alice) = keeping_notes(&home.0).await;
    let plain = note(&home.0, "plain", 1, &[]);
    let why = format!("{} (notes file) is in file major 1, which it doesn't read", plain.display());
    refused_even_forced(&d, &home.0, &successor("bbbbbbbbbbbb"), &why).await;
    refused_even_forced(&d, &home.0, &reading_notes(vec![2], &[]), &why).await;
    // Cut short, it doesn't read as a note: no one's to check. Nor is a
    // folder where a note would be.
    std::fs::write(&plain, b"yorinote").unwrap();
    std::fs::create_dir_all(home.0.join("notes").join("folder")).unwrap();
    assert_eq!(hand_over(&d, successor("bbbbbbbbbbbb"), true).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
    alice.end("work").await;
}

/// A text file is checked as a binary one is.
#[tokio::test]
async fn a_successor_that_doesnt_read_the_trust_store_is_refused_naming_it() {
    let home = Scratch::new();
    let trust = home.0.join("trust.json");
    std::fs::write(&trust, r#"{"format": 1, "devices": []}"#).unwrap();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let reads_no_trust = lacking(|s| s.files.retain(|f| f.kind != "trust"));
    let why = format!("{} (trust file) is in file major 1, which it doesn't read", trust.display());
    refused_even_forced(&d, &home.0, &reads_no_trust, &why).await;
}

/// The restart file the hand-over writes is checked as it will be
/// written: in this build's file major, whatever is there now.
#[tokio::test]
async fn a_successor_that_doesnt_read_the_restart_file_as_written_is_refused_naming_it() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("work", &["cat"]).await;
    let reads_no_restart = lacking(|s| {
        let restart = s.files.iter_mut().find(|f| f.kind == "restart").unwrap();
        restart.majors.retain(|&major| major != state::FILE_MAJOR);
    });
    let restart = state::restart_file(&home.0);
    let why =
        format!("{} (restart file) is in file major {}, which it doesn't read", restart.display(), state::FILE_MAJOR);
    refused_even_forced(&d, &home.0, &reads_no_restart, &why).await;
    alice.end("work").await;
}

/// A holder that isn't answering, whose major file can't be read: its
/// terminals can't be known to reach the successor, which is refused
/// naming the holder, never failing the whole check.
#[tokio::test]
async fn a_holder_not_answering_whose_major_cant_be_told_is_named_by_its_socket() {
    let home = Scratch::new();
    let (proxy, d, _alice) = behind_a_proxy(&home.0).await;
    proxy.hold();
    proxy.cut();
    proxy.until_accepted(2).await;
    let socket = home.0.join("holders").join("in-process-proxy.sock");
    std::fs::write(major_file(&socket), "seven\n").unwrap();
    let why = format!("the holder on {}, whose protocol major can't be told", socket.display());
    refused_even_forced(&d, &home.0, &successor("bbbbbbbbbbbb"), &why).await;
    proxy.task.abort();
}

/// The hand-over writes `restart.state` new, whatever was there: one this
/// build left alone (a later file major's) keeps no successor out.
#[tokio::test]
async fn a_restart_file_left_alone_keeps_no_successor_out() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("work", &["cat"]).await;
    let later = [&(state::FILE_MAJOR + 1).to_be_bytes()[..], b"a later layout"].concat();
    std::fs::write(state::restart_file(&home.0), later).unwrap();
    assert_eq!(hand_over(&d, successor("bbbbbbbbbbbb"), true).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
    alice.end("work").await;
}

#[tokio::test]
async fn a_hand_over_said_in_legacy_is_refused_with_force_too_naming_the_release_to_install() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("work", &["cat"]).await;
    for force in [false, true] {
        let successor = build("bbbbbbbbbbbb");
        let asked = [
            ClientMsg::LegacyHandover { id: 0, successor: successor.clone(), force, check: false },
            ClientMsg::LegacyHandover { id: 0, successor: successor.clone(), force, check: true },
            ClientMsg::LegacyHandoverInPlace { id: 0, successor: successor.clone(), force },
            // Major 1's own, said in legacy, which only a client of this
            // flow could.
            ClientMsg::Handover { id: 1, successor: successor_of(&successor), force, check: false },
        ];
        for msg in asked {
            alice.send(msg.clone()).await;
            match alice.reply().await {
                ServerMsg::Error { message, .. } => assert_eq!(message, going_back_refused(), "{msg:?}"),
                other => panic!("{msg:?} was answered {other:?}"),
            }
        }
    }
    assert!(!state::restart_file(&home.0).exists(), "nothing was saved");
    alice.create("still-starts", &["cat"]).await;
    alice.end("work").await;
    alice.end("still-starts").await;
}
