//! A scratch machine for the contract tests: a home in `/tmp/yori-XXXXXX`,
//! a client that starts its daemon with a clean environment (so it never
//! finds the user manager or the real `yori.slice`), and, on drop, every
//! daemon and holder that home ran stopped, failing test or not.
//!
//! The `yori` they run is built first (`cargo build --workspace --bin
//! yori`, the one the test build made, into the target directory these
//! tests were built in, the binary cargo reports), unless `YORI_BIN` names
//! one: so a stale `target/debug/yori` is never what is tested. The
//! client is given a wrapper around it that counts how often the client
//! started a daemon.
//!
//! Panes stand in for the app's: each keeps its own `yori_vt::Screen`,
//! fed what its attachment says, and grants back what it fed (`fed`).
//! A wait that times out says what it waited for and what it had seen;
//! a failing test's machine prints its daemon's log.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use yori_client::{Attachment, Client, Event, Options, Session, SessionList, Size, Terminal, TerminalId};

pub mod forwarder;
pub mod member;

/// How long any one condition may take: long enough for a terminal's
/// start that starts the machine's holder too, which execs the whole debug
/// binary (about 280 MiB), on a machine paging it in under a full test run
/// (over 5 s seen; the daemon waits up to 60 s for it). A
/// condition met sooner is never waited on longer.
pub const WAIT: Duration = Duration::from_secs(90);

/// The `yori` the daemon runs: `YORI_BIN`, or this workspace's, built now.
/// Built once per test binary.
fn yori() -> PathBuf {
    static YORI: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    YORI.get_or_init(|| match std::env::var_os("YORI_BIN") {
        Some(bin) => Ok(PathBuf::from(bin)),
        None => build_yori(),
    })
    .clone()
    .unwrap_or_else(|e| panic!("{e}"))
}

/// `cargo build --workspace --bin yori` into the target directory this
/// test binary was built in (so it shares the cache), and the binary
/// cargo says it made.
fn build_yori() -> Result<PathBuf, String> {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = std::process::Command::new(&cargo);
    // As every test build asks for it, the whole workspace's features with
    // only `yori` built: the one `just check`'s test build made, so this
    // builds nothing unless the code changed since (docs/engineering/testing.md,
    // "One build").
    build
        .args([
            "build",
            "--quiet",
            "--locked",
            "--workspace",
            "--bin",
            "yori",
            "--message-format=json-render-diagnostics",
        ])
        .current_dir(workspace);
    if !cfg!(debug_assertions) {
        build.arg("--release");
    }
    let exe = std::env::current_exe().map_err(|e| format!("finding this test binary: {e}"))?;
    if let Some(target) = exe.ancestors().skip(1).take(3).find(|d| d.join("CACHEDIR.TAG").is_file()) {
        build.arg("--target-dir").arg(target);
    }
    // Without the variables cargo set for this test (its package's name,
    // folder and the like): a build script that watches them (ring's
    // watches `CARGO_MANIFEST_DIR`) would otherwise see them differ from a
    // plain `cargo build`'s, and this build, then the next one after it,
    // would rebuild ring and everything on it.
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        let set_by_cargo = name.starts_with("CARGO_PKG_")
            || name.starts_with("CARGO_BIN_EXE_")
            || [
                "CARGO_MANIFEST_DIR",
                "CARGO_MANIFEST_PATH",
                "CARGO_MANIFEST_LINKS",
                "CARGO_CRATE_NAME",
                "CARGO_BIN_NAME",
                "CARGO_PRIMARY_PACKAGE",
                "CARGO_TARGET_TMPDIR",
                "CARGO_RUSTC_CURRENT_DIR",
            ]
            .contains(&name.as_ref());
        if set_by_cargo {
            build.env_remove(name.as_ref());
        }
    }
    build.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::inherit());
    let out = build.output().map_err(|e| format!("running {cargo:?} to build yori (or set YORI_BIN): {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`cargo build --workspace --bin yori` failed ({}); set YORI_BIN to test another",
            out.status
        ));
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact")
        .filter_map(|m| m["executable"].as_str().map(PathBuf::from))
        .rfind(|p| p.file_stem().is_some_and(|s| s == "yori"))
        .ok_or_else(|| "`cargo build --workspace --bin yori` didn't report a yori binary".to_string())
}

