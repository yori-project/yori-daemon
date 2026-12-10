//! Starts in flight: a terminal's program runs, and may call, a moment
//! before the daemon lists its terminal, and its start may be given up,
//! or overtaken by a restart or a crash. Whatever comes, a call from
//! inside it acts as its starter, as the record written before its
//! program started says, never as the owner.
//!
//! Calls are made by real processes, as in `orchestrate`: this test
//! binary run again, as a terminal's program or with a terminal's token.

use crate::orchestrate::{Client, SETTLE, Scratch, WAIT, client_in_terminal, daemon_on_socket, homed_daemon_settling};
use crate::support::eventually;
use crate::support::hand_over::{hand_over, successor};
use std::path::Path;
use std::sync::Arc;
use tokio::time::timeout;
use yori_daemon::test_hooks::holds::HoldEnded;
use yori_daemon::{Daemon, Grant, state};
use yori_net::{DeviceKey, PublicKey};
use yori_proto::{ClientMsg, Role, ServerMsg};

/// Lets its hold go when dropped, so a failing test never leaves a
/// runtime thread held as the test ends.
struct LetGo(Arc<HoldEnded>);

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.let_go();
    }
}

/// A terminal's program runs, and may call, as soon as its holder starts
/// it, before the daemon has listed and recorded the terminal: such a call
/// waits for that, never let in meanwhile as a process outside every
/// terminal (the owner), and then acts as its starter.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_from_a_terminal_not_yet_recorded_waits_for_it_and_acts_as_its_starter() {
    let scratch = Scratch::new("early");
    let d = daemon_on_socket(&scratch);
    let socket = scratch.socket();
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.subscribe().await;
    let api = alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    let api_id = d.session_id("api").unwrap();
    let mut kai = Client::connect(&d, "kai", Grant::sessions([(api_id, Role::Editor)])).await;
    kai.subscribe().await;

    // Kai's terminal's start is held once its program runs, before the
    // terminal is listed or recorded; its program calls meanwhile.
    let held = d.pause_before_recording_start();
    let welcome = d.pause_before_welcome();
    let mut waited = d.callers_waited_for_start();
    let asks = client_in_terminal(&socket, &format!("caller;kill:{api}"));
    let starting = tokio::spawn(async move {
        let argv: Vec<&str> = asks.iter().map(String::as_str).collect();
        let kais = kai.start("api", &argv).await;
        (kai, kais)
    });
    let started = timeout(WAIT, held.reached.notified()).await;
    let first = timeout(WAIT, async {
        tokio::select! {
            _ = welcome.reached.notified() => "let in",
            _ = waited.wait_for(|n| *n > 0) => "waited",
        }
    })
    .await;
    // Let go before anything is asserted: the held start holds a thread
    // the runtime waits for as the test ends.
    held.let_go();
    welcome.go.notify_one();
    assert!(started.is_ok(), "its program never started");
    assert_eq!(first, Ok("waited"), "its call was let in before its terminal was recorded");

    let (mut kai, kais) = starting.await.unwrap();
    kai.attach(&kais).await;
    kai.sees("ASKED ALL").await;
    let seen = kai.seen.clone();
    assert!(seen.contains(&format!("ANSWER 0: caller Some({kais:?})")), "its own terminal: {seen}");
    assert!(seen.contains("ANSWER 1: error editors can end only the terminals they started"), "Kai's: {seen}");
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
}
/// A start given up once its program ran (its terminal's record can't be
/// written once it was listed): while its program is being ended, and
/// once it has ended, a call carrying its token acts as its starter.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_from_a_start_given_up_acts_as_its_starter_while_it_ends_and_after() {
    let scratch = Scratch::new("gu");
    let d = homed_daemon_settling(&scratch, "aaaaaaaaaaaa", None).await;
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    let api = alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    let api_id = d.session_id("api").unwrap();
    let mut kai = Client::connect(&d, "kai", Grant::sessions([(api_id, Role::Editor)])).await;

    // Its program says its token, while its start is held before it is
    // listed; then its record can't be written (a folder in its place).
    let listing = LetGo(d.pause_before_listing_start());
    let removing = LetGo(d.pause_before_removing_ended());
    let said = scratch.0.join("token");
    let program = format!("echo \"$YORI_TERMINAL_TOKEN\" > {0}.new && mv {0}.new {0}; exec cat", said.display());
    let start = |id| start_of(id, "api", &["/bin/sh", "-c", &program], Some(true));
    let mut asking = Box::pin(kai.ask(start));
    tokio::select! {
        answer = &mut asking => panic!("answered before it was listed: {answer:?}"),
        reached = timeout(WAIT, listing.0.reached.notified()) => reached.expect("its program never started"),
    }
    let token = token_in(&said).await;
    let records = state::terminals_file(&scratch.0.join("home"));
    std::fs::remove_file(&records).unwrap();
    std::fs::create_dir(&records).unwrap();
    std::fs::write(records.join("in-the-way"), b"").unwrap();
    listing.0.let_go();
    let answer = asking.await;
    assert!(matches!(&answer, ServerMsg::Error { message, .. } if message.contains("it wasn't started")), "{answer:?}");

    // Being ended: not listed, its record not yet gone.
    timeout(WAIT, removing.0.reached.notified()).await.expect("its program never ended");
    let while_ending = calls_with(&scratch.socket(), &token, &format!("caller;kill:{api}")).await;
    removing.0.let_go();
    assert!(while_ending.contains("ANSWER 0: caller None"), "not listed: {while_ending}");
    assert!(while_ending.contains("ANSWER 1: error editors can end only"), "Kai's: {while_ending}");

    // Ended: its token kept as an ended one's.
    let kept = eventually(WAIT, async || if d.ended_tokens_kept() == 1 { Ok(()) } else { Err(()) }).await;
    assert!(kept.is_ok(), "its token was never kept as ended");
    let after = calls_with(&scratch.socket(), &token, &format!("caller;kill:{api}")).await;
    assert!(after.contains("ANSWER 1: error editors can end only"), "still Kai's: {after}");
    std::fs::remove_dir_all(&records).unwrap();
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
}

