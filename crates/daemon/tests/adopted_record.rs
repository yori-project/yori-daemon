//! The record of a terminal a daemon takes over, set right from its
//! holder's word: whatever became of the terminals file meanwhile (lost,
//! damaged, or a record with another token), and whether its holder
//! answers at once or later, a call from inside a member's terminal acts
//! as that member, never as the owner. One from a terminal nothing says
//! who started is refused, then and after every later restart, and so is
//! one whose sessions entry, found by its address alone, doesn't carry
//! the hash of its token.
//!
//! Calls are made by real processes, as in `orchestrate`: this test
//! binary run again, as a terminal's program, once for each line typed.

use crate::orchestrate::{Client, SETTLE, Scratch, WAIT, client_in_terminal, homed_daemon_settling};
use crate::starts_in_flight::trusted;
use crate::support::hand_over::{hand_over, successor};
use std::path::Path;
use std::sync::Arc;
use tokio::time::Instant;
use yori_daemon::holder::sweep::TokenHash;
use yori_daemon::{Daemon, Grant, RecordedStarter, Starter, state};
use yori_net::DeviceKey;
use yori_proto::{ClientMsg, Role, ServerMsg, TerminalState};

/// What a refusal says after the terminal it names, when nothing says
/// who started that terminal.
const UNKNOWN_STARTER: &str =
    ", the terminal this runs in, so a call from inside it is refused; run it from another terminal";

/// The terminals file is gone when the next daemon starts: Kai's
/// terminal's record is made again from its holder's word on its token,
/// started by Kai as the sessions file says.
#[tokio::test(flavor = "multi_thread")]
async fn a_members_terminal_whose_records_file_is_lost_is_adopted_as_theirs() {
    let seen = kais_after_a_restart("rl", records_lost).await;
    assert!(seen.contains("ANSWER 0: caller Some(\"api/2\")"), "its own terminal: {seen}");
    assert!(seen.contains("ANSWER 1: error editors can end only"), "Alice's: {seen}");
}

/// The same with the terminals file damaged: the next daemon sets it
/// aside and starts without it.
#[tokio::test(flavor = "multi_thread")]
async fn a_members_terminal_whose_records_file_is_damaged_is_adopted_as_theirs() {
    let seen =
        kais_after_a_restart("rd", |home| std::fs::write(state::terminals_file(home), b"not a records file").unwrap())
            .await;
    assert!(seen.contains("ANSWER 0: caller Some(\"api/2\")"), "its own terminal: {seen}");
    assert!(seen.contains("ANSWER 1: error editors can end only"), "Alice's: {seen}");
}

/// Kai's terminal's record carries another token than its program has:
/// its holder's word wins, so a call from inside it is found, as Kai's.
#[tokio::test(flavor = "multi_thread")]
async fn a_record_whose_token_its_holder_contradicts_takes_the_holders() {
    let seen = kais_after_a_restart("rt", |home| {
        let (mut terminals, _) = state::load_terminals(home).unwrap().value().unwrap();
        let kais = terminals.records.iter_mut().find(|r| r.name == "api/2").expect("Kai's terminal's record");
        kais.token = OTHER_TOKEN.clone();
        state::save_terminals(home, &terminals, &mut Default::default()).unwrap();
    })
    .await;
    assert!(seen.contains("ANSWER 0: caller Some(\"api/2\")"), "its own terminal: {seen}");
    assert!(seen.contains("ANSWER 1: error editors can end only"), "Alice's: {seen}");
}

/// The terminals file is gone, and Kai's terminal's holder isn't
/// answering as the next daemon starts: the terminal is listed from its
/// saved screen meanwhile. Once its holder answers, the record is made
/// again from the holder's word, so a call from inside acts as Kai.
#[tokio::test(flavor = "multi_thread")]
async fn a_members_terminal_whose_holder_answers_late_without_its_record_acts_as_theirs() {
    // SAFETY: geteuid has no memory effects.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: running as root, who may connect to any socket");
        return;
    }
    let (scratch, old, api) = kais_terminal("rs").await;
    let silent = |home: &Path| {
        records_lost(home);
        holder_reachable(home, false);
    };
    let new = restarted(&scratch, &old, "bbbbbbbbbbbb", silent).await;
    let mut alice = Client::connect(&new, "alice", Grant::Machine).await;
    alice.subscribe().await;
    alice.until("api/2", "unreachable", |t| t.state == TerminalState::Unreachable).await;
    holder_reachable(&scratch.0.join("home"), true);
    alice.until("api/2", "reached", |t| t.state == TerminalState::Running).await;
    let seen = kais_line(alice).await;
    assert!(seen.contains("ANSWER 0: caller Some(\"api/2\")"), "its own terminal: {seen}");
    assert!(seen.contains("ANSWER 1: error editors can end only"), "{api}: {seen}");
}

