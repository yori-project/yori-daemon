//! `yori stop` with real processes: it finds a home's daemon by the lock it
//! holds and the socket it listens and accepts on, signals only that
//! process, once it serves, and says what became of it; terminals keep
//! running in their holders.
//!
//! The daemons that misbehave are stand-ins: this test binary run again
//! ([`a_stand_in_daemon`]), holding the lock, listening, accepting or
//! answering SIGINT as each test asks. Every stand-in is killed on drop,
//! and every wait is for a process, a line or a file, polled to a deadline
//! where nothing announces it. `STOP_WAIT` runs on the short timers.

use crate::restart::{Machine, WAIT, interrupt};
use crate::support::{eventually_blocking, holds};
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// What a stand-in does, read from its environment.
const STAND_IN_VAR: &str = "YORI_TEST_STAND_IN";

/// `yori stop`'s wait, as these tests run it.
fn stop_wait() -> Duration {
    yori_proto::timers::short_env();
    yori_proto::timers::get().stop_wait
}

/// The `yori` these tests run.
fn yori() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_yori"))
}

/// How a `yori stop` ended: its code, what it printed, and how long it took.
struct Stopped {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    took: Duration,
}

impl std::fmt::Debug for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "exit {:?} after {:?}\nstdout: {}\nstderr: {}", self.code, self.took, self.stdout, self.stderr)
    }
}

/// `yori stop` for `m`'s home.
fn stop(m: &Machine) -> Stopped {
    stop_in(m, &m.home)
}

/// `yori stop` with `home` as its `YORI_HOME`.
fn stop_in(m: &Machine, home: &Path) -> Stopped {
    let started = Instant::now();
    let out = m.cmd(&yori()).env("YORI_HOME", home).arg("stop").output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Stopped { code: out.status.code(), stdout: text(&out.stdout), stderr: text(&out.stderr), took: started.elapsed() }
}

/// The lock and socket of `home`, as `yori stop` names them.
fn lock_of(home: &Path) -> String {
    home.join("daemon.lock").display().to_string()
}

fn socket_of(home: &Path) -> String {
    home.join("daemon.sock").display().to_string()
}

/// A stand-in this test started, killed on drop.
struct StandIn(Child);

impl StandIn {
    /// Start a stand-in for `m`'s home doing what `spec` says
    /// ([`a_stand_in_daemon`]), and wait for it to say `ready` (or
    /// `waiting`, for one waiting for the lock).
    fn start(m: &Machine, spec: &str) -> StandIn {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "stop::a_stand_in_daemon", "--ignored", "--nocapture"])
            .env(STAND_IN_VAR, spec)
            .env("YORI_HOME", &m.home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let said = lines.find(|l| l.as_ref().is_ok_and(|l| l == "ready" || l == "waiting"));
        assert!(said.is_some(), "the stand-in ({spec}) ended before it was ready");
        // Nothing more is read: what it prints after is a line or two.
        std::thread::spawn(move || lines.for_each(drop));
        StandIn(child)
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }

    /// Still running: nothing ended it, a SIGINT included (its default
    /// ends a stand-in that has no handler).
    fn is_running(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }

    /// How it ended, waiting for it.
    fn ended(&mut self) -> std::process::ExitStatus {
        self.0.wait().unwrap()
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn with_no_home_nothing_runs_and_no_home_is_made() {
    let m = Machine::new();
    let home = m.home.join("nowhere");
    let stopped = stop_in(&m, &home);
    assert_eq!(stopped.code, Some(0), "{stopped:?}");
    assert_eq!(stopped.stdout, format!("no daemon running in {}\n", home.display()), "{stopped:?}");
    assert!(!home.exists(), "it made the home");
}

#[test]
fn a_home_given_as_a_relative_path_is_said_as_an_absolute_one() {
    let m = Machine::new();
    let out = m.cmd(&yori()).current_dir(&m.home).env("YORI_HOME", "nowhere").arg("stop").output().unwrap();
    let home = m.home.canonicalize().unwrap().join("nowhere");
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        (out.status.code(), said.as_ref()),
        (Some(0), format!("no daemon running in {}\n", home.display()).as_str())
    );
}

