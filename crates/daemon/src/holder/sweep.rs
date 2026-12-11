//! Ending everything a terminal started: a terminal ends with its program, and
//! so does every process the program started, even one that left its session or
//! its process group, or cleared its environment.
//!
//! Each terminal's environment carries a random token
//! ([`TOKEN_VAR`], 128 bits) that its descendants inherit, and its program
//! leads a session of its own ([`Session`]). When the program has exited
//! (or been ended, or its holder died), every process of this user whose
//! environment carries exactly that token, or which is in the program's
//! session, is hung up, then terminated, then killed, with [`GRACE`]
//! between the steps; before each step the processes are looked for
//! again, since they may have forked. Where the terminal has a cgroup of
//! its own, the holder ends that first (`cgroup.kill`) and this is the
//! second pass, for anything that left it.
//!
//! Safety: only processes of the same user (real and effective uid) whose
//! environment holds the exact `YORI_TERMINAL_TOKEN=<token>` entry, or
//! which are alive in the program's session, are ever signalled; never this
//! process, its parent, pid 1, or any pid the caller spares (the daemon,
//! the holders, which run in sessions of their own anyway). A session is
//! never matched once its number leads a new session (a reused pid). On
//! Linux a process is checked and signalled through a pidfd, so a pid
//! reused between the check and the signal is never hit. The scan is
//! bounded ([`MAX_PROCESSES`], [`MAX_ENVIRONMENT`]) and skips any entry it
//! can't read. It blocks (it waits out the grace periods): run it off the
//! async threads.
//!
//! The accepted escape, without a cgroup only: a process that both leaves
//! the terminal's session and clears its environment isn't found; on
//! macOS, nor is one of Apple's own programs that leaves the session (see
//! `platform`). There is no opt-out. Windows (later) puts each terminal's processes in a job
//! object instead.

use anyhow::{Context as _, Result};
use sha2::{Digest as _, Sha256};
use std::io::Read as _;
use std::time::{Duration, Instant};

/// The environment variable that carries a terminal's token, next to
/// `YORI_SESSION`.
pub const TOKEN_VAR: &str = "YORI_TERMINAL_TOKEN";

/// How long the processes found get after a hangup, and again after a
/// terminate, before the next step. Processes that are gone sooner end
/// the wait sooner.
pub const GRACE: Duration = Duration::from_millis(500);

/// How often the processes signalled are checked while waiting.
const POLL: Duration = Duration::from_millis(10);

/// When a scan finds nothing, it is believed only once scans this long
/// after it find nothing either: a process in the middle of an exec reads
/// for a moment as if it had no environment.
const CONFIRM: [Duration; 2] = [Duration::from_millis(30), Duration::from_millis(70)];

/// After the kill, how many more times processes are looked for and
/// killed (each one that forked meanwhile leaves children to find).
const KILL_ROUNDS: usize = 20;

/// The most processes one scan looks at.
pub const MAX_PROCESSES: usize = 1 << 17;

/// The most of a process's environment read (a token past it isn't found).
pub const MAX_ENVIRONMENT: usize = 1 << 20;

/// Bytes in a token (128 bits): 32 hex digits.
const TOKEN_BYTES: usize = 16;