/// The terminals file is gone, and the sessions entry at Kai's terminal's
/// address doesn't carry the hash of its token: another terminal's, the
/// owner's (as one that came back renamed leaves its old address to
/// another), or one of a build before, which kept no hash. Neither is
/// taken for its own: nothing says who started it, so a call from inside
/// it is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_whose_entry_at_its_address_lacks_its_tokens_hash_has_its_calls_refused() {
    for (name, meanwhile) in [("ro", owners_entry_at_kais_address as fn(&Path)), ("rh", kais_entry_with_no_hash)] {
        let seen = kais_after_a_restart(name, meanwhile).await;
        assert!(seen.contains(&format!("nothing says who started api/2{UNKNOWN_STARTER}")), "{name}: let in: {seen}");
    }
}

/// Both files are gone: nothing says who started the terminal, so a call
/// from inside it is refused, never taken for the owner's. The sessions
/// file then says so too, where the terminal is found again by its
/// address: lose the terminals file again, and a call is refused still.
/// The owner may end it all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_neither_file_says_who_started_has_its_calls_refused_after_every_restart() {
    let scratch = Scratch::new("ru");
    let mut daemon = homed_daemon_settling(&scratch, "aaaaaaaaaaaa", Some(SETTLE)).await;
    let mut alice = Client::connect(&daemon, "alice", Grant::Machine).await;
    let argv = each_line_runs(&scratch, "caller");
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    // Its session's first, so its address there is the one its holder
    // keeps: a daemon finds it in the sessions file by that.
    assert_eq!(alice.create(&scratch.sub("api"), &argv).await, "api/1");
    let both_lost = |home: &Path| {
        records_lost(home);
        std::fs::remove_file(state::sessions_file(home)).unwrap();
    };
    let restarts = [
        Restart { meanwhile: both_lost, build: "bbbbbbbbbbbb" },
        Restart { meanwhile: records_lost, build: "cccccccccccc" },
    ];
    for (run, restart) in (1..).zip(&restarts) {
        daemon = restarted(&scratch, &daemon, restart.build, restart.meanwhile).await;
        let mut alice = typed_a_line_in(&daemon, "api/1").await;
        let seen = shown_after(&mut alice, &format!("RUN {run}")).await;
        let refused = format!("nothing says who started api/1{UNKNOWN_STARTER}");
        assert!(seen.contains(&refused), "let in after restart {run}: {seen}");
        if run == restarts.len() {
            let ended = alice.ask(|id| ClientMsg::Kill { id, terminal: "api/1".into() }).await;
            assert!(matches!(ended, ServerMsg::Done { .. }), "the owner couldn't end it: {ended:?}");
        }
    }
}

/// A restart: what befalls the home while no daemon runs, and the build
/// of the daemon that starts next.
struct Restart {
    meanwhile: fn(&Path),
    build: &'static str,
}

/// The terminals file is gone.
pub(crate) fn records_lost(home: &Path) {
    std::fs::remove_file(state::terminals_file(home)).unwrap();
}

/// The terminals file is gone, and the entry at `api/2` in the sessions
/// file is the owner's terminal's, whose token is another.
fn owners_entry_at_kais_address(home: &Path) {
    records_lost(home);
    entry_at_kais_address(home, |e| {
        e.started_by = RecordedStarter::Named(Starter::ThisMachine);
        e.token_hash = Some(TokenHash::of(&OTHER_TOKEN));
    });
}

/// The terminals file is gone, and the entry at `api/2` in the sessions
/// file is as a build before wrote it: with no token's hash.
fn kais_entry_with_no_hash(home: &Path) {
    records_lost(home);
    entry_at_kais_address(home, |e| e.token_hash = None);
}

/// The sessions file's entry at `api/2` in `home`, changed by `change`.
fn entry_at_kais_address(home: &Path, change: impl FnOnce(&mut state::TerminalEntry)) {
    let mut file = state::load_sessions(home).unwrap().value().unwrap();
    let api = file.sessions.iter_mut().find(|s| s.name == "api").expect("the session api");
    change(api.terminals.iter_mut().find(|t| t.number == 2).expect("the entry at api/2"));
    state::save_sessions(home, &file, &mut Default::default()).unwrap();
}

/// The holder socket in `home` may be connected to (`true`) or not: a
/// holder that is stopped or stuck answers nobody, but may yet.
pub(crate) fn holder_reachable(home: &Path, reachable: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if reachable { 0o600 } else { 0o000 };
    let sockets = std::fs::read_dir(home.join("holders")).unwrap().map(|e| e.unwrap().path());
    for socket in sockets.filter(|p| p.extension().is_some_and(|x| x == "sock")) {
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(mode)).unwrap();
    }
}