pub struct Machine {
    root: PathBuf,
    pub home: PathBuf,
    /// The home's `builds/` (a daemon copies its binary there) is a link
    /// to this, on disk under Cargo's test temp dir, not in `/tmp`.
    builds: PathBuf,
    /// The real `yori`, and the wrapper the client is given, which notes
    /// each time it runs in `started` before running it.
    yori: PathBuf,
    wrapper: PathBuf,
    started: PathBuf,
    /// Daemons seen running for this home, stopped on drop if still there.
    daemons: Mutex<Vec<u32>>,
    /// Its daemon listens on this loopback port, the same after a restart
    /// (`keep_port`); until then on one the OS picks each time.
    port: OnceLock<u16>,
    /// Its daemon announces and browses at this stand-in for a LAN, on
    /// loopback (`on_lan`); otherwise nowhere (it listens on loopback only,
    /// which nobody on a LAN could reach, so it never announces).
    lan: Option<std::net::SocketAddr>,
    /// Its daemon's chat relay holds 16 items a chat
    /// ([`yori_daemon::CHAT_BOUNDS_VAR`]; `holding_little`).
    holds_little: bool,
}

impl Machine {
    /// A machine of its own, on the short timers, as this process's client
    /// is ([`yori_proto::timers`]).
    pub fn new() -> Machine {
        yori_proto::timers::use_short();
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let root = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        let home = root.join("home");
        std::fs::create_dir(&home).unwrap();
        // Its daemon listens, once it trusts someone, on loopback only, on a
        // port the OS picks (YORI_TEST_ANY_PORT, below).
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
        let builds = Path::new(env!("CARGO_TARGET_TMPDIR")).join(root.file_name().unwrap());
        std::fs::create_dir_all(&builds).unwrap();
        std::os::unix::fs::symlink(&builds, home.join("builds")).unwrap();
        let yori = yori();
        // Its build's copy, a link to one made once for this process: its
        // daemon finds it checks out, and listens without copying itself.
        let shared =
            yori_daemon::holder::builds::Shared::for_this_process(Path::new(env!("CARGO_TARGET_TMPDIR")), &yori)
                .unwrap_or_else(|e| panic!("{e:#}"));
        shared.place(&home).unwrap();
        let (wrapper, started) = (root.join("yori"), root.join("started"));
        let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\nexec '{}' \"$@\"\n", started.display(), yori.display());
        // Written by another process: a file this one had open for writing
        // could be inherited, for a moment, by a child another test is
        // starting, and running it then fails ("text file busy").
        let mut write = std::process::Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
            .arg(&wrapper)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write as _;
        write.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        assert!(write.wait().unwrap().success(), "writing {}", wrapper.display());
        Machine {
            root,
            home,
            builds,
            yori,
            wrapper,
            started,
            daemons: Mutex::new(Vec::new()),
            port: OnceLock::new(),
            lan: None,
            holds_little: false,
        }
    }

    /// As [`Machine::new`], its network connections ending after 3 s with
    /// nothing heard (a keepalive each second), so a test sees one whose
    /// other end vanished end soon.
    pub fn quick() -> Machine {
        let m = Machine::new();
        let config = "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\nidle_timeout = 3\nkeepalive = 1\n";
        std::fs::write(m.home.join("config.toml"), config).unwrap();
        m
    }

    /// As [`Machine::new`], its daemon's chat relay holding 16 items a
    /// chat, so a device away while a few more are said falls behind.
    pub fn holding_little() -> Machine {
        let mut machine = Machine::new();
        machine.holds_little = true;
        machine
    }

    /// Its daemon's port from now on, kept across its restarts, so a client
    /// of another machine can reach it again after one: the one it listens
    /// on now, which the OS picked (never one picked here and let go, which
    /// anything else could take meanwhile). Its daemon must be listening.
    pub fn keep_port(&self) -> u16 {
        let net: serde_json::Value = serde_json::from_str(&self.yori(&["net", "--json"])).unwrap();
        let at: std::net::SocketAddr =
            net["listening"][0].as_str().expect("its daemon listens").parse().expect("an address");
        let config = std::fs::read_to_string(self.home.join("config.toml")).unwrap();
        let config = config.replacen("[network]\n", &format!("[network]\nport = {}\n", at.port()), 1);
        std::fs::write(self.home.join("config.toml"), config).unwrap();
        self.port.set(at.port()).expect("its port is kept once");
        at.port()
    }

    /// As [`Machine::new`], announcing and browsing at `lan` (a loopback
    /// stand-in for the LAN, as the harness's: never a real one).
    pub fn on_lan(lan: std::net::SocketAddr) -> Machine {
        assert!(lan.ip().is_loopback());
        let mut m = Machine::new();
        m.lan = Some(lan);
        // On the stand-in LAN, and nowhere else.
        std::fs::write(m.home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\n").unwrap();
        m
    }

    /// The environment everything this machine starts gets.
    fn env(&self) -> Vec<(String, String)> {
        let home = self.home.display().to_string();
        let lan = self.lan.map(|l| l.to_string());
        [("HOME", home.as_str()), ("PATH", "/usr/bin:/bin"), ("SHELL", "/bin/sh"), ("USER", "test")]
            .into_iter()
            // A test's daemon, which alone takes the settings below.
            .chain([(yori_daemon::TEST_STARTED_VAR, "1")])
            // A port the OS picks, unless it has one of its own.
            .chain(self.port.get().is_none().then_some(("YORI_TEST_ANY_PORT", "1")))
            .chain(lan.as_deref().map(|l| ("YORI_TEST_LAN", l)))
            .chain(self.holds_little.then_some((yori_daemon::CHAT_BOUNDS_VAR, "small")))
            .chain(yori_proto::timers::pass_on())
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    pub fn options(&self, name: &str) -> Options {
        let mut options = Options::new(&self.home);
        options.name = Some(name.into());
        options.yori = Some(self.wrapper.clone());
        options.env = Some(self.env().into_iter().map(|(k, v)| (k.into(), v.into())).collect());
        options
    }

    /// A client called `name`, starting the daemon if none runs.
    pub async fn connect(&self, name: &str) -> Client {
        let client = within("connecting", Client::connect_with(self.options(name))).await.expect("connected");
        self.note_daemon();
        client
    }

    /// A client called `name` as 0.1.1's is, offering legacy alone, and
    /// so greeted in legacy, starting the daemon if none runs.
    pub async fn connect_as_0_1_1(&self, name: &str) -> Client {
        let connecting = Client::connect_with(self.options(name).offering_legacy_alone());
        let client = within("connecting as 0.1.1", connecting).await.expect("connected");
        self.note_daemon();
        assert_eq!(client.major_for_tests(), Some(yori_proto::major::Major::Legacy), "as 0.1.1's client");
        client
    }

    /// How many times a client ran `yori` (to start a daemon).
    pub fn starts(&self) -> usize {
        std::fs::read_to_string(&self.started).map(|s| s.lines().count()).unwrap_or(0)
    }

    /// The pid of the daemon holding this home's lock, if one does.
    pub fn daemon(&self) -> Option<u32> {
        let file = std::fs::File::open(self.home.join("daemon.lock")).ok()?;
        use std::os::fd::AsRawFd as _;
        // SAFETY: flock on a descriptor we own; closing it lets go.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
            return None;
        }
        let pid: u32 = std::fs::read_to_string(self.home.join("daemon.lock")).ok()?.trim().parse().ok()?;
        platform::command_line(pid).is_some_and(|args| args.contains(" daemon ")).then_some(pid)
    }

    fn note_daemon(&self) {
        if let Some(pid) = self.daemon() {
            let mut daemons = self.daemons.lock().unwrap();
            if !daemons.contains(&pid) {
                daemons.push(pid);
            }
        }
    }

    /// The real `yori args…` on this machine: what it printed. Fails the
    /// test if it fails.
    pub fn yori(&self, args: &[&str]) -> String {
        let out = self.yori_command(args).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "yori {args:?} failed: {said}{}", String::from_utf8_lossy(&out.stderr));
        said
    }

    /// The real `yori args…` on this machine, ready to run as a person
    /// would there (no stdin).
    pub fn yori_command(&self, args: &[&str]) -> std::process::Command {
        let mut command = std::process::Command::new(&self.yori);
        command.args(args).env_clear().envs(self.env()).env("YORI_HOME", &self.home);
        command.stdin(std::process::Stdio::null());
        command
    }

    /// `yori restart` on this machine, as `just install` runs it (the real
    /// `yori`, not the client's wrapper).
    pub fn restart(&self) -> String {
        self.note_daemon();
        let out = std::process::Command::new(&self.yori)
            .arg("restart")
            .env_clear()
            .envs(self.env())
            .env("YORI_HOME", &self.home)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "yori restart failed: {said}");
        self.note_daemon();
        said
    }

    /// Stop this machine's daemon for good, as a crash would (only ever
    /// the daemon this test's machine ran).
    pub fn kill_daemon(&self) -> u32 {
        let pid = self.daemon().expect("a daemon runs");
        kill(pid);
        assert!(platform::exits_within(pid, WAIT), "the daemon {pid} didn't exit");
        pid
    }

    /// Ask this machine's daemon to stop, as its service manager does
    /// (SIGTERM, to it alone: its holders run on), and wait until it has.
    #[cfg(target_os = "linux")]
    pub fn stop_daemon(&self) -> u32 {
        let pid = self.daemon().expect("a daemon runs");
        // SAFETY: kill has no memory effects; only this test's machine's
        // daemon is passed here.
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        assert!(platform::exits_within(pid, WAIT), "the daemon {pid} didn't exit");
        pid
    }

    /// What its daemons logged.
    pub fn log(&self) -> String {
        std::fs::read_to_string(self.home.join("daemon.log")).unwrap_or_default()
    }

    /// The holders running for this home, by their sockets.
    fn holders(&self) -> Vec<u32> {
        let want = format!(" holder --home {} ", self.home.display());
        let Ok(entries) = std::fs::read_dir(self.home.join("holders")) else { return Vec::new() };
        entries
            .filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".sock")?.parse().ok())
            .filter(|&pid| platform::command_line(pid).is_some_and(|a| a.contains(&want)))
            .collect()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // What the daemon was doing, for whoever reads the failure.
            let log = self.log();
            let tail: Vec<&str> = log.lines().rev().take(40).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            eprintln!(
                "daemon of {} (pid {:?}, {} started by the client), daemon.log's last lines:\n{}",
                self.home.display(),
                self.daemon(),
                self.starts(),
                tail.join("\n")
            );
        }
        self.note_daemon();
        let daemon_args = " daemon ";
        let daemons: Vec<u32> = self
            .daemons
            .lock()
            .unwrap()
            .iter()
            .copied()
            .filter(|&pid| platform::command_line(pid).is_some_and(|a| a.contains(daemon_args)))
            .collect();
        let holders = self.holders();
        for &pid in daemons.iter().chain(&holders) {
            kill(pid);
        }
        for pid in daemons.into_iter().chain(holders) {
            platform::exits_within(pid, WAIT);
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.builds);
    }
}

