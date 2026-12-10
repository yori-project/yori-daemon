//! Built-in limits with real holder processes: with a systemd user manager,
//! each terminal runs in a cgroup of its own with a process cap, every holder
//! runs in one slice whose memory is capped, and ending a terminal ends its
//! whole cgroup, even processes that keep forking under new pids; and
//! `yori holders` says what the daemon left as it is.
//!
//! Each test makes its own slice, `yori_tests-<random>.slice` (never the
//! real `yori.slice`), with its own caps, and stops and reverts it when it
//! ends, which also ends its holders. Every cap here is tiny and every
//! loop bounded: nothing here floods the machine. Without a user manager
//! (macOS, a container, a clean environment) the tests say so and pass;
//! the fallback is covered by crates/daemon/tests/restart.rs and below.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::{eventually, eventually_blocking, holds};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;
use yori_daemon::holder::builds::Shared;
use yori_daemon::holder::sweep;
use yori_daemon::platform::limits::{SLICE_VAR, Systemd};
use yori_daemon::{Config, Daemon, Launch};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, ServerMsg};

use crate::support;

/// How long a condition may take: a daemon, a holder or a program start
/// on a loaded machine is given a minute (testing.md, Sharing the machine).
const WAIT: Duration = Duration::from_secs(60);

/// A scratch home under `/tmp/yori-*`, whose `builds/` (links to one copy of
/// the binary, about 100 MB in a debug build) is on disk under Cargo's test temp dir, and a slice of its
/// own: both removed on drop, the slice stopped (ending what runs in it)
/// and its runtime settings reverted.
struct Machine {
    home: PathBuf,
    bins: PathBuf,
    slice: String,
    systemd: Result<Systemd, String>,
    daemon: Option<(Arc<Daemon>, tokio::task::JoinHandle<()>)>,
}

impl Machine {
    /// `None` (and says why) without a systemd user manager.
    fn new() -> Option<Machine> {
        let m = Machine::with(false);
        if let Err(why) = &m.systemd {
            eprintln!("skipped: no systemd user manager ({why})");
            return None;
        }
        Some(m)
    }

    /// A machine whose daemon finds no systemd user manager: its
    /// `XDG_RUNTIME_DIR` is an empty directory.
    fn without_systemd() -> Machine {
        Machine::with(true)
    }