#[test]
fn with_no_lock_file_nothing_runs() {
    let m = Machine::new();
    let stopped = stop(&m);
    assert_eq!(stopped.code, Some(0), "{stopped:?}");
    assert_eq!(stopped.stdout, format!("no daemon running in {}\n", m.home.display()), "{stopped:?}");
    assert!(!m.home.join("daemon.lock").exists(), "it made the lock file");
}

#[test]
fn a_free_lock_and_a_dead_daemons_socket_are_nothing_running_and_the_socket_stays() {
    let m = Machine::new();
    std::fs::write(m.home.join("daemon.lock"), "4242\n").unwrap();
    // A socket file nobody listens on any more.
    drop(std::os::unix::net::UnixListener::bind(m.home.join("daemon.sock")).unwrap());
    let stopped = stop(&m);
    assert_eq!(stopped.code, Some(0), "{stopped:?}");
    assert_eq!(stopped.stdout, format!("no daemon running in {}\n", m.home.display()), "{stopped:?}");
    assert!(m.home.join("daemon.sock").exists(), "it removed the socket file");
}

#[test]
fn a_lock_held_with_nothing_listening_is_not_serving_and_nothing_is_signalled() {
    let m = Machine::new();
    let mut holder = StandIn::start(&m, "lock=hold;listen=no");
    let stopped = stop(&m);
    let (home, pid, wait) = (&m.home, holder.pid(), stop_wait().as_secs());
    let said = format!(
        "yori: a daemon holds {} (pid {pid}) but hasn't taken a connection on {} for {wait} s, so nothing was \
         signalled: it may be starting, handing over or stuck (see {}/daemon.log)\n",
        lock_of(home),
        socket_of(home),
        home.display()
    );
    assert_eq!((stopped.code, &stopped.stderr), (Some(1), &said), "{stopped:?}");
    assert!(stopped.took >= stop_wait(), "{stopped:?}");
    assert!(holder.is_running(), "the stand-in was signalled");
}

#[test]
fn a_lock_held_naming_nobody_is_said_so() {
    let m = Machine::new();
    let mut holder = StandIn::start(&m, "lock=blank;listen=no");
    let stopped = stop(&m);
    let said = format!("a daemon holds {} (pid unknown) but hasn't taken a connection", lock_of(&m.home));
    assert!(stopped.code == Some(1) && stopped.stderr.contains(&said), "{stopped:?}");
    assert!(holder.is_running(), "the stand-in was signalled");
}

#[test]
fn a_daemon_that_listens_but_never_accepts_is_not_serving_and_nothing_is_signalled() {
    let m = Machine::new();
    let mut holder = StandIn::start(&m, "lock=hold;listen=yes;accept=never");
    let stopped = stop(&m);
    assert_eq!(stopped.code, Some(1), "{stopped:?}");
    let pid = holder.pid();
    assert!(
        stopped.stderr.contains(&format!("a daemon holds {} (pid {pid}) but hasn't", lock_of(&m.home))),
        "{stopped:?}"
    );
    assert!(stopped.took >= stop_wait(), "{stopped:?}");
    assert!(holder.is_running(), "the stand-in was signalled");
}

#[test]
fn a_starting_daemon_is_signalled_only_once_it_accepts_and_stops_cleanly() {
    let m = Machine::new();
    // It dies of a SIGINT before it accepts, as a daemon still adopting
    // its holders does, and exits 0 on one after.
    let mut starting = StandIn::start(&m, "lock=hold;listen=yes;accept=1000;interrupt=exit");
    let stopped = stop(&m);
    let pid = starting.pid();
    let said = format!(
        "stopped the daemon (pid {pid}); its terminals keep running in their holders, and the next yori command \
         starts a daemon again (an open Yori app does too)\n"
    );
    assert_eq!((stopped.code, &stopped.stdout), (Some(0), &said), "{stopped:?}");
    assert_eq!(starting.ended().code(), Some(0), "it didn't exit by itself: {stopped:?}");
}