/// SIGKILL `pid` and its group (daemons and holders lead their own).
fn kill(pid: u32) {
    // SAFETY: kill has no memory effects; only processes of this test's
    // scratch home are passed here.
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
        libc::kill(pid as i32, libc::SIGKILL);
    }
}

/// A loopback address nothing answers at, held by this test for as long as
/// the socket lives, so nothing else can take it (never a fixed port).
pub fn nobody_listening() -> std::net::UdpSocket {
    std::net::UdpSocket::bind("127.0.0.1:0").unwrap()
}

/// `f`, or a failure naming `what` after [`WAIT`].
pub async fn within<T>(what: &str, f: impl Future<Output = T>) -> T {
    match tokio::time::timeout(WAIT, f).await {
        Ok(t) => t,
        Err(_) => panic!("timed out after {} s waiting for {what}", WAIT.as_secs()),
    }
}

/// How often [`eventually`] looks again.
pub const POLL: Duration = Duration::from_millis(10);

/// Look at `check` every [`POLL`] until it gives `Ok`, for at most
/// `within`: its value, or once the time is up, what it saw last (`Err`),
/// for the failure to say. It is looked at once more at the deadline, so a
/// slow look never ends the wait early. For what nothing announces; a
/// pane's own events are waited on with [`Pane::until`].
pub async fn eventually<T, S>(within: Duration, mut check: impl AsyncFnMut() -> Result<T, S>) -> Result<T, S> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        match check().await {
            Ok(value) => return Ok(value),
            Err(seen) if tokio::time::Instant::now() >= deadline => return Err(seen),
            Err(_) => tokio::time::sleep(POLL).await,
        }
    }
}

