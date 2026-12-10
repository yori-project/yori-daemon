//! A call carrying a terminal's token the daemon no longer knows. Every
//! token a daemon makes is signed with its home's key, so one of its own
//! that names no terminal it knows (one that ended long ago, or whose
//! record is lost while its holder isn't answering) is refused, never
//! taken for a process outside every terminal, which acts as the machine's
//! owner. An ended terminal's token keeps naming its starter across
//! restarts and hand-overs; a token of another home, or a made-up one, is
//! outside, as before.
//!
//! The process carrying a token is this test binary run as a client with
//! that token in its environment: as a process a terminal left behind
//! would carry it, read from the terminal's program.

use crate::adopted_record::{holder_reachable, records_lost, restarted};
use crate::orchestrate::{Client, SETTLE, Scratch, WAIT, client_in_terminal, homed_daemon_settling};
use crate::starts_in_flight::trusted;
use crate::support::eventually;
use crate::support::hand_over::{hand_over, successor};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::time::timeout;
use yori_daemon::holder::sweep::TOKEN_VAR;
use yori_daemon::terminal_token::TokenKey;
use yori_daemon::{Config, Daemon, Grant, Launch, Log, version};
use yori_net::DeviceKey;
use yori_proto::{Role, ServerMsg, TerminalState};

/// Why a call carrying a token of this home's that names no terminal is refused.
const REFUSED: &str = "has ended, or can't be reached yet";

/// Kai's terminal ended, and the daemon handed over: a process it left
/// acts as Kai still, never as the owner.
#[tokio::test(flavor = "multi_thread")]
async fn an_ended_terminals_token_names_its_starter_after_a_hand_over() {
    let scratch = Scratch::new("th");
    let (old, token) = kais_ended_terminal(&scratch, None).await;
    let new = restarted(&scratch, &old, "bbbbbbbbbbbb", |_| {}).await;
    assert!(new.keeps_ended_token(&token), "its token wasn't kept");
    let said = called_with(&scratch, Some(&token), "caller;kill:api/1").await;
    assert!(said.contains("ANSWER 1: error editors can end only"), "not as Kai: {said}");
}

/// Kai's terminal ended, and the next daemon starts without the
/// terminals file: the token is its own, though it names no terminal it
/// knows, so a process carrying it is refused.
#[tokio::test(flavor = "multi_thread")]
async fn an_ended_terminals_token_the_next_daemon_lost_is_refused() {
    let scratch = Scratch::new("tl");
    let (old, token) = kais_ended_terminal(&scratch, None).await;
    let _new = restarted(&scratch, &old, "bbbbbbbbbbbb", records_lost).await;
    let said = called_with(&scratch, Some(&token), "caller;kill:api/1").await;
    assert!(said.contains(REFUSED), "let in: {said}");
}

/// Kai's terminal's token is no longer among the ended ones the daemon
/// keeps (here at most one, and another ended since): a process carrying
/// it is refused.
#[tokio::test(flavor = "multi_thread")]
async fn an_ended_terminals_token_past_the_bound_is_refused() {
    let scratch = Scratch::new("tb");
    let (d, token) = kais_ended_terminal(&scratch, Some(1)).await;
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    let next = alice.create(&scratch.sub("next"), &["/bin/true"]).await;
    alice.subscribe().await;
    alice.until(&next, "exited", |t| matches!(t.state, TerminalState::Exited { .. })).await;
    eventually(WAIT, async || if d.keeps_ended_token(&token) { Err(()) } else { Ok(()) })
        .await
        .expect("Kai's token is kept still");
    let said = called_with(&scratch, Some(&token), "caller;kill:api/1").await;
    assert!(said.contains(REFUSED), "let in: {said}");
}

/// A token another home's daemon made, and one made up in the form of
/// one, are no terminal's here: a process carrying either is outside
/// every terminal, as one carrying none is.
#[tokio::test(flavor = "multi_thread")]
async fn another_homes_token_and_a_made_up_one_are_outside() {
    let scratch = Scratch::new("tf");
    let _d = homed_daemon_settling(&scratch, "aaaaaaaaaaaa", Some(SETTLE)).await;
    let (other, _) = TokenKey::of_home(Some(&scratch.sub("other-home")));
    let foreign = other.new_token().unwrap();
    // Fresh, never a fixed one: another test's daemon ends every process
    // carrying a token its records name once their holder is gone.
    let made_up = yori_daemon::holder::sweep::new_token().unwrap();
    for (what, token) in
        [("another home's", Some(foreign.as_str())), ("made up", Some(made_up.as_str())), ("none", None)]
    {
        let said = called_with(&scratch, token, "caller").await;
        assert!(said.contains("ANSWER 0: caller None") && !said.contains("refused"), "{what}: {said}");
    }
}