/// A token of the form a daemon makes, no terminal's: this test process's
/// own, never a fixed one, since a daemon ends every process carrying a
/// token its records name once their holder is gone.
static OTHER_TOKEN: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| yori_daemon::holder::sweep::new_token().unwrap());

/// Kai's terminal ([`kais_terminal`]) after the daemon hands over,
/// `meanwhile` befalls the home, and the next daemon takes it over: what
/// it shows once Alice types a line there ([`kais_line`]).
async fn kais_after_a_restart(name: &str, meanwhile: fn(&Path)) -> String {
    let (scratch, old, _) = kais_terminal(name).await;
    let new = restarted(&scratch, &old, "bbbbbbbbbbbb", meanwhile).await;
    let mut alice = Client::connect(&new, "alice", Grant::Machine).await;
    alice.subscribe().await;
    alice.until("api/2", "adopted", |_| true).await;
    kais_line(alice).await
}

/// Kai, an Editor of `api` in the trust store, starts `api/2`, whose
/// program asks who it is and to end Alice's terminal at each line it
/// reads. The scratch it runs in, its daemon, and Alice's terminal's
/// address.
async fn kais_terminal(name: &str) -> (Scratch, Arc<Daemon>, String) {
    let scratch = Scratch::new(name);
    let old = homed_daemon_settling(&scratch, "aaaaaaaaaaaa", Some(SETTLE)).await;
    let mut alice = Client::connect(&old, "alice", Grant::Machine).await;
    let api = alice.create(&scratch.sub("api"), &["/bin/cat"]).await;
    let kai_key = DeviceKey::generate().unwrap().public();
    old.trust_member(&kai_key, "kai", old.session_id("api").unwrap(), Role::Editor).await.unwrap();
    let mut kai = trusted(&old, &kai_key).await;
    let argv = each_line_runs(&scratch, &format!("caller;kill:{api}"));
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    assert_eq!(kai.start("api", &argv).await, "api/2");
    (scratch, old, api)
}

/// Alice, who can see every terminal, types a line in `api/2`: what its
/// program then shows. Then `api` is ended.
async fn kais_line(mut alice: Client) -> String {
    alice.attach("api/2").await;
    alice.send(ClientMsg::Input(b"\r".to_vec().into())).await;
    let seen = shown_after(&mut alice, "RUN 1").await;
    alice.send(ClientMsg::KillAll { id: 0, session: "api".into() }).await;
    seen
}

/// A terminal's program that, at each line it reads, says `RUN <n>` and
/// runs a client asking what `asks` says.
fn each_line_runs(scratch: &Scratch, asks: &str) -> Vec<String> {
    let each_line = "n=0; while read x; do n=$((n+1)); echo \"RUN $n\"; \"$@\"; done";
    let mut argv = vec!["/bin/sh".to_string(), "-c".into(), each_line.into(), "sh".into()];
    argv.extend(client_in_terminal(&scratch.socket(), asks));
    argv
}

/// `daemon` hands over, `meanwhile` befalls its home, and a daemon of
/// `build` starts there.
pub(crate) async fn restarted(
    scratch: &Scratch,
    daemon: &Arc<Daemon>,
    build: &str,
    meanwhile: fn(&Path),
) -> Arc<Daemon> {
    let handed = hand_over(daemon, successor(build), false).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    meanwhile(&scratch.0.join("home"));
    homed_daemon_settling(scratch, build, Some(SETTLE)).await
}

/// Alice, once `daemon` has taken over the terminal at `address`, attached
/// to it, having typed a line there.
async fn typed_a_line_in(daemon: &Arc<Daemon>, address: &str) -> Client {
    let mut alice = Client::connect(daemon, "alice", Grant::Machine).await;
    alice.subscribe().await;
    alice.until(address, "adopted", |_| true).await;
    alice.attach(address).await;
    alice.send(ClientMsg::Input(b"\r".to_vec().into())).await;
    alice
}

/// What the attached terminal shows after its last `marker`, once the
/// client run there is done: it asked all it asks, or it was refused.
async fn shown_after(c: &mut Client, marker: &str) -> String {
    let deadline = Instant::now() + WAIT;
    loop {
        let after = c.seen.rsplit_once(marker).map(|(_, after)| after.to_string()).unwrap_or_default();
        if after.contains("ASKED ALL") || after.contains("is refused") {
            return after;
        }
        assert!(Instant::now() < deadline, "the client after {marker:?} never finished: {:?}", c.seen);
        c.next().await;
    }
}