/// `Ok` when `holds`: for a check with nothing to say but whether.
pub fn holds(holds: bool) -> Result<(), ()> {
    if holds { Ok(()) } else { Err(()) }
}

/// Run `f` to its end on this thread, with no runtime of any kind: what an
/// app's own event loop does (winit's isn't tokio).
pub fn block_on<T>(f: impl Future<Output = T>) -> T {
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(t) = f.as_mut().poll(&mut cx) {
            return t;
        }
        std::thread::park();
    }
}

/// The terminal `id` in `sessions`, wherever it is.
pub fn find<'a>(sessions: &'a [Session], id: &TerminalId) -> Option<&'a Terminal> {
    sessions.iter().flat_map(|s| &s.terminals).find(|t| &t.id == id)
}

/// Wait until the list passes `check`; the list then.
pub async fn until_listed(
    list: &mut SessionList,
    what: &str,
    mut check: impl FnMut(&[Session]) -> bool,
) -> Vec<Session> {
    let mut last = list.now();
    if check(&last) {
        return last;
    }
    let waited = tokio::time::timeout(WAIT, async {
        loop {
            let sessions = list.next().await.expect("the client is running");
            if check(&sessions) {
                return sessions;
            }
            last = sessions;
        }
    })
    .await;
    waited.unwrap_or_else(|_| panic!("timed out after {} s waiting for {what}; the list was {last:?}", WAIT.as_secs()))
}