    fn with(empty_runtime_dir: bool) -> Machine {
        // Its daemon, in this process, and its holders on the short timers.
        yori_proto::timers::use_short();
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        // Never on a LAN: no announcing, no looking; and,
        // should it ever trust someone, on loopback only, on a port the OS
        // picks ([`yori_daemon::ANY_PORT_VAR`]), never the real 4710.
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
        let name = home.file_name().unwrap().to_string_lossy().replace("yori-", "");
        let slice = format!("yori_tests-{name}.slice");
        let empty = home.join("runtime");
        std::fs::create_dir(&empty).unwrap();
        let env_slice = slice.clone();
        let systemd = Systemd::find(|k| match k {
            SLICE_VAR => Some(env_slice.clone().into()),
            "XDG_RUNTIME_DIR" if empty_runtime_dir => Some(empty.clone().into()),
            _ => std::env::var_os(k),
        });
        let bins = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("limits-{name}"));
        std::fs::create_dir_all(&bins).unwrap();
        std::os::unix::fs::symlink(&bins, home.join("builds")).unwrap();
        Machine { home, bins, slice, systemd, daemon: None }
    }

    fn systemctl(&self, args: &[&str]) -> String {
        let out = std::process::Command::new("systemctl").arg("--user").args(args).output().unwrap();
        assert!(out.status.success(), "systemctl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Cap the slice itself (a user's own settings, which Yori must keep).
    fn set_slice(&self, props: &[&str]) {
        let mut args = vec!["set-property", "--runtime", self.slice.as_str()];
        args.extend_from_slice(props);
        self.systemctl(&args);
    }

    /// Start a daemon in this process whose holders are real `yori holder`
    /// processes in scopes of the slice, each terminal capped at `cap`.
    async fn start(&mut self, cap: u32) {
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_yori"));
        // Its build's copy is a link to one made once for this process.
        let (home, from) = (self.home.clone(), exe.clone());
        let build = tokio::task::spawn_blocking(move || {
            let shared = Shared::for_this_process(Path::new(env!("CARGO_TARGET_TMPDIR")), &from)?;
            shared.place(&home).map(|()| shared.build().clone())
        })
        .await
        .unwrap()
        .unwrap();
        let socket = self.home.join("daemon.sock");
        let mut config = Config::new(
            Some(self.home.clone()),
            Some(socket.clone()),
            build,
            Launch::Process { exe },
            yori_client::session_chat::file_kinds(),
        );
        // This process has the real runtime folder: puts stay in the home.
        config.places.put = self.home.clone();
        config.limits.process_cap = cap;
        config.limits.systemd = self.systemd.clone();
        config.any_port = true;
        let listener = Daemon::bind_unix(&socket).unwrap();
        let daemon = Daemon::start(config).await.unwrap();
        let serving = tokio::spawn({
            let daemon = daemon.clone();
            async move {
                let _ = daemon.serve_unix(listener).await;
            }
        });
        self.daemon = Some((daemon, serving));
    }

    async fn connect(&self) -> Client {
        Client::connect(&self.home.join("daemon.sock")).await
    }

    /// `yori holders`, from the real command line.
    fn holders(&self) -> String {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_yori"))
            .arg("holders")
            .env_clear()
            .envs([yori_proto::timers::short_env()])
            .env("YORI_HOME", &self.home)
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{said}");
        said
    }

    /// `yori holders` until it says `what` (a holder tells the daemon in a moment).
    async fn holders_until(&self, what: &str) -> String {
        let deadline = Instant::now() + WAIT;
        let mut pause = Duration::from_millis(10);
        loop {
            let said = self.holders();
            if said.contains(what) {
                return said;
            }
            assert!(Instant::now() < deadline, "`yori holders` never said {what:?}: {said}");
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(Duration::from_millis(200));
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        if let Some((daemon, serving)) = self.daemon.take() {
            serving.abort();
            // Nothing is written in the home while it is removed below.
            daemon.stop_writing();
        }
        if self.systemd.is_ok() {
            // Ends every holder and program still in it: killed first, so
            // stopping never waits out a stop timeout. The revert never
            // reloads the user manager (testing.md, Safety).
            for args in [["kill", "--signal=KILL"].as_slice(), &["stop"], &["--no-reload", "revert"]] {
                let _ = std::process::Command::new("systemctl")
                    .arg("--user")
                    .args(args)
                    .arg(&self.slice)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            }
        }
        // Holders started without a scope: each `yori holder --home <this home>`.
        let want = format!(" holder --home {} ", self.home.display());
        for entry in std::fs::read_dir(self.home.join("holders")).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(pid) = name.strip_suffix(".sock").and_then(|p| p.parse::<i32>().ok()) else { continue };
            let args = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let args = String::from_utf8_lossy(&args).replace('\0', " ");
            if args.contains(&want) {
                // SAFETY: kill has no memory effects; the pid is this test's holder.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
        let _ = std::fs::remove_dir_all(&self.home);
        let _ = std::fs::remove_dir_all(&self.bins);
    }
}

struct Client {
    rd: proto::Reader<OwnedReadHalf>,
    wr: proto::Writer<OwnedWriteHalf>,
    screen: yori_vt::Screen,
    /// The daemon's home: each session starts in a folder there named
    /// as the test calls it, so the session takes that name.
    home: PathBuf,
    /// The channel of the terminal attached last.
    channel: Option<u16>,
}

impl Client {
    async fn connect(socket: &Path) -> Client {
        let (r, w) = tokio::net::UnixStream::connect(socket).await.unwrap().into_split();
        let mut c = Client {
            rd: proto::reader(r),
            wr: proto::writer(w),
            screen: yori_vt::Screen::new(80, 24).unwrap(),
            home: socket.parent().unwrap().to_path_buf(),
            channel: None,
        };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: "test".into() }).await.unwrap();
        assert!(matches!(proto::recv_greeting(&mut c.rd).await.unwrap(), Some(Greeting::Welcome(_))));
        c
    }

    /// Send `msg`: a request on channel 0, anything else on the channel of
    /// the terminal attached last.
    async fn send(&mut self, msg: ClientMsg) {
        let channel = if msg.is_request() { 0 } else { self.channel.expect("attach a terminal first") };
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    /// The next message, granting back the credit of what it shows.
    async fn next(&mut self) -> ServerMsg {
        let (channel, msg) =
            timeout(WAIT, proto::recv_on(&mut self.rd)).await.expect("timed out").unwrap().expect("hung up");
        match &msg {
            ServerMsg::Attached { screen, cols, rows, .. } => {
                self.channel = Some(channel);
                self.screen = yori_vt::Screen::new(*cols, *rows).unwrap();
                self.screen.feed(screen);
            }
            ServerMsg::Output(b) => self.screen.feed(b),
            ServerMsg::Screen(b) => {
                let (cols, rows) = self.screen.size();
                self.screen = yori_vt::Screen::new(cols, rows).unwrap();
                self.screen.feed(b);
            }
            _ => {}
        }
        if msg.credited() > 0 {
            let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
            proto::send_on(&mut self.wr, channel, &credit).await.unwrap();
        }
        msg
    }

    async fn reply(&mut self) -> ServerMsg {
        loop {
            match self.next().await {
                news if news.is_owners_news() => {}
                ServerMsg::Output(_)
                | ServerMsg::Screen(_)
                | ServerMsg::Presence(_)
                | ServerMsg::ControlMoved(_)
                | ServerMsg::AccessChanged
                | ServerMsg::HistoryAdded { .. }
                | ServerMsg::Notice(_)
                | ServerMsg::ScreenApproximate
                | ServerMsg::Done { .. } => {}
                other => return other,
            }
        }
    }

    /// Start `script` (by `/bin/sh -c`) in a terminal called `name` and attach to it.
    async fn start(&mut self, name: &str, script: &str) {
        let command = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
        let folder = self.home.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let cwd = Some(folder.display().to_string());
        self.send(ClientMsg::Create {
            id: 0,
            name: None,
            command,
            cwd,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
        assert_eq!(self.reply().await, ServerMsg::Created { id: 0, terminal: format!("{name}/1") });
        self.send(ClientMsg::Attach { id: 0, terminal: name.into(), cols: 80, rows: 24 }).await;
        assert!(matches!(self.reply().await, ServerMsg::Attached { .. }));
    }

    async fn until_screen_shows(&mut self, text: &str) {
        while !self.screen.text().contains(text) {
            self.next().await;
        }
    }

    async fn limits(&mut self) -> yori_proto::LimitsStatus {
        self.send(ClientMsg::Status { id: 0 }).await;
        match self.reply().await {
            ServerMsg::Status { limits, .. } => limits,
            other => panic!("expected Status, got {other:?}"),
        }
    }

    /// End the attached terminal `name` and wait for its exit: by then
    /// everything it started has ended.
    async fn end(&mut self, name: &str) {
        self.send(ClientMsg::Kill { id: 0, terminal: name.into() }).await;
        loop {
            if let ServerMsg::Exited { .. } = self.next().await {
                return;
            }
        }
    }
}

/// The token a terminal printed as `token-<hex>-end`.
fn token(screen: &str) -> String {
    let token: String =
        screen.split("token-").nth(1).unwrap_or_default().chars().take_while(char::is_ascii_hexdigit).collect();
    assert!(sweep::is_token(&token), "{token:?} in {screen:?}");
    token
}

/// The scope of the holder `pid`: it runs in `<slice>/yori-holder-….scope/holder`.
fn scope_of(pid: u32) -> PathBuf {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
    let path = text.lines().find_map(|l| l.strip_prefix("0::")).unwrap().trim();
    let own = Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/'));
    assert!(own.ends_with("holder"), "{}", own.display());
    own.parent().unwrap().to_path_buf()
}

/// The cgroup of terminal `id` in the holder `pid`'s scope: `terminal-<id>-<random>`.
fn terminal_cgroup(holder: u32, id: u64) -> Option<PathBuf> {
    let prefix = format!("terminal-{id}-");
    std::fs::read_dir(scope_of(holder))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with(&prefix))
}

/// The name of the program `pid` runs: `/proc` on Linux, `ps` elsewhere
/// (macOS has no `/proc`; its `ps` may print a path, so take the last part).
fn comm_of(pid: i32) -> String {
    if cfg!(target_os = "linux") {
        return std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default().trim().to_string();
    }
    let out = std::process::Command::new("ps").args(["-o", "comm=", "-p", &pid.to_string()]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.trim().rsplit('/').next().unwrap_or_default().to_string()
}

/// Wait until `pid` runs `comm` (it has exec'd, with its traps set).
async fn until_it_runs(pid: i32, comm: &str) {
    let runs = eventually(WAIT, async || {
        let now = comm_of(pid);
        if now == comm { Ok(()) } else { Err(now) }
    });
    runs.await.unwrap_or_else(|now| panic!("{pid} never ran {comm}: it runs {now:?}"));
}

/// Wait until `pid` is gone; false if it still runs after `within`.
async fn gone_within(pid: i32, within: Duration) -> bool {
    // SAFETY: signal 0 only checks that a process exists.
    eventually(within, async || holds(unsafe { libc::kill(pid, 0) } != 0)).await.is_ok()
}

/// Kills a process a test started, by pid, when the test ends.
struct KillOnDrop(i32);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        // SAFETY: a signal to a process this test's terminal started.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

/// The pids whose command line mentions `what`.
fn running(what: &str) -> Vec<i32> {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| {
            let args = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            String::from_utf8_lossy(&args).contains(what)
        })
        .collect()
}

/// The slice directory of the holder `pid` (its scope's parent).
fn slice_of(pid: u32) -> PathBuf {
    scope_of(pid).parent().unwrap().to_path_buf()
}

fn ram() -> u64 {
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap();
    let kb: u64 = meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|v| v.trim().strip_suffix("kB"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    kb * 1024
}

/// Kill whatever still carries `token` when a test ends, pass or fail.
struct SweepOnDrop(String);

impl Drop for SweepOnDrop {
    fn drop(&mut self) {
        sweep::sweep(&self.0, &[]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_stops_at_its_process_cap_and_ending_it_ends_every_process() {
    let Some(mut m) = Machine::new() else { return };
    // The test's own safety net, and a user's own setting Yori must keep.
    m.set_slice(&["TasksMax=1024", "MemoryMax=2G"]);
    m.start(32).await;
    let mut alice = m.connect().await;
    // A bounded loop: at most 100 `sleep 30`, from a shell of its own
    // (dash gives up at the first fork that fails), then only builtins.
    let script = "/bin/sh -c 'i=0; while [ $i -lt 100 ]; do sleep 30 & i=$((i+1)); echo started-$i; done; echo all-started'; \
                  echo spawner-ended token-$YORI_TERMINAL_TOKEN-done; exec cat";
    alice.start("forks", script).await;
    alice.until_screen_shows("-done").await;
    let screen = alice.screen.text();
    let token = token(&screen);
    let _cleanup = SweepOnDrop(token.clone());
    assert!(!screen.contains("all-started") && screen.contains("fork"), "forks beyond the cap must fail: {screen}");
    let running = sweep::carrying(&token, &[]);
    assert!((2..=32).contains(&running.len()), "{} processes: {running:?}", running.len());

    let said = m.holders_until("hit its process cap").await;
    assert!(
        said.contains("terminal forks/1: at most 32 processes and threads, in its own cgroup; hit its process cap"),
        "{said}"
    );
    assert!(said.contains(&format!("memory guard: everything in {} at most 2.0 GiB", m.slice)), "{said}");
    let limits = alice.limits().await;
    let t = limits.terminals.iter().find(|t| t.name == "forks/1").unwrap();
    assert!(t.hit && t.cap == Some(yori_proto::ProcessCap::Cgroup { max: 32 }), "{t:?}");

    // The user's own MemoryMax is kept, not replaced by 80% of RAM.
    let holder = limits.holders[0].pid.unwrap();
    let slice = slice_of(holder);
    assert_eq!(std::fs::read_to_string(slice.join("memory.max")).unwrap().trim(), (2u64 << 30).to_string());
    let cgroup = terminal_cgroup(holder, 1).expect("terminal 1's cgroup");

    alice.end("forks").await;
    let left = sweep::carrying(&token, &[]);
    assert!(left.is_empty(), "still running after the terminal ended: {left:?}");
    assert!(!cgroup.exists(), "its cgroup is removed");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_slice_gets_its_memory_guard_when_nothing_set_one() {
    let Some(mut m) = Machine::new() else { return };
    m.set_slice(&["TasksMax=1024"]);
    m.start(yori_daemon::platform::limits::PROCESS_CAP).await;
    let mut alice = m.connect().await;
    alice.start("quiet", "echo up-and-running; exec cat").await;
    alice.until_screen_shows("up-and-running").await;
    let limits = alice.limits().await;
    let holder = limits.holders[0].pid.unwrap();
    let max: u64 = std::fs::read_to_string(slice_of(holder).join("memory.max")).unwrap().trim().parse().unwrap();
    let want = ram() / 100 * 80;
    assert!(max.abs_diff(want) < want / 100, "memory.max {max}, 80% of RAM is {want}");
    let said = m.holders();
    assert!(said.contains("(80% of this machine's"), "{said}");
    assert!(said.contains("each new terminal at most 4096 processes and threads, in its own cgroup"), "{said}");
    alice.end("quiet").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_memory_max_you_set_yourself_is_kept_even_infinity() {
    let Some(mut m) = Machine::new() else { return };
    // The user's own `systemctl --user set-property --runtime … MemoryMax=infinity`.
    m.set_slice(&["TasksMax=1024", "MemoryMax=infinity"]);
    m.start(yori_daemon::platform::limits::PROCESS_CAP).await;
    let mut alice = m.connect().await;
    alice.start("quiet", "echo up-and-running; exec cat").await;
    alice.until_screen_shows("up-and-running").await;
    let limits = alice.limits().await;
    let holder = limits.holders[0].pid.unwrap();
    let max = std::fs::read_to_string(slice_of(holder).join("memory.max")).unwrap();
    assert_eq!(max.trim(), "max", "no 80% over the user's own infinity");
    let want = format!("your own MemoryMax=infinity for {} is kept", m.slice);
    assert!(matches!(&limits.memory, yori_proto::MemoryGuard::None { why } if *why == want), "{:?}", limits.memory);
    let said = m.holders();
    assert!(said.contains(&format!("no memory guard ({want})")), "{said}");
    let own = m.systemctl(&["show", m.slice.as_str(), "--property=MemoryMax", "--value"]);
    assert_eq!(own, "infinity", "the setting itself is left alone");
    alice.end("quiet").await;
}

/// A chain of processes that each start one successor and exit (each lives
/// about 20 ms), ignoring hangup and terminate, each in a new session with
/// a cleared environment: no token, no session and a new pid every moment.
/// Only the cgroup ends it, or the chain itself once the clock passes `$3`
/// (bounded by time, not generations, so a slow machine's generations
/// can't run it out first), saying so in `$2.ran-out`.
const CHAIN: &str = r#"trap '' HUP TERM
g=$1
echo "$g" > "$2"
if [ "$(/bin/date +%s)" -ge "$3" ]; then echo "$g" > "$2.ran-out"; exit 0; fi
/bin/sleep 0.02
/usr/bin/env -i /usr/bin/setsid /bin/sh "$0" $((g + 1)) "$2" "$3" </dev/null >/dev/null 2>&1 &
"#;

#[tokio::test(flavor = "multi_thread")]
async fn ending_a_terminal_ends_a_process_chain_that_keeps_forking() {
    let Some(mut m) = Machine::new() else { return };
    m.set_slice(&["TasksMax=1024", "MemoryMax=2G"]);
    m.start(64).await;
    let chain = m.home.join("chain.sh");
    let generation = m.home.join("generation");
    std::fs::write(&chain, CHAIN).unwrap();
    let mut alice = m.connect().await;
    // It ends by itself five minutes from now, well after every wait here.
    let ends_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 300;
    let script = format!(
        "echo token-$YORI_TERMINAL_TOKEN-end; /bin/sh {} 0 {} {ends_at} & echo chain-started; exec cat",
        chain.display(),
        generation.display()
    );
    alice.start("chain", &script).await;
    alice.until_screen_shows("chain-started").await;
    let token = token(&alice.screen.text());
    let _cleanup = SweepOnDrop(token.clone());
    // It is running: wait until it has gone a few generations.
    let read = || std::fs::read_to_string(&generation).ok().and_then(|g| g.trim().parse::<u32>().ok());
    let going = eventually(WAIT, async || if read().is_some_and(|g| g >= 5) { Ok(()) } else { Err(read()) });
    going.await.unwrap_or_else(|g| panic!("the chain never got going: generation {g:?}"));
    let marker = chain.to_string_lossy().into_owned();
    // Only by its own end would anything else stop it; at worst it ends
    // by itself after five minutes.
    let _chain = ChainOnDrop(marker.clone());
    alice.end("chain").await;
    // Everything ended before the exit was reported, long before the chain would have ended by itself.
    let left = running(&marker);
    assert!(left.is_empty(), "the chain still runs after the terminal ended: {left:?}");
    let ran_out = generation.with_extension("ran-out");
    assert!(!ran_out.exists(), "the chain ran to its end ({:?}) instead of being ended", read());
}

/// Kills what is left of a chain when a test ends, pass or fail: each
/// look kills the generation it finds, until none is left (bounded).
struct ChainOnDrop(String);

impl Drop for ChainOnDrop {
    fn drop(&mut self) {
        // Bounded: two seconds of looks.
        let _ = eventually_blocking(Duration::from_secs(2), || {
            let left = running(&self.0);
            for &pid in &left {
                // SAFETY: a signal to a process of this test's chain.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            holds(left.is_empty())
        });
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn without_systemd_each_program_gets_rlimit_nproc_and_yori_holders_says_per_user() {
    let mut m = Machine::without_systemd();
    m.start(yori_daemon::platform::limits::PROCESS_CAP).await;
    let mut alice = m.connect().await;
    // dash calls it `ulimit -p`; both are builtins, so nothing forks.
    alice.start("plain", "printf nproc-; ulimit -u 2>/dev/null || ulimit -p; echo the-end; exec cat").await;
    alice.until_screen_shows("the-end").await;
    let (soft, _) = yori_daemon::platform::limits::nproc_limit(yori_daemon::platform::limits::PROCESS_CAP).unwrap();
    let screen = alice.screen.text();
    assert!(screen.contains(&format!("nproc-{soft}")), "{screen}");
    let said = m.holders();
    // Why there are no cgroups depends on the platform.
    let why =
        if cfg!(target_os = "linux") { "no systemd user manager runs" } else { "macos has no cgroups or systemd" };
    assert!(said.contains(&format!("no memory guard ({why}")), "{said}");
    assert!(said.contains(&format!("terminal plain/1: at most {soft} processes per user, not per terminal")), "{said}");
    assert!(said.contains(&format!("no cgroup: {why}")), "{said}");
    alice.end("plain").await;
}

/// `yori holders` says each file the daemon left as it is, and why: here
/// a trust store of a later file major.
#[tokio::test(flavor = "multi_thread")]
async fn yori_holders_says_each_file_the_daemon_left_as_it_is_and_why() {
    let mut m = Machine::without_systemd();
    std::fs::write(m.home.join("trust.json"), r#"{"format": 99}"#).unwrap();
    m.start(yori_daemon::platform::limits::PROCESS_CAP).await;
    let said = m.holders();
    let line = "trust file left as it is: it is in file major 99, newer than this release reads";
    assert!(said.lines().any(|l| l == line), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn with_a_cgroup_even_a_process_that_clears_its_environment_and_leaves_the_session_ends() {
    // Without a cgroup this is the accepted escape; with one,
    // `cgroup.kill` reaches it all the same.
    let Some(mut m) = Machine::new() else { return };
    m.set_slice(&["TasksMax=1024", "MemoryMax=2G"]);
    m.start(64).await;
    let mut alice = m.connect().await;
    alice.start("escape", &stray(true)).await;
    alice.until_screen_shows("-done").await;
    let pid = escaped_pid(&alice.screen.text());
    let _kill = KillOnDrop(pid);
    // Its traps are set (it runs `sleep` now), and it is in the terminal's
    // cgroup: it can't leave that by itself.
    until_it_runs(pid, "sleep").await;
    let holder = alice.limits().await.holders[0].pid.unwrap();
    let cgroup = terminal_cgroup(holder, 1).expect("terminal 1's cgroup");
    let procs = std::fs::read_to_string(cgroup.join("cgroup.procs")).unwrap();
    assert!(procs.lines().any(|l| l == pid.to_string()), "{pid} isn't in {}", cgroup.display());
    alice.end("escape").await;
    assert!(gone_within(pid, WAIT).await, "{pid} survived its terminal");
}

/// What a terminal printed as `escaped-<pid>-done`.
fn escaped_pid(screen: &str) -> i32 {
    screen.split("escaped-").nth(1).unwrap().split('-').next().unwrap().parse().unwrap()
}

/// A process that ignores hangup and terminate (and, with `setsid`, leaves
/// the session) with a cleared environment, then `cat`.
fn stray(setsid: bool) -> String {
    let setsid = if setsid { "/usr/bin/setsid " } else { "" };
    format!(
        "/usr/bin/env -i {setsid}/bin/sh -c 'trap \"\" HUP TERM; exec /bin/sleep 300' \
         </dev/null >/dev/null 2>&1 & echo escaped-$!-done; exec cat"
    )
}

/// Start [`stray`] in a terminal, then SIGKILL its holder, as a crash
/// would: the daemon finds the holder gone and ends what the terminal
/// started. True if the stray process ended.
async fn after_its_holder_dies(m: &Machine, setsid: bool) -> bool {
    let mut alice = m.connect().await;
    alice.start("stray", &stray(setsid)).await;
    alice.until_screen_shows("-done").await;
    let pid = escaped_pid(&alice.screen.text());
    let _kill = KillOnDrop(pid);
    until_it_runs(pid, "sleep").await;
    let holder = alice.limits().await.holders[0].pid.unwrap();
    // SAFETY: SIGKILL to the holder this test's daemon started.
    assert_eq!(unsafe { libc::kill(holder as i32, libc::SIGKILL) }, 0);
    gone_within(pid, WAIT).await
}

#[tokio::test(flavor = "multi_thread")]
async fn when_a_holder_dies_its_terminals_cgroups_are_killed() {
    // Must fix 1: no token, no session, and its holder dead: only the
    // cgroup the daemon recorded reaches it.
    let Some(mut m) = Machine::new() else { return };
    m.set_slice(&["TasksMax=1024", "MemoryMax=2G"]);
    m.start(64).await;
    assert!(after_its_holder_dies(&m, true).await, "it survived its dead holder, in its cgroup");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_cgroups_a_dead_holders_terminals_session_is_still_ended() {
    // Must fix 3: the daemon's own sweep, by the session it recorded.
    let mut m = Machine::without_systemd();
    m.start(yori_daemon::platform::limits::PROCESS_CAP).await;
    assert!(after_its_holder_dies(&m, false).await, "it stayed in the terminal's session and survived");
}
