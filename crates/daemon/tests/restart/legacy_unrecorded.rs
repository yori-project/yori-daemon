//! A terminal of a holder of legacy that no record names (one whose start
//! a hand-over from 0.1.1 overtook, say). Its holder never says its
//! program's token, so the daemon reads it from the program's environment
//! and rebuilds the record from it; with none to be had, a call from the
//! program's Unix session is refused. A call from it is never taken for
//! the owner's. A program whose environment reads as none at first (one
//! in the middle of an exec) is read again; one that carries none has its
//! token read from another process of its session.

use super::*;
use crate::orchestrate::client_in_terminal;
use std::os::unix::process::CommandExt as _;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};

/// What a [`Program`] starts first: nothing, or another process of its
/// session, which runs until the session is ended.
const ALONE: &str = "";
const WITH_ANOTHER: &str = "tail -f /dev/null >/dev/null & ";

#[tokio::test(flavor = "multi_thread")]
async fn a_legacy_terminal_with_no_record_is_known_by_the_token_its_program_carries() {
    known_by_its_token(ALONE, 0).await;
}

/// The program's environment reads as none twice, as one in the middle of
/// an exec does: it is read again, and its token known.
#[tokio::test(flavor = "multi_thread")]
async fn a_legacy_programs_environment_read_as_none_at_first_is_read_again() {
    known_by_its_token(ALONE, 2).await;
}

/// The program's own environment never shows its token (as one that
/// cleared it): another process of its Unix session that carries it tells it.
#[tokio::test(flavor = "multi_thread")]
async fn a_legacy_programs_token_is_read_from_its_session_when_it_shows_none() {
    known_by_its_token(WITH_ANOTHER, 3).await;
}

/// A program carrying a token of its own, which first runs `before`, is
/// adopted with no record, the first `reads_missed` reads of its own
/// environment reading as none: its record is rebuilt from that token,
/// started by nobody known, and a call from it is refused as such. The
/// token is fresh, never a fixed one: a daemon of any test running at the
/// same time ends every process carrying a token its records name once
/// their holder is gone.
async fn known_by_its_token(before: &str, reads_missed: usize) {
    let (scratch, token) = (Scratch::new(), yori_daemon::holder::sweep::new_token().unwrap());
    let home = scratch.0.as_path();
    let mut program = Program::waiting(home, Some(&token), before).await;
    let _d = adopted_with(home, &program, reads_missed).await;
    let rebuilt = eventually(WAIT, async || {
        let (records, _) = state::load_terminals(home).unwrap().value().unwrap();
        let found = records.records.into_iter().find(|r| r.token == token).map(|r| r.starter);
        found.ok_or(())
    })
    .await;
    assert_eq!(rebuilt, Ok(yori_daemon::RecordedStarter::Unknown), "its record, from its program's token");
    let said = program.asked().await;
    assert!(said.contains("nothing says who started old/1, the terminal this runs in, so a call from inside it is refused; run it from another terminal"), "let in: {said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_legacy_terminal_with_no_record_and_no_token_has_calls_from_its_session_refused() {
    let home = Scratch::new();
    let mut program = Program::waiting(&home.0, None, ALONE).await;
    let _d = adopted_with(&home.0, &program, 0).await;

    let said = program.asked().await;
    let refused = "nothing says who started the terminal this runs in, so a call from inside it is refused; run it from \
                   another terminal";
    assert!(said.contains(refused), "let in: {said}");
}

/// A daemon in `home`, serving its socket there, that has adopted a
/// holder of legacy whose one terminal, `old/1`, runs `program`, with no
/// record of it, the first `reads_missed` reads of the program's own
/// environment reading as none.
async fn adopted_with(home: &Path, program: &Program, reads_missed: usize) -> Arc<Daemon> {
    std::fs::create_dir_all(home.join("holders")).unwrap();
    let listener = tokio::net::UnixListener::bind(home.join("holders").join("4343.sock")).unwrap();
    let (said, _heard) = tokio::sync::mpsc::unbounded_channel();
    let serving = legacy_holder::serve_program(listener, legacy::REVISION, "old/1".into(), program.pid, said);
    tokio::spawn(serving);
    let mut config = Config::new(Some(home.into()), None, build("aaaaaaaaaaaa"), Launch::InProcess, Vec::new());
    config.program_reads_missed = reads_missed;
    let d = started(config).await;
    tokio::spawn(d.clone().serve_unix(Daemon::bind_unix(&socket_in(home)).unwrap()));
    let mut alice = Client::connect(&d).await;
    assert_eq!(listed(&mut alice).await.len(), 1, "its terminal wasn't adopted");
    d
}

/// The daemon's socket in `home`.
fn socket_in(home: &Path) -> PathBuf {
    home.join("d.sock")
}

/// A program as a holder runs one: leading a Unix session of its own,
/// with `token` in its environment or no token at all. Once it reads a
/// line, it becomes a client of the daemon in `home` asking who it is.
/// It is given out once it says it is waiting: until its program runs,
/// its environment may read as none at all (a spawn returns as the exec
/// passes the point of no return, before the new environment is set).
/// It first runs `before` ([`ALONE`], [`WITH_ANOTHER`]); its whole
/// session is ended when it is dropped.
struct Program {
    pid: u32,
    _child: Child,
    stdin: ChildStdin,
    said: Lines<BufReader<ChildStdout>>,
}

impl Program {
    async fn waiting(home: &Path, token: Option<&str>, before: &str) -> Program {
        let mut command = std::process::Command::new("/bin/sh");
        let script = format!("{before}echo WAITING; read x; exec \"$@\" 2>&1");
        command.args(["-c", &script, "sh"]).args(client_in_terminal(&socket_in(home), "caller"));
        command.env_remove(yori_daemon::holder::sweep::TOKEN_VAR);
        if let Some(token) = token {
            command.env(yori_daemon::holder::sweep::TOKEN_VAR, token);
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        // SAFETY: setsid is async-signal-safe and touches no memory.
        unsafe {
            command.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
        let mut child = tokio::process::Command::from(command).kill_on_drop(true).spawn().unwrap();
        let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let mut said = BufReader::new(stdout).lines();
        let first = timeout(WAIT, said.next_line()).await.expect("it never said it is waiting").unwrap();
        assert_eq!(first.as_deref(), Some("WAITING"));
        Program { pid: child.id().unwrap(), _child: child, stdin, said }
    }

    /// It asks: what it says, once it asked all it asks or was refused.
    async fn asked(&mut self) -> String {
        self.stdin.write_all(b"\n").await.unwrap();
        let mut said = String::new();
        let finished = timeout(WAIT, async {
            while !said.contains("ASKED ALL") && !said.contains("is refused") {
                let Some(line) = self.said.next_line().await.unwrap() else { break };
                said.push_str(&line);
                said.push('\n');
            }
        })
        .await;
        assert!(finished.is_ok(), "it never finished asking: {said}");
        said
    }
}

impl Drop for Program {
    /// Its whole session ends with it: it leads its own process group too.
    fn drop(&mut self) {
        let group = -libc::pid_t::try_from(self.pid).expect("a pid");
        // SAFETY: kill has no memory effects; the group is the program's own.
        unsafe { libc::kill(group, libc::SIGKILL) };
    }
}