/// An event without its bytes, for failure messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    Redraw,
    Output,
    History,
    Other(Event),
}

/// `seen`, short: runs of the same event counted (`Output ×1500`).
pub fn summary(seen: &[Seen]) -> String {
    let mut runs: Vec<(String, usize)> = Vec::new();
    for s in seen {
        let name = match s {
            Seen::Redraw => "Redraw".to_string(),
            Seen::Output => "Output".to_string(),
            Seen::History => "History".to_string(),
            Seen::Other(e) => format!("{e:?}"),
        };
        match runs.last_mut() {
            Some((last, n)) if *last == name => *n += 1,
            _ => runs.push((name, 1)),
        }
    }
    let said: Vec<String> =
        runs.into_iter().map(|(name, n)| if n == 1 { name } else { format!("{name} ×{n}") }).collect();
    format!("[{}]", said.join(", "))
}

/// A pane: an attachment and the screen it feeds.
pub struct Pane {
    pub attachment: Attachment,
    pub screen: yori_vt::Screen,
    size: Size,
    /// Every event so far, in order.
    pub seen: Vec<Seen>,
    /// The attachment has nothing more to say.
    pub ended: bool,
    /// History was fed to the screen, for the redraw that follows it.
    history: bool,
}

impl Pane {
    pub fn new(attachment: Attachment, size: Size) -> Pane {
        let screen = yori_vt::Screen::new(size.cols, size.rows).unwrap();
        Pane { attachment, screen, size, seen: Vec::new(), ended: false, history: false }
    }

    /// Take in an event: `false` once the attachment has ended.
    pub fn take_in(&mut self, event: Option<Event>) -> bool {
        let Some(event) = event else {
            self.ended = true;
            return false;
        };
        match &event {
            Event::Size { cols, rows } => {
                self.size = Size::new(*cols, *rows);
                self.screen.resize(*cols, *rows).unwrap();
                self.seen.push(Seen::Other(event.clone()));
            }
            Event::History(bytes) => {
                // A fresh screen for the first piece, as the app prepares one.
                if !std::mem::replace(&mut self.history, true) {
                    self.screen = yori_vt::Screen::new(self.size.cols, self.size.rows).unwrap();
                }
                self.screen.feed(bytes);
                self.attachment.fed(bytes.len());
                self.seen.push(Seen::History);
            }
            Event::Redraw(bytes) => {
                if std::mem::take(&mut self.history) {
                    // The history's screen, its rows pushed into its scrollback.
                    self.screen.end_history();
                } else {
                    // A fresh screen at the terminal's size, as the app prepares one.
                    self.screen = yori_vt::Screen::new(self.size.cols, self.size.rows).unwrap();
                }
                self.screen.feed(bytes);
                self.attachment.fed(bytes.len());
                self.seen.push(Seen::Redraw);
            }
            Event::Output(bytes) => {
                self.screen.feed(bytes);
                self.attachment.fed(bytes.len());
                self.seen.push(Seen::Output);
            }
            other => self.seen.push(Seen::Other(other.clone())),
        }
        true
    }

    /// It was told its connection ended and it was reconnecting.
    pub fn seen_reconnecting(&self) -> bool {
        self.seen.iter().any(|s| matches!(s, Seen::Other(Event::Reconnecting)))
    }