#[test]
fn a_daemon_found_serving_near_the_end_of_the_wait_is_still_stopped() {
    let m = Machine::new();
    // It takes the first connection just before the wait ends, and the
    // last check's just after.
    let near_the_end = stop_wait().as_millis() - 300;
    let spec = format!("lock=hold;listen=yes;accept={near_the_end};then=700;interrupt=exit");
    let mut late = StandIn::start(&m, &spec);
    let stopped = stop(&m);
    let said = format!("stopped the daemon (pid {});", late.pid());
    assert!(stopped.code == Some(0) && stopped.stdout.starts_with(&said), "{stopped:?}");
    assert_eq!(late.ended().code(), Some(0), "it didn't exit by itself: {stopped:?}");
}

#[test]
fn a_listener_that_isnt_the_lock_holder_is_refused_and_neither_is_signalled() {
    let m = Machine::new();
    let mut holder = StandIn::start(&m, "lock=hold;listen=no");
    let mut listener = StandIn::start(&m, "lock=none;listen=yes;accept=0");
    let stopped = stop(&m);
    let said = format!(
        "yori: the process listening on {} (pid {}) isn't the one holding {} (pid {}), so nothing was signalled\n",
        socket_of(&m.home),
        listener.pid(),
        lock_of(&m.home),
        holder.pid()
    );
    assert_eq!((stopped.code, &stopped.stderr), (Some(1), &said), "{stopped:?}");
    assert!(stopped.took < stop_wait(), "a disagreement is said at once: {stopped:?}");
    assert!(holder.is_running() && listener.is_running(), "a stand-in was signalled");
}

#[test]
fn a_listener_with_nothing_holding_the_lock_is_refused_and_not_signalled() {
    let m = Machine::new();
    let mut listener = StandIn::start(&m, "lock=none;listen=yes;accept=0");
    let stopped = stop(&m);
    let said = format!(
        "yori: a process (pid {}) listens on {} but nothing holds {}, so nothing was signalled\n",
        listener.pid(),
        socket_of(&m.home),
        lock_of(&m.home)
    );
    assert_eq!((stopped.code, &stopped.stderr), (Some(1), &said), "{stopped:?}");
    assert!(listener.is_running(), "the stand-in was signalled");
}

#[test]
fn a_daemon_that_ignores_sigint_didnt_stop_and_keeps_running() {
    let m = Machine::new();
    let mut stubborn = StandIn::start(&m, "lock=hold;listen=yes;accept=0;interrupt=ignore");
    let stopped = stop(&m);
    let (home, pid, wait) = (m.home.display(), stubborn.pid(), stop_wait().as_secs());
    let said = format!(
        "yori: the daemon (pid {pid}) was asked to stop but still holds {home} {wait} s later (see \
         {home}/daemon.log); kill -KILL {pid} ends it, and its terminals keep running in their holders even so\n"
    );
    assert_eq!((stopped.code, &stopped.stderr), (Some(1), &said), "{stopped:?}");
    assert!(stubborn.is_running(), "it was ended");
}

#[test]
fn a_daemon_that_lets_go_of_the_home_but_lingers_isnt_stopped() {
    let m = Machine::new();
    let mut lingering = StandIn::start(&m, "lock=hold;listen=yes;accept=0;interrupt=let-go");
    let stopped = stop(&m);
    let (home, pid, wait) = (m.home.display(), lingering.pid(), stop_wait().as_secs());
    let said = format!(
        "yori: the daemon (pid {pid}) let go of {home} but its process still runs {wait} s later: a daemon started \
         now may find its holders busy until it exits\n"
    );
    assert_eq!((stopped.code, &stopped.stderr), (Some(1), &said), "{stopped:?}");
    assert!(lingering.is_running(), "it was ended");
}