/// A member's terminal whose start a planned restart overtakes, its
/// program started and its terminal not yet listed: the next daemon
/// adopts it as the member's, from its record, so its calls act as the
/// member, never the owner.
#[tokio::test(flavor = "multi_thread")]
async fn a_members_start_a_restart_overtakes_is_adopted_as_theirs() {
    let seen = restarted_mid_start("hm", Overtaken::ByHandOver).await;
    assert!(seen.contains("ANSWER 0: caller Some(\"api/2\")"), "its own terminal: {seen}");
    assert!(seen.contains("ANSWER 1: error editors can end only"), "Kai's: {seen}");
}

/// The same, after a crash between its holder starting its program and
/// the daemon listing it: the record written before its program started
/// is all the next daemon has.
#[tokio::test(flavor = "multi_thread")]
async fn a_members_start_a_crash_cuts_short_is_adopted_as_theirs() {
    let seen = restarted_mid_start("cm", Overtaken::ByCrash).await;
    assert!(seen.contains("ANSWER 0: caller Some(\"api/2\")"), "its own terminal: {seen}");
    assert!(seen.contains("ANSWER 1: error editors can end only"), "Kai's: {seen}");
}

/// What ends the first daemon while Kai's start is held mid-way.
enum Overtaken {
    ByHandOver,
    /// A crash at the hold: the records file is as it was there, and no
    /// restart file says a daemon handed over.
    ByCrash,
}