/// A new token, from the system's random source.
pub fn new_token() -> Result<String> {
    let mut bytes = [0u8; TOKEN_BYTES];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .context("reading /dev/urandom for a terminal's token")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether `token` looks like one [`new_token`] makes (anything else, from
/// an untrusted environment, is never searched for).
pub fn is_token(token: &str) -> bool {
    token.len() == 2 * TOKEN_BYTES && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A terminal's token as the sessions file keeps it: its SHA-256, so a
/// file other releases and tools read never holds a token a process
/// could put in its environment to call as the terminal, yet a token
/// found again (its holder's word) is known for that terminal's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenHash(pub [u8; 32]);

impl TokenHash {
    /// The hash of `token`.
    pub fn of(token: &str) -> TokenHash {
        TokenHash(Sha256::digest(token.as_bytes()).into())
    }
}

/// The token in a program's environment, if it has a valid one.
pub fn token_in(env: &[(String, String)]) -> Option<String> {
    env.iter().rev().find(|(k, _)| k == TOKEN_VAR).map(|(_, v)| v.clone()).filter(|v| is_token(v))
}

/// The terminal token process `pid` carries (which terminal
/// a `yori` connecting to the daemon runs in), as the system shows its
/// environment: the first `YORI_TERMINAL_TOKEN` entry, as the process's own
/// `getenv` reads it, if it is one [`new_token`] makes. Only for a process
/// of this user. A process may change its own environment, so this tells
/// which terminal's token it holds, never who it is: a process of this
/// user could hold any (sharing-and-security.md, the threat model).
pub fn token_of(pid: u32) -> Option<String> {
    if !platform::same_user(pid) {
        return None;
    }
    let environment = platform::environment(pid)?;
    token_in_environment(&environment)
}

/// The first `YORI_TERMINAL_TOKEN` entry in `environment` (NUL-separated
/// `KEY=value` entries), if it is a token.
fn token_in_environment(environment: &[u8]) -> Option<String> {
    let prefix = format!("{TOKEN_VAR}=");
    let entry = environment.split(|&b| b == 0).find(|e| e.starts_with(prefix.as_bytes()))?;
    let token = std::str::from_utf8(&entry[prefix.len()..]).ok()?;
    is_token(token).then(|| token.to_string())
}

/// The exact environment entry for `token`.
fn entry(token: &str) -> Vec<u8> {
    format!("{TOKEN_VAR}={token}").into_bytes()
}

/// Does `environment` (NUL-separated `KEY=value` entries) hold exactly `entry`?
fn holds(environment: &[u8], entry: &[u8]) -> bool {
    environment.split(|&b| b == 0).any(|e| e == entry)
}

/// The pids never signalled: this process, its parent, pid 1 and below,
/// and `spare`.
fn spared(pid: u32, spare: &[u32]) -> bool {
    pid <= 1 || pid == std::process::id() || pid == parent() || spare.contains(&pid)
}

fn parent() -> u32 {
    // SAFETY: getppid has no preconditions.
    u32::try_from(unsafe { libc::getppid() }).unwrap_or(0)
}

/// A terminal program's session: the
/// program leads a session of its own (the holder starts it so), whose id
/// is its pid, and everything it starts is in it unless it left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    /// The session id: the program's pid.
    pub id: u32,
    /// When the program (the session's leader) started, as the OS counts
    /// it, if known. A live leader of a session with this id that started
    /// at another time leads a new session that reused the number, and
    /// the session is then never matched.
    pub started: Option<u64>,
}

impl Session {
    /// The session of the program `pid`, which is still running (its start
    /// time is read now).
    pub fn of_program(pid: u32) -> Session {
        Session { id: pid, started: platform::started(pid) }
    }

    /// The session of the program `pid`, which has been waited for: any
    /// leader of a session with its id now is someone else.
    pub fn of_ended_program(pid: u32) -> Session {
        Session { id: pid, started: None }
    }

    /// Process `pid` is in this session, while it is still the program's.
    pub fn has(&self, pid: u32) -> bool {
        self.id > 1 && platform::session_of(pid) == Some(self.id) && self.is_still_the_programs()
    }

    /// Still the program's session: nothing else leads a session of that
    /// id. (While any process is in a session, its id can't be another
    /// process's pid; only a new process with that pid that makes a new
    /// session would lead one of the same number.)
    fn is_still_the_programs(&self) -> bool {
        if self.id <= 1 || platform::session_of(self.id) != Some(self.id) {
            return true; // no leader now: only its members carry that id
        }
        self.started.is_some() && platform::started(self.id) == self.started
    }
}

/// What a sweep looks for: the token in a process's environment, or the
/// program's session, or both.
struct Mark {
    entry: Option<Vec<u8>>,
    session: Option<Session>,
    /// The session is still the program's, as of the last look ([`Mark::find`]
    /// checks again every time: its number may be reused meanwhile).
    session_ok: std::cell::Cell<bool>,
}

impl Mark {
    /// `None` if there is nothing (valid) to look for.
    fn new(token: Option<&str>, session: Option<Session>) -> Option<Mark> {
        let entry = token.filter(|t| is_token(t)).map(entry);
        let session = session.filter(|s| s.id > 1);
        let mark = Mark { entry, session, session_ok: std::cell::Cell::new(false) };
        mark.check_session();
        (mark.entry.is_some() || mark.session_ok.get()).then_some(mark)
    }

    /// Is the session still the program's? Checked before every look.
    fn check_session(&self) {
        self.session_ok.set(self.session.is_some_and(|s| s.is_still_the_programs()));
    }

    /// Is `pid` this user's and marked: carrying the token, or (alive, not
    /// a zombie) in the session while it is still the program's?
    fn holds(&self, pid: u32) -> bool {
        if !platform::same_user(pid) {
            return false;
        }
        let session = self.session.filter(|_| self.session_ok.get()).map(|s| s.id);
        let in_session = session.is_some_and(|s| platform::session_of(pid) == Some(s));
        in_session || self.entry.as_ref().is_some_and(|e| platform::environment(pid).is_some_and(|env| holds(&env, e)))
    }

    /// Every marked process, except the spared ones. Bounded; unreadable
    /// entries are skipped. The session's ownership is checked again first.
    fn find(&self, spare: &[u32]) -> Vec<u32> {
        self.check_session();
        platform::pids().into_iter().filter(|&pid| !spared(pid, spare) && self.holds(pid)).collect()
    }

    /// Signal `pid` if it is still marked (checked through a pidfd on Linux).
    fn signal(&self, pid: u32, signal: libc::c_int) -> bool {
        platform::signal_if(pid, signal, &|p| self.holds(p))
    }
}

/// Every process of this user whose environment carries exactly `token`,
/// except the spared ones (see [`sweep`]). Bounded; unreadable entries are
/// skipped.
pub fn carrying(token: &str, spare: &[u32]) -> Vec<u32> {
    marked(Some(token), None, spare)
}

/// Every process of this user carrying `token` or in `session`, except the
/// spared ones.
pub fn marked(token: Option<&str>, session: Option<Session>, spare: &[u32]) -> Vec<u32> {
    Mark::new(token, session).map(|m| m.find(spare)).unwrap_or_default()
}

/// Those of `pids` that are this user's and carry `token` or are in
/// `session`, as [`marked`] would find them.
pub fn marked_among(token: Option<&str>, session: Option<Session>, pids: &[u32]) -> Vec<u32> {
    let Some(mark) = Mark::new(token, session) else { return Vec::new() };
    pids.iter().copied().filter(|&pid| mark.holds(pid)).collect()
}

/// Every process of this user. Bounded ([`MAX_PROCESSES`]).
pub fn of_this_user() -> Vec<u32> {
    platform::pids().into_iter().filter(|&pid| platform::same_user(pid)).collect()
}

/// End every process carrying `token` (see the module docs).
pub fn sweep(token: &str, spare: &[u32]) -> usize {
    end(Some(token), None, spare)
}

/// End every process of this user carrying `token` or in the program's
/// `session` (see the module docs): hangup, then terminate, then kill,
/// looking for them again before each step. Returns how many distinct
/// processes were signalled; blocks for up to about two [`GRACE`]s plus
/// the kill rounds.
pub fn end(token: Option<&str>, session: Option<Session>, spare: &[u32]) -> usize {
    let Some(mark) = Mark::new(token, session) else { return 0 };
    // Distinct processes, not signals: one may get several.
    let mut signalled = std::collections::BTreeSet::new();
    let find = || found_for_sure(&mark, spare);
    for signal in [libc::SIGHUP, libc::SIGTERM] {
        let found = find();
        if found.is_empty() {
            return signalled.len();
        }
        for &pid in &found {
            // A stopped process only acts on these once it continues.
            if mark.signal(pid, signal) {
                mark.signal(pid, libc::SIGCONT);
                signalled.insert(pid);
            }
        }
        wait_until_gone(&found, &mark, GRACE);
    }
    for _ in 0..KILL_ROUNDS {
        let found = find();
        if found.is_empty() {
            return signalled.len();
        }
        for &pid in &found {
            if mark.signal(pid, libc::SIGKILL) {
                signalled.insert(pid);
            }
        }
        wait_until_gone(&found, &mark, GRACE / 5);
    }
    signalled.len()
}

/// [`Mark::find`], except that an empty scan is believed only once the
/// scans after [`CONFIRM`] are empty too (a process mid-exec is missed by
/// one scan, never by three spread over 100 ms).
fn found_for_sure(mark: &Mark, spare: &[u32]) -> Vec<u32> {
    let mut found = mark.find(spare);
    for wait in CONFIRM {
        if !found.is_empty() {
            break;
        }
        std::thread::sleep(wait);
        found = mark.find(spare);
    }
    found
}

/// Wait up to `within` until none of `pids` is marked any more (it exited;
/// a zombie's environment reads empty, and a zombie is in no session here).
fn wait_until_gone(pids: &[u32], mark: &Mark, within: Duration) {
    let deadline = Instant::now() + within;
    let mut left: Vec<u32> = pids.to_vec();
    loop {
        left.retain(|&pid| mark.holds(pid));
        if left.is_empty() || Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

/// The most of a process's arguments [`arguments`] reads.
pub const MAX_ARGUMENTS: usize = 64 << 10;

/// The arguments process `pid` was started with, at most [`MAX_ARGUMENTS`]
/// bytes of them, read from the OS as the sweep reads environments; `None`
/// if they can't be read. For a reader outside the sweep: `yori stop`
/// looks for `--service` in a daemon's.
pub fn arguments(pid: u32) -> Option<Vec<String>> {
    let bytes = platform::arguments(pid)?;
    let mut args: Vec<String> = bytes.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    // The last argument ends with a NUL too.
    if args.last().is_some_and(String::is_empty) {
        args.pop();
    }
    Some(args)
}

/// The real uid of process `pid`, if it can be read: who it runs as, for
/// the kernel's rule on who may signal it.
pub fn real_uid(pid: u32) -> Option<u32> {
    platform::uids(pid).map(|(real, _)| real)
}

/// When process `pid` started, as the OS counts it (two reads of one
/// process agree; a pid reused since reads another), if it is running.
pub fn started(pid: u32) -> Option<u64> {
    platform::started(pid)
}

fn my_uid() -> libc::uid_t {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

/// The session `pid` is in, unless it is a zombie (or gone).
fn session_id(pid: u32) -> Option<u32> {
    let raw = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: getsid has no memory effects; -1 if there is no such process.
    let sid = unsafe { libc::getsid(raw) };
    u32::try_from(sid).ok()
}

#[cfg(target_os = "linux")]
#[path = "sweep/platform_linux.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "sweep/platform_macos.rs"]
mod platform;

pub mod program_token;

#[cfg(test)]
mod tests;