#[test]
fn a_daemon_that_another_replaced_but_lingers_let_go_and_isnt_said_to_hold_the_home() {
    let m = Machine::new();
    // The first lets go of the lock on SIGINT and runs on; the second takes
    // it meanwhile.
    let mut lingering = StandIn::start(&m, "lock=hold;listen=yes;accept=0;interrupt=let-go");
    let _second = StandIn::start(&m, "lock=wait;listen=no");
    let stopped = stop(&m);
    let (home, pid, wait) = (m.home.display(), lingering.pid(), stop_wait().as_secs());
    let said = format!(
        "yori: the daemon (pid {pid}) let go of {home} but its process still runs {wait} s later: a daemon started \
         now may find its holders busy until it exits\n"
    );
    assert_eq!((stopped.code, &stopped.stderr), (Some(1), &said), "{stopped:?}");
    assert!(lingering.is_running(), "it was ended");
}

#[test]
fn another_daemon_taking_the_home_as_the_first_exits_is_said_at_once() {
    let m = Machine::new();
    // The first lets go of the lock on SIGINT and exits once the second has
    // taken it and written its pid.
    let mut first = StandIn::start(&m, "lock=hold;listen=yes;accept=0;interrupt=hand-on");
    let second = StandIn::start(&m, "lock=wait;listen=no");
    let stopped = stop(&m);
    let said = format!(
        "yori: the daemon (pid {}) stopped, but another (pid {}) already holds {}: something started it again, \
         such as an open Yori app or a service manager\n",
        first.pid(),
        second.pid(),
        m.home.display()
    );
    assert_eq!((stopped.code, &stopped.stderr), (Some(1), &said), "{stopped:?}");
    assert!(stopped.took < stop_wait(), "it waited the wait out: {stopped:?}");
    assert_eq!(first.ended().code(), Some(0));
}

/// A program that prints its pid, then a line a second.
fn ticking() -> Vec<String> {
    let script = "echo pid-$$; n=0; while :; do n=$((n+1)); echo tick-$n; sleep 1; done";
    vec!["/bin/sh".into(), "-c".into(), script.into()]
}

/// Whether process `pid` is running.
fn runs(pid: u32) -> bool {
    // SAFETY: signal 0 only checks; nothing is sent.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_a_real_daemon_keeps_its_terminal_running_in_its_holder() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let daemon = m.children.lock().unwrap()[0].id();
    let mut alice = m.connect().await;
    alice.create("ticks", ticking()).await;
    alice.attach("ticks/1").await;
    alice.until_screen_shows("tick-1").await;
    let screen = alice.screen.text();
    let program: u32 = screen.split("pid-").nth(1).unwrap().lines().next().unwrap().trim().parse().unwrap();
    let holders = m.holders();
    assert_eq!(holders.len(), 1, "{holders:?}");

    let mut stopping = m.cmd(&yori());
    stopping.arg("stop");
    let stopped = tokio::task::spawn_blocking(move || stopping.output().unwrap()).await.unwrap();
    let said = String::from_utf8_lossy(&stopped.stdout);
    assert!(stopped.status.success(), "{said}{}", String::from_utf8_lossy(&stopped.stderr));
    assert_eq!(
        said,
        format!(
            "stopped the daemon (pid {daemon}); its terminals keep running in their holders, and the next yori \
             command starts a daemon again (an open Yori app does too)\n"
        )
    );
    // It exited by itself, 0, not of a signal.
    let ended = m.ended(0);
    assert_eq!(ended.code(), Some(0), "{ended:?}");
    assert!(!m.home.join("daemon.sock").exists(), "its socket stayed");
    assert_eq!(yori_daemon::lock::holder(&m.home), None, "its lock is held");
    assert_eq!(m.holders(), holders, "its holder changed");
    assert!(runs(program), "its program ended");

    // Two at once against the next daemon: both end with it stopped.
    m.start_daemon(&bin);
    let both: Vec<_> = (0..2)
        .map(|_| {
            let mut stopping = m.cmd(&yori());
            stopping.arg("stop");
            std::thread::spawn(move || stopping.output().unwrap())
        })
        .collect();
    for stopping in both {
        let out = stopping.join().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
        assert!(said.starts_with("stopped the daemon (pid ") || said.starts_with("no daemon running in "), "{said}");
    }
    let ended = m.ended(1);
    assert_eq!(ended.code(), Some(0), "{ended:?}");
    assert!(runs(program), "its program ended");
}