/// Kai, an Editor of `api` in the trust store, starts a terminal whose
/// program calls once it reads a line; the first daemon is ended as
/// `overtaken` says while the start is held once its program runs. On
/// the next daemon Kai types that line: what the program then shows.
async fn restarted_mid_start(name: &str, overtaken: Overtaken) -> String {
    let scratch = Scratch::new(name);
    let home = scratch.0.join("home");
    let old = homed_daemon_settling(&scratch, "aaaaaaaaaaaa", Some(SETTLE)).await;
    let mut alice = Client::connect(&old, "alice", Grant::Machine).await;
    let api = alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    let kai_key = DeviceKey::generate().unwrap().public();
    old.trust_member(&kai_key, "kai", old.session_id("api").unwrap(), Role::Editor).await.unwrap();
    let mut kai = trusted(&old, &kai_key).await;

    let held = LetGo(old.pause_before_recording_start());
    let mut argv = vec!["/bin/sh".to_string(), "-c".into(), "read x; exec \"$@\"".into(), "sh".into()];
    argv.extend(client_in_terminal(&scratch.socket(), &format!("caller;kill:{api}")));
    let starting = tokio::spawn(async move {
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        kai.start("api", &argv).await
    });
    timeout(WAIT, held.0.reached.notified()).await.expect("its program never started");
    let records = std::fs::read(state::terminals_file(&home)).unwrap();
    let handed = hand_over(&old, successor("bbbbbbbbbbbb"), false).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    if let Overtaken::ByCrash = overtaken {
        std::fs::write(state::terminals_file(&home), records).unwrap();
        std::fs::remove_file(state::restart_file(&home)).unwrap();
    }
    let new = homed_daemon_settling(&scratch, "bbbbbbbbbbbb", Some(SETTLE)).await;
    drop(held);
    starting.abort();

    let mut kai = trusted(&new, &kai_key).await;
    kai.subscribe().await;
    kai.until("api/2", "adopted", |_| true).await;
    kai.attach("api/2").await;
    kai.send(ClientMsg::Input(b"\r".to_vec().into())).await;
    kai.sees("ASKED ALL").await;
    let mut owner = Client::connect(&new, "alice", Grant::Machine).await;
    owner.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
    kai.seen.clone()
}

/// A start whose request is lost as its holder's connection breaks,
/// before the holder reads it, is swept; the daemon reaches the holder
/// again at once, and the next start there, made while that sweep is
/// held, takes another id. Once the sweep goes on, the new terminal's
/// record stays, and a call from it acts as its starter, never the owner.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_after_one_lost_with_its_holders_connection_keeps_its_record() {
    let scratch = Scratch::new("ri");
    let d = homed_daemon_settling(&scratch, "aaaaaaaaaaaa", None).await;
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    let api = alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    let api_id = d.session_id("api").unwrap();
    let mut kai = Client::connect(&d, "kai", Grant::sessions([(api_id, Role::Editor)])).await;

    let sweeping = LetGo(d.pause_before_sweeping_records());
    let mut swept = d.records_swept();
    d.lose_next_start_with_its_holder();
    let lost = kai.ask(|id| start_of(id, "api", &["/bin/cat"], None)).await;
    assert!(matches!(&lost, ServerMsg::Error { message, .. } if message.contains("holder stopped")), "{lost:?}");
    timeout(WAIT, sweeping.0.reached.notified()).await.expect("the lost start was never swept");
    let reached = eventually(WAIT, async || {
        let ServerMsg::Status { status, .. } = alice.ask(|id| ClientMsg::Status { id }).await else { return Err(()) };
        if status.holders.iter().any(|h| h.current) { Ok(()) } else { Err(()) }
    });
    assert!(reached.await.is_ok(), "its holder was never reached again");

    let mut argv = vec!["/bin/sh".to_string(), "-c".into(), "read x; exec \"$@\"".into(), "sh".into()];
    argv.extend(client_in_terminal(&scratch.socket(), &format!("caller;kill:{api}")));
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let kais = kai.start("api", &argv).await;
    sweeping.0.let_go();
    timeout(WAIT, swept.wait_for(|n| *n > 0)).await.expect("the sweep never finished").unwrap();

    kai.attach(&kais).await;
    kai.send(ClientMsg::Input(b"\r".to_vec().into())).await;
    kai.sees("ASKED ALL").await;
    assert!(kai.seen.contains("ANSWER 1: error editors can end only"), "Kai's: {}", kai.seen);
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
}