/// The terminals file is gone and Kai's terminal's holder isn't answering
/// as the next daemon starts: the token Kai's program carries is the
/// daemon's own, so a call carrying it is refused meanwhile, never taken
/// for the owner's; once the holder answers, it acts as Kai.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_whose_terminal_waits_for_its_holder_is_refused_until_it_answers() {
    // SAFETY: geteuid has no memory effects.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: running as root, who may connect to any socket");
        return;
    }
    let scratch = Scratch::new("tu");
    let (old, token) = kais_terminal_writing_its_token(&scratch, None, "exec /bin/cat").await;
    let silent = |home: &Path| {
        records_lost(home);
        holder_reachable(home, false);
    };
    let new = restarted(&scratch, &old, "bbbbbbbbbbbb", silent).await;
    let mut alice = Client::connect(&new, "alice", Grant::Machine).await;
    alice.subscribe().await;
    alice.until("api/2", "unreachable", |t| t.state == TerminalState::Unreachable).await;
    let said = called_with(&scratch, Some(&token), "caller;kill:api/1").await;
    assert!(said.contains(REFUSED), "let in while unreachable: {said}");

    holder_reachable(&scratch.0.join("home"), true);
    alice.until("api/2", "reached", |t| t.state == TerminalState::Running).await;
    let said = called_with(&scratch, Some(&token), "caller;kill:api/1").await;
    assert!(said.contains("ANSWER 0: caller Some(\"api/2\")"), "not its own terminal: {said}");
    assert!(said.contains("ANSWER 1: error editors can end only"), "not as Kai: {said}");
}

/// The home's token key is replaced while no daemon runs: the next daemon
/// says so as it starts, since the tokens the old key signed are known now
/// only by what the terminals file names. With the key it had, it says
/// nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_key_replaced_meanwhile_is_said_as_the_next_daemon_starts() {
    const SAID: &str = "yori: the terminals' tokens were signed with another key than terminal-tokens.key holds now \
                        (it was replaced, removed or couldn't be read): a call carrying a token the old key signed, \
                        of a terminal this daemon doesn't know, is taken as from outside every terminal: it acts as \
                        this machine's owner";
    let scratch = Scratch::new("tk");
    let first = daemon(&scratch, None).await;
    let mut alice = Client::connect(&first, "alice", Grant::Machine).await;
    assert_eq!(alice.create(&scratch.sub("api"), &["/bin/cat"]).await, "api/1");
    let mut builds = ["bbbbbbbbbbbb", "cccccccccccc"].into_iter();
    let (same, said_same) = handed_over_logging(&scratch, &first, builds.next().unwrap()).await;
    assert!(!said_same.lock().unwrap().iter().any(|l| l.contains(SAID)), "said with the same key");

    let key = scratch.sub("home").join("terminal-tokens.key");
    std::fs::remove_file(&key).unwrap();
    let (_replaced, said) = handed_over_logging(&scratch, &same, builds.next().unwrap()).await;
    let said = said.lock().unwrap();
    assert!(said.iter().any(|l| l.contains(SAID)), "not said: {said:?}");
}

/// `daemon` hands over, and a daemon of `build` starts in its home: it,
/// and what it logs, line by line.
async fn handed_over_logging(
    scratch: &Scratch,
    daemon: &Arc<Daemon>,
    build: &str,
) -> (Arc<Daemon>, Arc<std::sync::Mutex<Vec<String>>>) {
    let handed = hand_over(daemon, successor(build), false).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    let said = Arc::new(std::sync::Mutex::new(Vec::new()));
    let into = said.clone();
    let next = daemon_of(scratch, build, |config| {
        config.log = Log::to(move |line| into.lock().unwrap().push(line.to_string()));
    })
    .await;
    (next, said)
}