/// The SIGINT `yori stop` sends stops a daemon cleanly even before it
/// says it listens: held there until the signal has been sent, it then
/// exits 0 by itself, its socket removed and its lock free, never ended by
/// the signal.
#[test]
fn a_sigint_before_a_daemon_says_it_listens_stops_it_cleanly() {
    let m = Machine::new();
    let bin = m.build(1);
    let holds = m.start_daemon_held(&bin, &[]);
    interrupt(m.children.lock().unwrap()[0].id());
    drop(holds);
    let ended = m.ended(0);
    assert_eq!(ended.code(), Some(0), "{ended:?}");
    assert!(!m.home.join("daemon.sock").exists(), "its socket stayed");
    assert_eq!(yori_daemon::lock::holder(&m.home), None, "its lock is held");
}

/// A daemon started with SIGINT ignored, as whatever started it may
/// leave it, is still stopped by the one `yori stop` sends: it sets SIGINT
/// back to its default action before it blocks it. (Linux queues a blocked
/// signal even if it is ignored, so there the stop works either way and
/// the daemon's own word is checked; macOS discards it.)
#[test]
fn a_daemon_started_with_sigint_ignored_still_stops() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon_ignoring_sigint(&bin);
    #[cfg(target_os = "linux")]
    {
        let daemon = m.children.lock().unwrap()[0].id();
        assert!(!sigint_in(daemon, "SigIgn:"), "the daemon ignores SIGINT");
    }
    let stopped = stop(&m);
    assert_eq!(stopped.code, Some(0), "{stopped:?}");
    let ended = m.ended(0);
    assert_eq!(ended.code(), Some(0), "{ended:?}");
    assert!(!m.home.join("daemon.sock").exists(), "its socket stayed");
}

/// A signal the daemon handles (SIGCHLD, once it has started a holder)
/// never stops it: only a SIGINT does. On Linux `sigwait` never ends for
/// another signal; macOS ends it with no signal, which the daemon tells
/// apart.
#[tokio::test(flavor = "multi_thread")]
async fn a_signal_the_daemon_handles_never_stops_it() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let daemon = m.children.lock().unwrap()[0].id();
    let mut alice = m.connect().await;
    alice.create("first", vec!["/bin/cat".into()]).await;
    for _ in 0..20 {
        // SAFETY: a signal to the daemon this test started and hasn't waited for.
        let sent = unsafe { libc::kill(daemon as libc::pid_t, libc::SIGCHLD) };
        assert_eq!(sent, 0, "{}", std::io::Error::last_os_error());
    }
    alice.create("second", vec!["/bin/cat".into()]).await;
    assert!(m.children.lock().unwrap()[0].try_wait().unwrap().is_none(), "the daemon ended");
    assert!(m.home.join("daemon.sock").exists(), "its socket is gone");
}

/// SIGINT is blocked in the daemon, which takes it only where it acts on
/// it, and in nothing it starts: its holder and the program in a terminal
/// get it as any program does.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn only_the_daemon_blocks_sigint_not_its_holders_or_their_programs() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let daemon = m.children.lock().unwrap()[0].id();
    let mut alice = m.connect().await;
    alice.create("ticks", ticking()).await;
    alice.attach("ticks/1").await;
    alice.until_screen_shows("tick-1").await;
    let program: u32 = crate::restart::number_after(&alice.screen.text(), "pid-").parse().unwrap();
    let holders = m.holders();
    assert_eq!(holders.len(), 1, "{holders:?}");
    assert!(sigint_in(daemon, "SigBlk:"), "the daemon doesn't block SIGINT");
    for (what, pid) in [("its holder", holders[0]), ("the program", program)] {
        assert!(!sigint_in(pid, "SigBlk:"), "{what} (pid {pid}) has SIGINT blocked");
    }
}

/// Whether SIGINT is in process `pid`'s set `field` of
/// `/proc/<pid>/status` (`SigBlk:`, blocked in its main thread; `SigIgn:`,
/// ignored).
#[cfg(target_os = "linux")]
fn sigint_in(pid: u32, field: &str) -> bool {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let mask = status.lines().find_map(|l| l.strip_prefix(field)).unwrap().trim();
    u64::from_str_radix(mask, 16).unwrap() & (1 << (libc::SIGINT - 1)) != 0
}