/// A start its holder refuses never ran a program: it keeps no ended
/// token, so failed starts never push real ones out of those kept.
#[tokio::test]
async fn a_start_its_holder_refuses_keeps_no_ended_token() {
    let scratch = Scratch::new("rf");
    let d = daemon_on_socket(&scratch);
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    let api_id = d.session_id("api").unwrap();
    let mut kai = Client::connect(&d, "kai", Grant::sessions([(api_id, Role::Editor)])).await;
    let start = |id| ClientMsg::Start {
        id,
        session: "api".into(),
        name: None,
        command: Some(vec![scratch.0.join("no-such-program").display().to_string()]),
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let answer = kai.ask(start).await;
    assert!(matches!(answer, ServerMsg::Error { .. }), "{answer:?}");
    assert_eq!(d.ended_tokens_kept(), 0);
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
}

/// A call from a terminal still starting once the wait for it is up is
/// refused at its greeting, saying so, never let in as the owner.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_from_a_terminal_still_starting_past_the_wait_is_refused() {
    let scratch = Scratch::new("bd");
    let d = homed_daemon_settling(&scratch, "aaaaaaaaaaaa", Some(SETTLE)).await;
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    let api_id = d.session_id("api").unwrap();
    let mut kai = Client::connect(&d, "kai", Grant::sessions([(api_id, Role::Editor)])).await;

    let held = LetGo(d.pause_before_recording_start());
    let mut refused = d.callers_refused_mid_start();
    let asks = client_in_terminal(&scratch.socket(), "caller");
    let starting = tokio::spawn(async move {
        let argv: Vec<&str> = asks.iter().map(String::as_str).collect();
        let kais = kai.start("api", &argv).await;
        (kai, kais)
    });
    timeout(WAIT, held.0.reached.notified()).await.expect("its program never started");
    let refusal = timeout(WAIT, refused.wait_for(|n| *n > 0)).await.map(|_| ());
    drop(held);
    assert!(refusal.is_ok(), "its call was never refused");

    let (mut kai, kais) = starting.await.unwrap();
    kai.attach(&kais).await;
    kai.sees(&format!("{kais}, the terminal this runs in, is still starting; try again in a moment")).await;
    assert!(!kai.seen.contains("ANSWER 0"), "let in: {}", kai.seen);
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
}

/// A start of `argv` in `session`, kept as `keep` says, as request `id`.
fn start_of(id: u64, session: &str, argv: &[&str], keep: Option<bool>) -> ClientMsg {
    ClientMsg::Start {
        id,
        session: session.into(),
        name: None,
        command: Some(argv.iter().map(|a| a.to_string()).collect()),
        cwd: None,
        cols: 80,
        rows: 24,
        keep,
        conversation: None,
    }
}

/// The token a terminal's program wrote to `path`, once it has.
async fn token_in(path: &Path) -> String {
    let read = async || std::fs::read_to_string(path).map(|t| t.trim().to_string());
    let token = eventually(WAIT, read).await.expect("its program never said its token");
    assert_eq!(token.len(), 32, "{token:?}");
    token
}

/// What this test binary, run as a client carrying `token` (as a process
/// a terminal's program started would), says to `asks` on `socket`.
async fn calls_with(socket: &Path, token: &str, asks: &str) -> String {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", "orchestrate::a_client_in_a_terminal", "--ignored", "--nocapture"]);
    child.env("YORI_TEST_SOCKET", socket).env("YORI_TEST_ASK", asks);
    child.env("YORI_TERMINAL_TOKEN", token).stdin(std::process::Stdio::null());
    let output = tokio::task::spawn_blocking(move || child.output().unwrap()).await.unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A connection of `key`, as `daemon`'s trust store lets it in.
pub(crate) async fn trusted(daemon: &Arc<Daemon>, key: &PublicKey) -> Client {
    let admission = daemon.admit(key).expect("a key the trust store lets in");
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    tokio::spawn(daemon.clone().serve_admitted(r, w, admission));
    let (r, w) = tokio::io::split(ours);
    Client::over(Box::new(r), Box::new(w), "kai").await
}