/// [`kais_terminal_writing_its_token`], its program ending at once: the
/// daemon, once it keeps the token as an ended terminal's, and the token.
async fn kais_ended_terminal(scratch: &Scratch, ended_at_most: Option<usize>) -> (Arc<Daemon>, String) {
    let (d, token) = kais_terminal_writing_its_token(scratch, ended_at_most, "").await;
    eventually(WAIT, async || if d.keeps_ended_token(&token) { Ok(()) } else { Err(()) })
        .await
        .expect("its token was never kept as an ended terminal's");
    (d, token)
}

/// A daemon in `scratch` (keeping at most `ended_at_most` ended terminals'
/// tokens, where given), where Alice runs `api/1` and Kai, an Editor of
/// `api`, starts `api/2`, whose program writes the token it carries to a
/// file and then runs `then`. The daemon, and the token.
async fn kais_terminal_writing_its_token(
    scratch: &Scratch,
    ended_at_most: Option<usize>,
    then: &str,
) -> (Arc<Daemon>, String) {
    let d = daemon(scratch, ended_at_most).await;
    let mut alice = Client::connect(&d, "alice", Grant::Machine).await;
    assert_eq!(alice.create(&scratch.sub("api"), &["/bin/cat"]).await, "api/1");
    let kai_key = DeviceKey::generate().unwrap().public();
    d.trust_member(&kai_key, "kai", d.session_id("api").unwrap(), Role::Editor).await.unwrap();
    let mut kai = trusted(&d, &kai_key).await;
    let file = scratch.0.join("kais-token");
    let program = format!("printf %s \"${TOKEN_VAR}\" > \"$1\"; {then}");
    let argv = ["/bin/sh", "-c", &program, "sh", &file.display().to_string()];
    assert_eq!(kai.start("api", &argv).await, "api/2");
    let token = eventually(WAIT, async || std::fs::read_to_string(&file).ok().filter(|t| t.len() == 32).ok_or(()))
        .await
        .expect("its program never wrote its token");
    (d, token)
}

/// A daemon with a home in `scratch`, as [`homed_daemon_settling`] makes
/// one, keeping at most `ended_at_most` ended terminals' tokens, where
/// given.
async fn daemon(scratch: &Scratch, ended_at_most: Option<usize>) -> Arc<Daemon> {
    let Some(at_most) = ended_at_most else {
        return homed_daemon_settling(scratch, "aaaaaaaaaaaa", Some(SETTLE)).await;
    };
    daemon_of(scratch, "aaaaaaaaaaaa", |config| config.ended_tokens_at_most = Some(at_most)).await
}

/// A daemon of `build` with a home in `scratch`, serving its socket
/// there, as [`homed_daemon_settling`] makes one, its config changed by
/// `configure`.
async fn daemon_of(scratch: &Scratch, build: &str, configure: impl FnOnce(&mut Config)) -> Arc<Daemon> {
    let (home, socket) = (scratch.sub("home"), scratch.socket());
    let mut config = Config::new(Some(home), Some(socket.clone()), version::info(build), Launch::InProcess, Vec::new());
    config.starts_settle_within = Some(SETTLE);
    configure(&mut config);
    let d = Daemon::start(config).await.unwrap();
    tokio::spawn(d.clone().serve_unix(Daemon::bind_unix(&socket).unwrap()));
    d
}

/// What a client run with `token` in its environment (none: no token at
/// all) says once it has asked what `asks` says, or was refused, on the
/// daemon's socket in `scratch`.
async fn called_with(scratch: &Scratch, token: Option<&str>, asks: &str) -> String {
    let mut argv = client_in_terminal(&scratch.socket(), asks);
    let carried = token.map_or_else(|| vec!["-u".to_string(), TOKEN_VAR.into()], |t| vec![format!("{TOKEN_VAR}={t}")]);
    argv.splice(1..1, carried);
    let mut child = tokio::process::Command::new("/bin/sh")
        .args(["-c", "exec \"$@\" 2>&1", "sh"])
        .args(&argv)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut said = String::new();
    let finished = timeout(WAIT, async {
        while !said.contains("ASKED ALL") && !said.contains("is refused") {
            let Some(line) = lines.next_line().await.unwrap() else { break };
            said.push_str(&line);
            said.push('\n');
        }
    })
    .await;
    assert!(finished.is_ok(), "the client never finished asking: {said}");
    said
}