/// What a daemon wrote in `home` of how it was started, once it has.
fn started_record(home: &Path) -> String {
    let path = home.join("daemon.started");
    eventually_blocking(WAIT, || std::fs::read_to_string(&path).map_err(drop)).unwrap()
}

/// The line `yori stop` adds after the stopped line for a daemon whose
/// record of how it was started says `how` (its second line), as the
/// daemon's own word or as read from its process: `none` gets no line.
fn service_line_for(how: &str) -> String {
    let start = match how.split_once(' ') {
        Some(("unit", unit)) => format!("systemctl --user start {unit} starts it again under that manager"),
        _ if how == "manager" => "start it again through that manager".to_string(),
        _ => panic!("no service line for a daemon started so: {how:?}"),
    };
    format!("it was started by its service manager: {start}\n")
}

/// The second line of a daemon's record of how it was started.
fn how_started(record: &str) -> &str {
    record.lines().nth(1).unwrap_or_default()
}

/// Whether this test runs in a scope, where a daemon's cgroup names no
/// unit.
fn in_a_scope() -> bool {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    cgroup.lines().any(|l| l.starts_with("0::") && l.trim_end().ends_with(".scope"))
}

#[test]
fn a_daemon_says_in_its_home_whether_its_service_manager_started_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let first = m.children.lock().unwrap()[0].id();
    assert_eq!(started_record(&m.home), format!("{first}\nnone\n"));
    let mode = std::fs::metadata(m.home.join("daemon.started")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let stopped = stop(&m);
    assert_eq!(stopped.code, Some(0), "{stopped:?}");
    assert_eq!(stopped.stdout.lines().count(), 1, "a service line for a daemon a person started: {stopped:?}");

    // Started with `--service`, it says its manager did: as the unit its
    // cgroup names, or, in a scope (as a test usually runs), as none it
    // can name.
    m.start_daemon_with(&bin, &["--service"], &[]);
    let service = m.children.lock().unwrap()[1].id();
    let record = started_record(&m.home);
    assert!(record.starts_with(&format!("{service}\n")), "{record:?}");
    let how = how_started(&record);
    assert!(how == "manager" || how.starts_with("unit "), "{record:?}");
    if in_a_scope() {
        assert_eq!(how, "manager", "a scope's daemon named a unit: {record:?}");
    }
    let stopped = stop(&m);
    assert!(stopped.code == Some(0) && stopped.stdout.ends_with(&service_line_for(how)), "{stopped:?}");
}

#[test]
fn a_service_daemons_own_word_comes_first_and_one_that_wrote_none_is_read_from_its_process() {
    let m = Machine::new();
    let bin = m.build(1);
    // Its word, written as a daemon of this build writes it, naming a unit.
    m.start_daemon_with(&bin, &["--service"], &[]);
    let pid = m.children.lock().unwrap()[0].id();
    started_record(&m.home);
    std::fs::write(m.home.join("daemon.started"), format!("{pid}\nunit my-own.service\n")).unwrap();
    let stopped = stop(&m);
    let line = service_line_for("unit my-own.service");
    assert!(stopped.code == Some(0) && stopped.stdout.ends_with(&line), "{stopped:?}");

    // A daemon that wrote nothing (as a release before this one): read
    // from its arguments and its cgroup, it is advised as it would have
    // said itself.
    m.start_daemon_with(&bin, &["--service"], &[]);
    let record = started_record(&m.home);
    std::fs::remove_file(m.home.join("daemon.started")).unwrap();
    let stopped = stop(&m);
    let line = service_line_for(how_started(&record));
    assert!(stopped.code == Some(0) && stopped.stdout.ends_with(&line), "{stopped:?}");
}