    /// What it has seen and shows, for a failure.
    pub fn state(&self) -> String {
        format!("it saw {}; its screen ({:?}):\n{}", summary(&self.seen), self.screen.size(), self.screen.text())
    }

    /// Take in events until `check` passes on one (`true`), or the
    /// attachment ends (`false`); a failure saying so after [`WAIT`].
    async fn take_until(&mut self, what: &str, mut check: impl FnMut(&Pane, &Event) -> bool) -> bool {
        let waited = tokio::time::timeout(WAIT, async {
            loop {
                let event = self.attachment.next().await;
                let passed = event.as_ref().is_some_and(|e| check(self, e));
                if !self.take_in(event) {
                    return false;
                }
                if passed {
                    return true;
                }
            }
        })
        .await;
        match waited {
            Ok(done) => done,
            Err(_) => panic!("timed out after {} s waiting for {what}; {}", WAIT.as_secs(), self.state()),
        }
    }

    /// Take in events until `check` passes on one.
    pub async fn until(&mut self, what: &str, mut check: impl FnMut(&Event) -> bool) {
        if !self.take_until(what, |_, e| check(e)).await {
            panic!("the attachment ended before {what}; {}", self.state());
        }
    }

    /// Take in events until the screen shows `text`.
    pub async fn until_shows(&mut self, text: &str) {
        if self.screen.text().contains(text) {
            return;
        }
        let what = format!("the screen to show {text:?}");
        let shown = tokio::time::timeout(WAIT, async {
            loop {
                let event = self.attachment.next().await;
                if !self.take_in(event) {
                    return false;
                }
                if self.screen.text().contains(text) {
                    return true;
                }
            }
        })
        .await;
        match shown {
            Ok(true) => {}
            Ok(false) => panic!("the attachment ended before {what}; {}", self.state()),
            Err(_) => panic!("timed out after {} s waiting for {what}; {}", WAIT.as_secs(), self.state()),
        }
    }

    /// Take in events until the attachment ends.
    pub async fn until_ended(&mut self) {
        if self.take_until("the attachment to end", |_, _| false).await {
            unreachable!("nothing passes");
        }
    }
}

mod platform {
    use std::time::Duration;

    /// The process's arguments joined by spaces, with a trailing space.
    #[cfg(target_os = "linux")]
    pub fn command_line(pid: u32) -> Option<String> {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let mut args: String = raw.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a) + " ").collect();
        args.truncate(args.trim_end().len());
        args.push(' ');
        Some(args)
    }

    #[cfg(target_os = "macos")]
    pub fn command_line(pid: u32) -> Option<String> {
        let out = std::process::Command::new("/bin/ps").args(["-o", "args=", "-p", &pid.to_string()]).output().ok()?;
        let args = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!args.is_empty()).then(|| format!("{args} "))
    }

    /// Linux: a pidfd becomes readable when the process exits.
    #[cfg(target_os = "linux")]
    pub fn exits_within(pid: u32, within: Duration) -> bool {
        // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
        if fd < 0 {
            return std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        }
        let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let ms = i32::try_from(within.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: one valid pollfd; the fd is ours and closed right after.
        let ready = unsafe { libc::poll(&mut poll, 1, ms) };
        // SAFETY: closing the fd pidfd_open gave us.
        unsafe { libc::close(fd) };
        ready == 1
    }

    /// macOS: kqueue reports NOTE_EXIT; a process already gone is ESRCH.
    #[cfg(target_os = "macos")]
    pub fn exits_within(pid: u32, within: Duration) -> bool {
        // SAFETY: plain kqueue calls on a queue we own and close.
        unsafe {
            let kq = libc::kqueue();
            if kq < 0 {
                return false;
            }
            let change = libc::kevent {
                ident: pid as usize,
                filter: libc::EVFILT_PROC,
                flags: libc::EV_ADD | libc::EV_ONESHOT,
                fflags: libc::NOTE_EXIT,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            let mut event: libc::kevent = std::mem::zeroed();
            let timeout = libc::timespec { tv_sec: within.as_secs() as libc::time_t, tv_nsec: 0 };
            let n = libc::kevent(kq, &change, 1, &mut event, 1, &timeout);
            let gone = std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            libc::close(kq);
            n == 1 || (n < 0 && gone)
        }
    }
}