/// Not a test: a stand-in daemon the tests here run, doing what
/// [`STAND_IN_VAR`] says, `;`-separated:
/// - `lock=hold` (take the home's lock and write its pid), `wait` (say
///   `waiting`, then wait for the lock and take it), `blank` (lock the
///   file, writing nothing), or `none`;
/// - `listen=yes` (bind `daemon.sock`) or `no`;
/// - `accept=<ms>` (accept after that long, each connection read to its
///   end and closed) or `never`, and `then=<ms>`: how long it waits before
///   each later connection (none if not said);
/// - `interrupt=` what a SIGINT does once it accepts: `die` (as before
///   it accepts: the default), `exit` (exit 0, its socket removed),
///   `ignore` (from the start), `let-go` (let go of the lock and the
///   socket, and run on) or `hand-on` (let go of them, and exit 0 once the
///   lock names another pid).
///
/// It says `ready` once it holds and listens as asked.
#[tokio::test]
#[ignore = "run as a stand-in daemon by the other tests"]
async fn a_stand_in_daemon() {
    let Ok(spec) = std::env::var(STAND_IN_VAR) else { return };
    let home = PathBuf::from(std::env::var("YORI_HOME").unwrap());
    let asked = |key: &str| spec.split(';').find_map(|kv| kv.strip_prefix(&format!("{key}="))).unwrap_or("");
    let interrupt = asked("interrupt");
    if interrupt == "ignore" {
        // SAFETY: setting a signal's disposition to ignore it.
        unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
    }
    let lock = match asked("lock") {
        "hold" => Some(yori_daemon::lock::DaemonLock::try_take(&home).unwrap().expect("the lock is free")),
        "wait" => {
            println!("waiting");
            yori_daemon::lock::DaemonLock::take_within(&home, WAIT, || {}).unwrap()
        }
        "blank" => {
            blank_lock(&home);
            None
        }
        _ => None,
    };
    let listener =
        (asked("listen") == "yes").then(|| tokio::net::UnixListener::bind(home.join("daemon.sock")).unwrap());
    println!("ready");
    let accept_after = asked("accept").parse::<u64>().ok().map(Duration::from_millis);
    let (Some(listener), Some(after)) = (listener, accept_after) else {
        tokio::time::sleep(WAIT).await;
        return;
    };
    tokio::time::sleep(after).await;
    let then = Duration::from_millis(asked("then").parse().unwrap_or(0));
    stand_in_serves(&home, (listener, then), lock, interrupt).await;
}

/// Hold `home`'s lock, writing nothing in it, until this process exits.
fn blank_lock(home: &Path) {
    use std::os::fd::IntoRawFd as _;
    let file = std::fs::OpenOptions::new().create(true).write(true).truncate(true).open(home.join("daemon.lock"));
    let fd = file.unwrap().into_raw_fd();
    // SAFETY: flock on a descriptor this process owns, kept open for good.
    assert_eq!(unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) }, 0);
}

/// A stand-in accepting on `listener` (waiting `then` before each
/// connection after the first) until a SIGINT does what `interrupt` says.
async fn stand_in_serves(
    home: &Path,
    (listener, then): (tokio::net::UnixListener, Duration),
    lock: Option<yori_daemon::lock::DaemonLock>,
    interrupt: &str,
) {
    use tokio::io::AsyncReadExt as _;
    let handled = matches!(interrupt, "exit" | "let-go" | "hand-on");
    let mut sigint =
        handled.then(|| tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).unwrap());
    loop {
        let interrupted = async {
            match &mut sigint {
                Some(s) => s.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            accepted = listener.accept() => {
                let (mut stream, _) = accepted.unwrap();
                let mut sink = Vec::new();
                let _ = stream.read_to_end(&mut sink).await;
                drop(stream);
                tokio::time::sleep(then).await;
            }
            _ = interrupted => break,
        }
    }
    let _ = std::fs::remove_file(home.join("daemon.sock"));
    drop(listener);
    let mine = std::process::id().to_string();
    drop(lock);
    match interrupt {
        "let-go" => tokio::time::sleep(WAIT).await,
        "hand-on" => {
            let named = || std::fs::read_to_string(home.join("daemon.lock")).unwrap_or_default();
            eventually_blocking(WAIT, || holds(!named().trim().is_empty() && named().trim() != mine)).unwrap();
        }
        _ => {}
    }
    std::process::exit(0);
}
