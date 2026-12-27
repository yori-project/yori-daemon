//! Daemons restarting while their programs keep running in holders: handing
//! over, adopting, restoring screens, and the rules for which builds may take
//! over. The holders here run inside the test process on real sockets under a
//! scratch home, exactly as they would in their own processes, so one daemon
//! can let go and another adopt them. Crashes and lost holders need real
//! processes: crates/yori/tests/restart.rs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Config, Daemon, Grant, Launch, state, version};
use yori_proto::{
    self as proto, BuildInfo, ClientMsg, Conversation, DaemonStatus, Greeting, Hello as ClientHello, PROTOCOL_VERSION,
    Role, ServerMsg,
};

use crate::support;

mod bring_back;
mod ended_by;
mod holder_majors;
mod legacy_unrecorded;
mod ports;
mod state_files;
mod successor_check;
use support::hand_over::{Asker, successor_of};
use support::{eventually, holds};

const WAIT: Duration = Duration::from_secs(30);

/// A private scratch home `/tmp/yori-XXXXXX`, deleted on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        Scratch(PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap()))
    }
}

impl Drop for Scratch {
    /// Once every daemon started in it has stopped writing its state (one
    /// landing while the home is removed would be left behind).
    fn drop(&mut self) {
        let daemons: Vec<Arc<Daemon>> = {
            let mut started = STARTED.lock().unwrap_or_else(PoisonError::into_inner);
            started.retain(|(_, d)| d.strong_count() > 0);
            started.iter().filter(|(home, _)| home.starts_with(&self.0)).filter_map(|(_, d)| d.upgrade()).collect()
        };
        for d in daemons {
            d.stop_writing();
        }
        remove_all(&self.0);
    }
}

/// Remove `dir` and everything in it. A state file that lands while it is
/// removed (written by a daemon that was never stopped: one whose start
/// failed before [`started`] noted it, or a build from before
/// `stop_writing`) makes removing its folder fail, which would leave the
/// home behind holding only that file (`state/terminals.state`): removed
/// again until it is gone, a bounded number of times.
fn remove_all(dir: &Path) {
    for _ in 0..50 {
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Ok(()) => return,
            // Let the write that got in the way finish.
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// Every daemon started with a home here, with that home.
static STARTED: Mutex<Vec<(PathBuf, Weak<Daemon>)>> = Mutex::new(Vec::new());

/// Start a daemon, noted so its scratch home waits for its writes.
async fn started(config: Config) -> Arc<Daemon> {
    let home = config.home.clone();
    let d = Daemon::start(config).await.unwrap();
    if let Some(home) = home {
        STARTED.lock().unwrap().push((home, Arc::downgrade(&d)));
    }
    d
}

fn build(id: &str) -> BuildInfo {
    version::info(id)
}

async fn daemon(home: &Path, build: BuildInfo) -> Arc<Daemon> {
    let config = Config::new(Some(home.into()), None, build, Launch::InProcess, Vec::new());
    started(config).await
}

/// [`daemon`], with what it logs kept, line by line.
async fn daemon_logging(home: &Path, build: BuildInfo) -> (Arc<Daemon>, Arc<std::sync::Mutex<Vec<String>>>) {
    let mut config = Config::new(Some(home.into()), None, build, Launch::InProcess, Vec::new());
    let said = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let into = said.clone();
    config.log = yori_daemon::Log::to(move |m| into.lock().unwrap().push(m.to_string()));
    (started(config).await, said)
}

struct Client {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    /// The screen of the attached terminal, as this client was drawn it.
    screen: yori_vt::Screen,
    approximate: bool,
    /// Its daemon's home: each session it starts is started in a folder
    /// there named as the test calls it, so the session takes that name.
    home: Option<PathBuf>,
    /// The channel of the terminal attached last, while it is open.
    channel: Option<u16>,
    /// Its daemon and grant, for a hand-over asked as `yori restart` asks
    /// one: in major 1, on a connection of its own let in alike.
    daemon: Weak<Daemon>,
    grant: Grant,
}

impl Client {
    async fn connect(daemon: &Arc<Daemon>) -> Client {
        Self::connect_as(daemon, Grant::Machine).await
    }

    /// Connected with `role` in the session called `session`.
    async fn connect_in(daemon: &Arc<Daemon>, session: &str, role: Role) -> Client {
        let id = daemon.session_id(session).expect("no such session");
        Self::connect_as(daemon, Grant::sessions([(id, role)])).await
    }

    async fn connect_as(daemon: &Arc<Daemon>, grant: Grant) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant.clone()));
        let (r, w) = tokio::io::split(ours);
        let mut c = Client {
            rd: proto::reader(r),
            wr: proto::writer(w),
            screen: yori_vt::Screen::new(80, 24).unwrap(),
            approximate: false,
            home: daemon.home().map(Path::to_path_buf),
            channel: None,
            daemon: Arc::downgrade(daemon),
            grant,
        };
        proto::send_hello(&mut c.wr, &ClientHello { version: PROTOCOL_VERSION, name: "test".into() }).await.unwrap();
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
        let (channel, msg) = timeout(WAIT, proto::recv_on(&mut self.rd))
            .await
            .expect("timed out waiting for the daemon")
            .unwrap()
            .expect("the daemon hung up");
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
            ServerMsg::ScreenApproximate => self.approximate = true,
            ServerMsg::Closed if self.channel == Some(channel) => self.channel = None,
            _ => {}
        }
        if msg.credited() > 0 {
            let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
            proto::send_on(&mut self.wr, channel, &credit).await.unwrap();
        }
        msg
    }

    /// The reply to a request: the next message that isn't terminal traffic.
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
                | ServerMsg::Done { .. }
                | ServerMsg::Event { .. } => {}
                other => return other,
            }
        }
    }

    /// A new session `name` (started in a folder of that name in the
    /// daemon's home) whose one terminal runs `argv`.
    async fn create(&mut self, name: &str, argv: &[&str]) {
        let created = self.create_running(name, argv, None).await;
        assert_eq!(created, ServerMsg::Created { id: 0, terminal: format!("{name}/1") });
    }

    /// As [`Client::create`], its program running `conversation`: the
    /// daemon's answer.
    async fn create_running(&mut self, name: &str, argv: &[&str], conversation: Option<Conversation>) -> ServerMsg {
        let command = Some(argv.iter().map(|a| a.to_string()).collect());
        let folder = self.home.as_ref().expect("a daemon with a home").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let cwd = Some(folder.display().to_string());
        self.send(ClientMsg::Create { id: 0, name: None, command, cwd, cols: 80, rows: 24, keep: None, conversation })
            .await;
        self.reply().await
    }

    async fn attach(&mut self, name: &str) {
        self.send(ClientMsg::Attach { id: 0, terminal: name.into(), cols: 80, rows: 24 }).await;
        match self.reply().await {
            ServerMsg::Attached { .. } => {}
            other => panic!("attaching to {name}: {other:?}"),
        }
    }

    async fn until_screen_shows(&mut self, text: &str) {
        while !self.screen.text().contains(text) {
            self.next().await;
        }
    }

    async fn status(&mut self) -> DaemonStatus {
        self.status_and_limits().await.0
    }

    /// `Status`, with the limits in it.
    async fn status_and_limits(&mut self) -> (DaemonStatus, yori_proto::LimitsStatus) {
        self.send(ClientMsg::Status { id: 0 }).await;
        match self.reply().await {
            ServerMsg::Status { status, limits, .. } => (status, limits),
            other => panic!("expected Status, got {other:?}"),
        }
    }

    /// Ask its daemon to hand over to `successor`, legacy's build info of
    /// this build, as this client is let in: the answer, once the asking
    /// connection has closed.
    async fn hand_over(&mut self, successor: BuildInfo, force: bool, check: bool) -> ServerMsg {
        let daemon = self.daemon.upgrade().expect("its daemon runs");
        let successor = successor_of(&successor);
        Asker::on(&daemon, self.grant.clone()).await.ask(ClientMsg::Handover { id: 1, successor, force, check }).await
    }

    /// End `name` and wait until it's gone from the list.
    /// End session `name`'s terminal and wait until it has ended: it stays
    /// listed, exited, or it was lost.
    async fn end(&mut self, name: &str) {
        self.send(ClientMsg::Kill { id: 0, terminal: name.into() }).await;
        eventually(WAIT, async || {
            self.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
            match self.reply().await {
                ServerMsg::Snapshot { sessions: list, .. }
                    if !list.iter().filter(|s| s.name == name).flat_map(|s| &s.terminals).any(|t| {
                        !matches!(t.state, yori_proto::TerminalState::Exited { .. } | yori_proto::TerminalState::Lost)
                    }) =>
                {
                    Ok(())
                }
                other => Err(other),
            }
        })
        .await
        .unwrap_or_else(|last| panic!("{name} never ended: {last:?}"));
    }
}

/// A FIFO the test writes to later, so a program prints something while
/// no daemon is listening.
fn fifo(home: &Path) -> PathBuf {
    let path = home.join("later");
    let c = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "{}", std::io::Error::last_os_error());
    path
}

async fn write_fifo(path: PathBuf, bytes: Vec<u8>) {
    tokio::task::spawn_blocking(move || std::fs::write(path, bytes)).await.unwrap().unwrap();
}

#[tokio::test]
async fn a_handover_restores_the_exact_screen_and_what_was_printed_after_it() {
    let home = Scratch::new();
    let later = fifo(&home.0);
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    let script = format!("printf 'before-%s\\n' $((40+2)); cat {}; exec cat", later.display());
    alice.create("work", &["/bin/sh", "-c", &script]).await;
    alice.attach("work").await;
    alice.until_screen_shows("before-42").await;

    assert_eq!(
        alice.hand_over(build("bbbbbbbbbbbb"), false, false).await,
        ServerMsg::HandoverOk { id: 1, terminals: 1 }
    );
    assert!(state::restart_file(&home.0).exists(), "the screens were saved");
    // Printed with no daemon listening: the holder keeps it.
    write_fifo(later, b"while-nobody-listened\n".to_vec()).await;

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    assert!(!state::restart_file(&home.0).exists(), "the saved screens were taken over");
    let mut bob = Client::connect(&new).await;
    let status = bob.status().await;
    assert_eq!(status.terminals.len(), 1, "{status:?}");
    assert_eq!(status.terminals[0].holder, "aaaaaaaaaaaa");
    assert!(status.terminals[0].approximate.is_none(), "{status:?}");
    let old_holder = status.holders.iter().find(|h| h.build == "aaaaaaaaaaaa").expect("the old holder is listed");
    assert!(!old_holder.current && old_holder.terminals == 1, "it drains: {status:?}");

    bob.attach("work").await;
    bob.until_screen_shows("while-nobody-listened").await;
    let text = bob.screen.text();
    assert!(text.starts_with("before-42\nwhile-nobody-listened"), "exactly once each: {text:?}");
    assert!(!bob.approximate, "a planned restart's screen is exact");

    // The program still runs (the shell exec'd cat) and the new daemon drives it.
    bob.send(ClientMsg::Input(b"still-here\r".to_vec().into())).await;
    bob.until_screen_shows("still-here").await;

    // New terminals go to the new version's holder.
    let mut carol = Client::connect(&new).await;
    carol.create("fresh", &["cat"]).await;
    let status = carol.status().await;
    let current: Vec<_> = status.holders.iter().filter(|h| h.current).collect();
    assert_eq!(current.len(), 1, "{status:?}");
    assert_eq!((current[0].build.as_str(), current[0].terminals), ("bbbbbbbbbbbb", 1));

    carol.end("work").await;
    let status = carol.status().await;
    assert!(!status.holders.iter().any(|h| h.build == "aaaaaaaaaaaa"), "the old holder drained: {status:?}");
    carol.end("fresh").await;
}

/// 3 MB (three times what a holder keeps) as fast as the program can,
/// then `marker` on a line of its own; then it waits.
fn flood(marker: &str) -> String {
    format!("head -c 3000000 /dev/zero | tr '\\0' x; printf '\\n%s-%s\\n' {marker} done; exec cat")
}

/// A daemon of `build` on `home` whose every `Watch` waits `delay`.
async fn late_watching_daemon(home: &Path, build: BuildInfo, delay: Duration) -> Arc<Daemon> {
    let mut config = Config::new(Some(home.into()), None, build, Launch::InProcess, Vec::new());
    config.watch_delay = delay;
    started(config).await
}

#[tokio::test(flavor = "multi_thread")]
async fn new_terminals_lose_none_of_their_first_output_however_late_the_daemon_watches() {
    // A few terminals made at once (the holder starts them one by one), each
    // writing 3 MB at once, and a daemon that only watches 500 ms later:
    // every program waits for its watch, so every screen is exact.
    let home = Scratch::new();
    let d = late_watching_daemon(&home.0, build("aaaaaaaaaaaa"), Duration::from_millis(500)).await;
    let mut creating = Vec::new();
    for n in 0..4 {
        let d = d.clone();
        creating.push(tokio::spawn(async move {
            let mut c = Client::connect(&d).await;
            let name = format!("flood{n}");
            c.create(&name, &["/bin/sh", "-c", &flood(&name)]).await;
            name
        }));
    }
    let mut names = Vec::new();
    for c in creating {
        names.push(c.await.unwrap());
    }
    for name in &names {
        let mut bob = Client::connect(&d).await;
        bob.attach(name).await;
        bob.until_screen_shows(&format!("{name}-done")).await;
        assert!(!bob.approximate, "{name}: output was missed");
        let status = bob.status().await;
        let t = status.terminals.iter().find(|t| t.name == format!("{name}/1")).unwrap();
        assert!(t.approximate.is_none(), "{name}: {:?}", t.approximate);
        bob.end(name).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_planned_restart_loses_no_output_written_before_the_new_daemon_watches() {
    // After the handover, the program floods once the new daemon has
    // connected but before it watches (500 ms late): held back, not lost.
    let home = Scratch::new();
    let go = fifo(&home.0);
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    let script = format!("printf 'first\\n'; cat {} >/dev/null; {}", go.display(), flood("restart"));
    alice.create("noisy", &["/bin/sh", "-c", &script]).await;
    alice.attach("noisy").await;
    alice.until_screen_shows("first").await;
    assert_eq!(
        alice.hand_over(build("bbbbbbbbbbbb"), false, false).await,
        ServerMsg::HandoverOk { id: 1, terminals: 1 }
    );

    let new = late_watching_daemon(&home.0, build("bbbbbbbbbbbb"), Duration::from_millis(500)).await;
    // Connected to the holder now; its `Watch` is still 500 ms away.
    write_fifo(go, b"go\n".to_vec()).await;
    let mut bob = Client::connect(&new).await;
    bob.attach("noisy").await;
    bob.until_screen_shows("restart-done").await;
    assert!(!bob.approximate, "a planned restart's screen is exact");
    let status = bob.status().await;
    assert!(status.terminals[0].approximate.is_none(), "{status:?}");
    bob.end("noisy").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_that_watches_ten_seconds_late_still_gets_every_byte() {
    // The hold cap is 30 s, a safety net far past any planned
    // restart, so even a daemon this slow (a third of it late: 10 s on the
    // real timers) loses nothing.
    let home = Scratch::new();
    let go = fifo(&home.0);
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    let script = format!("printf 'first\\n'; cat {} >/dev/null; {}", go.display(), flood("slow"));
    alice.create("noisy", &["/bin/sh", "-c", &script]).await;
    alice.attach("noisy").await;
    alice.until_screen_shows("first").await;
    assert_eq!(
        alice.hand_over(build("bbbbbbbbbbbb"), false, false).await,
        ServerMsg::HandoverOk { id: 1, terminals: 1 }
    );

    let late = yori_daemon::holder::adopt_hold() / 3;
    let new = late_watching_daemon(&home.0, build("bbbbbbbbbbbb"), late).await;
    // The program floods now, while the new daemon is connected and hasn't
    // watched: it is held back, for as long as the daemon takes.
    write_fifo(go, b"go\n".to_vec()).await;
    tokio::time::sleep(late * 9 / 10).await;
    let mut bob = Client::connect(&new).await;
    bob.attach("noisy").await;
    bob.until_screen_shows("slow-done").await;
    assert!(!bob.approximate, "a slow daemon's screen is exact");
    let status = bob.status().await;
    assert!(status.terminals[0].approximate.is_none(), "{status:?}");
    bob.end("noisy").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_the_daemon_cant_show_is_released_at_once() {
    // The daemon adopts the holder but can't show its
    // terminal, so it releases it: the program isn't held back for the
    // 30 s cap, it writes three times what the holder keeps straight away.
    let home = Scratch::new();
    let go = fifo(&home.0);
    let done = home.0.join("done");
    let path = home.0.join("holders").join("in-process.sock");
    let holder = standalone_holder(&path, "aaaaaaaaaaaa");
    let script = format!(
        "echo ready-$((1+1)); cat {} >/dev/null; head -c 3000000 /dev/zero | tr '\\0' x; : > {}; exec cat",
        go.display(),
        done.display()
    );
    start_in_holder(&path, "hidden", &script, "ready-2").await;

    let mut config = Config::new(Some(home.0.clone()), None, build("aaaaaaaaaaaa"), Launch::InProcess, Vec::new());
    config.no_screens = true;
    let d = started(config).await;
    let mut alice = Client::connect(&d).await;
    assert!(alice.status().await.terminals.is_empty(), "it can't be shown");
    write_fifo(go, b"go\n".to_vec()).await;
    eventually(WAIT, async || holds(done.exists())).await.expect("the terminal it can't show is still held back");

    // The daemon lets go, and the terminal it never showed is ended from
    // its holder, which is then done.
    assert_eq!(
        alice.hand_over(build("bbbbbbbbbbbb"), false, false).await,
        ServerMsg::HandoverOk { id: 1, terminals: 0 }
    );
    let (mut rd, mut wr, held) = as_a_daemon(&path).await;
    assert_eq!(held.len(), 1, "{held:?}");
    for msg in [ToHolder::Watch { id: 1, from: u64::MAX }, ToHolder::Kill { id: 1 }] {
        say(&mut wr, &msg).await;
    }
    loop {
        let msg = timeout(WAIT, hear(&mut rd)).await.unwrap();
        if let Some(FromHolder::Exited { id: 1, .. }) = msg {
            break;
        }
        assert!(msg.is_some(), "the holder hung up");
    }
    say(&mut wr, &ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.expect("the holder is done");
}

#[tokio::test]
async fn output_older_than_the_holder_keeps_makes_the_screen_approximate() {
    let home = Scratch::new();
    let later = fifo(&home.0);
    let done = home.0.join("done");
    let c = std::ffi::CString::new(done.to_str().unwrap()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    // After the handover: more than the holder's 1 MiB, then a marker,
    // then it says it's done (once its output went through its PTY).
    let script = format!(
        "printf 'first\\n'; cat {} >/dev/null; head -c 1500000 /dev/zero | tr '\\0' x; \
         printf '\\nlast-%s\\n' $((6*7)); echo >{}; exec cat",
        later.display(),
        done.display()
    );
    alice.create("noisy", &["/bin/sh", "-c", &script]).await;
    alice.attach("noisy").await;
    alice.until_screen_shows("first").await;
    alice.hand_over(build("bbbbbbbbbbbb"), false, false).await;
    write_fifo(later, b"go\n".to_vec()).await;
    tokio::task::spawn_blocking(move || std::fs::read(done)).await.unwrap().unwrap();

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    bob.attach("noisy").await;
    bob.until_screen_shows("last-42").await;
    // The saved screen couldn't be brought up to date exactly: so says
    // `ScreenApproximate`, right after `Attached`, whose screen may already
    // show the end. Read on until it comes (or the wait runs out).
    while !bob.approximate {
        bob.next().await;
    }
    let why = bob.status().await.terminals[0].approximate.clone().unwrap_or_default();
    assert!(why.contains("more was written during the restart than a holder keeps"), "{why}");
    bob.end("noisy").await;
}

#[tokio::test]
async fn a_holder_it_cant_speak_to_is_reported_and_left_running() {
    let home = Scratch::new();
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    let path = home.0.join("holders").join("4242.sock");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    // A holder of legacy from a future generation (it writes no major
    // file): it says who it is and records anything a daemon sends after
    // hello (which must be nothing).
    let (said_tx, mut said) = tokio::sync::mpsc::unbounded_channel::<String>();
    let future = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (r, w) = stream.into_split();
            let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
            let hello = legacy::Hello {
                generation: 99,
                revision: 1,
                version: "9.0.0".into(),
                build: "future".into(),
                pid: 4242,
                instance: 9,
            };
            proto::send(&mut wr, &hello).await.unwrap();
            let _: Option<legacy::Hello> = proto::recv(&mut rd).await.unwrap();
            let said = match proto::recv::<_, legacy::ToHolder>(&mut rd).await {
                Ok(None) => "hung up".to_string(),
                Ok(Some(msg)) => format!("{msg:?}"),
                Err(e) => format!("{e:#}"),
            };
            let _ = said_tx.send(said);
        }
    });

    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    let status = alice.status().await;
    let reported = status.holders.iter().find(|h| h.build == "future").expect("the holder is reported");
    let why = reported.problem.as_deref().unwrap_or_default();
    assert!(why.contains("generation 99"), "{why}");
    assert_eq!(reported.pid, Some(4242));
    assert_eq!(said.recv().await.as_deref(), Some("hung up"), "the daemon said nothing after hello");
    assert!(path.exists(), "its socket is left alone");
    assert!(tokio::net::UnixStream::connect(&path).await.is_ok(), "and it is still running");
    future.abort();
}

#[tokio::test]
async fn saved_screens_whose_holder_is_gone_are_lost_terminals() {
    let home = Scratch::new();
    let saved = state::Restart {
        events: None,
        forwards: Vec::new(),
        saved_by: (&build("aaaaaaaaaaaa")).into(),
        screens: vec![state::SavedScreen {
            holder: "aaaaaaaaaaaa".into(),
            instance: 5,
            terminal: 1,
            name: "gone".into(),
            cols: 80,
            rows: 24,
            offset: 10,
            screen: state::SavedImage::Redraw(b"hello".to_vec()),
            approximate: None,
            command: "cat".into(),
            socket: Some("4243.sock".into()),
            agent: Default::default(),
        }],
    };
    // As a daemon makes it when it starts.
    state::make_dir(&home.0).unwrap();
    state::save_restart(&home.0, &saved, &mut Default::default()).unwrap();
    // And a socket whose holder died: nobody listens on it.
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    let dead = home.0.join("holders").join("4243.sock");
    drop(std::os::unix::net::UnixListener::bind(&dead).unwrap());

    let d = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let status = Client::connect(&d).await.status().await;
    assert_eq!(status.lost, ["gone"]);
    assert!(status.terminals.is_empty() && status.holders.is_empty(), "{status:?}");
    assert!(!dead.exists(), "a dead holder's socket is cleared away");
    assert!(!state::restart_file(&home.0).exists());
}

// Holders in trouble: several of one build, bad sockets, intruders, broken
// connections, programs that end while no daemon is there.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use support::as_a_daemon::{greet, hear, say};
use support::legacy_holder;
use yori_daemon::holder::Holder;
use yori_proto::holder::{self as hp, FromHolder, Hello, ToHolder};
use yori_proto::legacy::holder as legacy;

/// A holder of `build` running in this process on `path`, outside any
/// daemon, on the short timers as the in-process daemons here.
fn standalone_holder(path: &Path, build: &str) -> Arc<Holder> {
    yori_proto::timers::use_short();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = yori_daemon::holder::listen(path).unwrap();
    let holder = Holder::new("0.1.0", build);
    tokio::spawn(holder.clone().serve_unix(listener));
    holder
}

type HolderReader = hp::Reader<tokio::net::unix::OwnedReadHalf>;
type HolderWriter = hp::Writer<tokio::net::unix::OwnedWriteHalf>;

/// Speak to the holder at `path` as a daemon would: its hello and
/// terminals (its limits, next, are left to read).
async fn as_a_daemon(path: &Path) -> (HolderReader, HolderWriter, Vec<hp::Held>) {
    let (r, w) = tokio::net::UnixStream::connect(path).await.unwrap().into_split();
    let (mut rd, wr, _) = greet(r, w, &Hello::new("0.1.0", "test")).await;
    let Some(FromHolder::Terminals { held, more: false }) = hear(&mut rd).await else { panic!("no terminals") };
    (rd, wr, held)
}

/// Start `script` as terminal 1 called `name` in the holder at `path`, and
/// wait for it to print `marker`; then hang up, as a daemon that stopped.
async fn start_in_holder(path: &Path, name: &str, script: &str, marker: &str) {
    start_sized_in_holder(path, name, script, marker, 24).await;
}

/// [`start_in_holder`], `rows` high.
async fn start_sized_in_holder(path: &Path, name: &str, script: &str, marker: &str, rows: u16) {
    use yori_daemon::holder::sweep::{TOKEN_VAR, new_token};
    let (mut rd, mut wr, _) = as_a_daemon(path).await;
    let argv = Some(vec!["/bin/sh".to_string(), "-c".into(), script.into()]);
    let spawn = ToHolder::Spawn {
        id: 1,
        name: name.into(),
        command: script.into(),
        argv,
        cwd: None,
        env: vec![(TOKEN_VAR.into(), new_token().unwrap())],
        cols: 80,
        rows,
    };
    say(&mut wr, &spawn).await;
    loop {
        match hear(&mut rd).await {
            Some(FromHolder::Started { started: hp::Started { id: 1, .. }, .. }) => break,
            Some(FromHolder::Limits(_)) => {}
            other => panic!("{other:?}"),
        }
    }
    say(&mut wr, &ToHolder::Watch { id: 1, from: 0 }).await;
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains(marker) {
        if let Some(FromHolder::Output { bytes, .. }) = timeout(WAIT, hear(&mut rd)).await.unwrap() {
            seen.extend(bytes);
        }
    }
}

/// The socket of the (only) holder an in-process daemon started in `home`.
fn holder_socket(home: &Path) -> PathBuf {
    let mut found: Vec<PathBuf> = std::fs::read_dir(home.join("holders"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sock"))
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}

#[tokio::test]
async fn two_holders_of_one_build_each_get_their_own_saved_screens_back() {
    // Both number their terminals from 1: the saved screens must still go
    // to the right one.
    let home = Scratch::new();
    let one = home.0.join("holders").join("in-process-one.sock");
    let two = home.0.join("holders").join("in-process-two.sock");
    let (h1, h2) = (standalone_holder(&one, "aaaaaaaaaaaa"), standalone_holder(&two, "aaaaaaaaaaaa"));
    assert_ne!(h1.instance(), h2.instance());
    start_in_holder(&one, "t1", "echo I-am-t$((0+1)); exec cat", "I-am-t1").await;
    start_in_holder(&two, "t2", "echo I-am-t$((1+1)); exec cat", "I-am-t2").await;

    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    assert_eq!(
        alice.hand_over(build("bbbbbbbbbbbb"), false, false).await,
        ServerMsg::HandoverOk { id: 1, terminals: 2 }
    );

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    for (mine, theirs) in [("t1", "t2"), ("t2", "t1")] {
        let mut bob = Client::connect(&new).await;
        bob.attach(mine).await;
        bob.until_screen_shows(&format!("I-am-{mine}")).await;
        let text = bob.screen.text();
        assert!(!text.contains(&format!("I-am-{theirs}")), "{mine} was given {theirs}'s screen: {text}");
        bob.end(mine).await;
    }
}

#[tokio::test]
async fn a_bad_socket_in_holders_is_reported_and_the_daemon_starts_anyway() {
    let home = Scratch::new();
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    // A listener that accepts and hangs up at once, forever.
    let bad = home.0.join("holders").join("0.sock");
    let listener = tokio::net::UnixListener::bind(&bad).unwrap();
    let rude = tokio::spawn(async move {
        loop {
            let _ = listener.accept().await;
        }
    });
    let good = home.0.join("holders").join("in-process-good.sock");
    standalone_holder(&good, "aaaaaaaaaaaa");
    start_in_holder(&good, "fine", "echo still-fine; exec cat", "still-fine").await;

    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    let status = alice.status().await;
    assert_eq!(status.terminals.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["fine/1"]);
    let reported = status.holders.iter().find(|h| h.problem.is_some()).expect("the bad one is reported");
    assert_eq!(reported.pid, Some(0));
    assert!(bad.exists(), "and left alone");
    alice.end("fine").await;
    rude.abort();
}

#[tokio::test]
async fn a_program_that_ends_during_a_handover_is_reported_as_ended_not_lost() {
    let home = Scratch::new();
    let later = fifo(&home.0);
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    let script = format!("echo quitter-here; cat {} >/dev/null; exit 7", later.display());
    alice.create("quitter", &["/bin/sh", "-c", &script]).await;
    alice.create("stays", &["cat"]).await;
    alice.hand_over(build("bbbbbbbbbbbb"), false, false).await;
    write_fifo(later, b"go\n".to_vec()).await;
    // Wait (as a daemon would see it) until the program has ended.
    let (mut rd, mut wr, held) = as_a_daemon(&holder_socket(&home.0)).await;
    let quitter = held.iter().find(|h| h.name == "quitter/1").unwrap();
    say(&mut wr, &ToHolder::Watch { id: quitter.id, from: quitter.end }).await;
    loop {
        if let Some(FromHolder::Exited { .. }) = timeout(WAIT, hear(&mut rd)).await.unwrap() {
            break;
        }
    }
    drop((rd, wr));

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    let status = bob.status().await;
    assert!(status.lost.is_empty(), "{status:?}");
    assert_eq!(status.ended, [yori_proto::EndedTerminal { name: "quitter/1".into(), code: Some(7) }]);
    assert_eq!(status.terminals.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["stays/1"]);
    // It is listed as exited, drawn as it ended.
    let quit = yori_proto::TerminalState::Exited { code: Some(7), ended_by: None };
    while !listed(&mut bob).await.iter().any(|(s, _, st, _)| s == "quitter" && *st == quit) {}
    bob.attach("quitter").await;
    assert!(bob.screen.text().contains("quitter-here"), "{}", bob.screen.text());
    bob.end("stays").await;
}

#[tokio::test]
async fn only_an_owner_can_ask_for_a_handover() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("still-runs", &["cat"]).await;
    // Not even an Owner of a session: only the machine's owner.
    for role in [Role::Owner, Role::Editor, Role::Viewer] {
        let mut kai = Client::connect_in(&d, "still-runs", role).await;
        match kai.hand_over(build("bbbbbbbbbbbb"), true, false).await {
            ServerMsg::Error { message: e, .. } => assert!(e.contains("only an owner"), "{e}"),
            other => panic!("{role:?} was let hand over: {other:?}"),
        }
    }
    assert!(!state::restart_file(&home.0).exists(), "nothing was saved");
    alice.end("still-runs").await;
}

#[tokio::test]
async fn someone_else_saying_hello_to_a_holder_doesnt_take_it_from_its_daemon() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("work", &["cat"]).await;
    alice.attach("work").await;

    let (r, w) = tokio::net::UnixStream::connect(holder_socket(&home.0)).await.unwrap().into_split();
    let (mut rd, _wr, _) = greet(r, w, &Hello { pid: 1, ..Hello::new("0.1.0", "intruder") }).await;
    let answer = timeout(WAIT, hear(&mut rd)).await.unwrap();
    assert_eq!(answer, Some(FromHolder::Busy));

    alice.send(ClientMsg::Input(b"still-mine\r".to_vec().into())).await;
    alice.until_screen_shows("still-mine").await;
    let status = alice.status().await;
    assert!(status.lost.is_empty() && !status.terminals[0].unreachable, "{status:?}");
    alice.end("work").await;
}

type Conns = Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>;

/// Connections a [`Proxy`] holds open without forwarding, while it does.
type Held = Arc<std::sync::Mutex<Option<Vec<tokio::net::UnixStream>>>>;

/// A socket in front of a real holder whose connections the test can cut,
/// and which can stop forwarding (it then accepts and hangs up), or hold
/// what it accepts open, saying nothing, until it lets them through.
struct Proxy {
    forward: Arc<AtomicBool>,
    accepted: Arc<(AtomicUsize, tokio::sync::Notify)>,
    conns: Conns,
    held: Held,
    to: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

/// Forward `inbound` to the holder on `to`, as one of `conns`.
fn forward_to(conns: &Conns, mut inbound: tokio::net::UnixStream, to: PathBuf) {
    conns.lock().unwrap().push(tokio::spawn(async move {
        let mut out = tokio::net::UnixStream::connect(&to).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut inbound, &mut out).await;
    }));
}

impl Proxy {
    fn start(listen: &Path, to: PathBuf) -> Proxy {
        // It speaks for the holder on `to`: where that holder says its
        // major and nothing beside `listen` does yet (a holder's socket
        // moved away leaves its major file), it says the same.
        let (theirs, says) = (yori_daemon::holder::major_file(&to), yori_daemon::holder::major_file(listen));
        if theirs.exists() && !says.exists() {
            std::fs::copy(theirs, says).unwrap();
        }
        let listener = tokio::net::UnixListener::bind(listen).unwrap();
        let forward = Arc::new(AtomicBool::new(true));
        let accepted = Arc::new((AtomicUsize::new(0), tokio::sync::Notify::new()));
        let conns: Conns = Default::default();
        let held: Held = Default::default();
        let (f, a, c, h, t) = (forward.clone(), accepted.clone(), conns.clone(), held.clone(), to.clone());
        let task = tokio::spawn(async move {
            loop {
                let Ok((inbound, _)) = listener.accept().await else { return };
                let inbound = match h.lock().unwrap().as_mut() {
                    Some(held) => {
                        held.push(inbound);
                        None
                    }
                    None => Some(inbound),
                };
                if let Some(inbound) = inbound
                    && f.load(Ordering::SeqCst)
                {
                    forward_to(&c, inbound, t.clone());
                }
                a.0.fetch_add(1, Ordering::SeqCst);
                a.1.notify_waiters();
            }
        });
        Proxy { forward, accepted, conns, held, to, task }
    }

    /// From now on, hold what it accepts open, saying nothing.
    fn hold(&self) {
        *self.held.lock().unwrap() = Some(Vec::new());
    }

    /// Forward what it held, and from now on what it accepts.
    fn let_through(&self) {
        for inbound in self.held.lock().unwrap().take().unwrap_or_default() {
            forward_to(&self.conns, inbound, self.to.clone());
        }
    }

    /// Break every connection through it, both ways.
    fn cut(&self) {
        for c in self.conns.lock().unwrap().drain(..) {
            c.abort();
        }
    }

    async fn until_accepted(&self, n: usize) {
        loop {
            let notified = self.accepted.1.notified();
            if self.accepted.0.load(Ordering::SeqCst) >= n {
                return;
            }
            timeout(WAIT, notified).await.expect("no new connection came");
        }
    }

    fn accepted(&self) -> usize {
        self.accepted.0.load(Ordering::SeqCst)
    }
}

impl Client {
    /// Ask for the status until `done` says it is what the test waits for.
    /// Each ask waits for the one before to be answered.
    async fn status_until(&mut self, done: impl Fn(&DaemonStatus) -> bool) -> DaemonStatus {
        timeout(WAIT, async {
            loop {
                let status = self.status().await;
                if done(&status) {
                    return status;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the status never came to what the test waits for")
    }
}

/// Every holder answers, and no terminal is unreachable.
fn all_answering(status: &DaemonStatus) -> bool {
    !status.holders.is_empty()
        && status.holders.iter().all(|h| h.problem.is_none())
        && status.terminals.iter().all(|t| !t.unreachable)
}

#[tokio::test]
async fn a_broken_connection_to_a_live_holder_is_mended_or_marked_unreachable_never_lost() {
    let home = Scratch::new();
    let real = home.0.join("real.sock");
    standalone_holder(&real, "aaaaaaaaaaaa");
    start_in_holder(&real, "work", "echo ready-$((1+1)); exec cat", "ready-2").await;
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    let proxy = Proxy::start(&home.0.join("holders").join("in-process-proxy.sock"), real);

    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.attach("work").await;
    alice.send(ClientMsg::Input(b"one\r".to_vec().into())).await;
    alice.until_screen_shows("one").await;

    // The connection breaks, the holder still listens: the daemon reaches
    // it again and the terminal carries on.
    proxy.cut();
    proxy.until_accepted(2).await;
    let mut bob = Client::connect(&d).await;
    let status = bob.status_until(all_answering).await;
    assert!(status.lost.is_empty(), "{status:?}");
    alice.send(ClientMsg::Input(b"two\r".to_vec().into())).await;
    alice.until_screen_shows("two").await;

    // Again, and now it accepts but won't speak: unreachable, not lost.
    proxy.forward.store(false, Ordering::SeqCst);
    proxy.cut();
    let status = bob.status_until(|s| s.terminals.first().is_some_and(|t| t.unreachable)).await;
    assert!(status.lost.is_empty(), "{status:?}");
    let why = status.holders[0].problem.as_deref().unwrap_or_default();
    assert!(why.contains("isn't answering") && why.contains("keeps trying"), "{why}");
    // Its members were told; so is someone who joins now, and what they
    // type is refused, not silently dropped.
    loop {
        match alice.next().await {
            ServerMsg::Error { message: e, .. } if e.contains("work/1 is unreachable") => break,
            ServerMsg::Output(_)
            | ServerMsg::Presence(_)
            | ServerMsg::ControlMoved(_)
            | ServerMsg::AccessChanged
            | ServerMsg::HistoryAdded { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    let mut carol = Client::connect(&d).await;
    carol.attach("work").await;
    // (Its screen is approximate: this daemon found it with no saved screen.)
    let told = carol.reply().await;
    assert!(matches!(&told, ServerMsg::Error { message: e, .. } if e.contains("work/1 is unreachable")), "{told:?}");
    alice.send(ClientMsg::Input(b"lost-keys\r".to_vec().into())).await;
    assert!(matches!(alice.reply().await, ServerMsg::Error { message: e, .. } if e.contains("wasn't delivered")));
    bob.send(ClientMsg::Kill { id: 0, terminal: "work".into() }).await;
    match bob.reply().await {
        ServerMsg::Error { message: e, .. } => {
            assert!(e.contains("can't be ended now") && e.contains("unreachable"), "{e}")
        }
        other => panic!("{other:?}"),
    }

    // It answers again: the daemon, still trying, reaches it, and the
    // terminal carries on from where it was.
    let tried = proxy.accepted();
    proxy.forward.store(true, Ordering::SeqCst);
    proxy.until_accepted(tried + 1).await;
    let status = bob.status_until(all_answering).await;
    assert!(status.lost.is_empty(), "{status:?}");
    alice.send(ClientMsg::Input(b"three\r".to_vec().into())).await;
    alice.until_screen_shows("three").await;
    assert!(!alice.screen.text().contains("lost-keys"), "refused input never arrives later");
    bob.end("work").await;
    proxy.task.abort();
}

#[tokio::test]
async fn ending_a_terminal_while_its_holder_is_reached_again_is_refused_never_dropped() {
    let home = Scratch::new();
    let real = home.0.join("real.sock");
    standalone_holder(&real, "aaaaaaaaaaaa");
    start_in_holder(&real, "work", "echo ready-$((1+1)); exec cat", "ready-2").await;
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    let proxy = Proxy::start(&home.0.join("holders").join("in-process-proxy.sock"), real);
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut bob = Client::connect(&d).await;
    bob.status_until(all_answering).await;

    // The connection breaks, and the daemon's next one is held open with
    // nothing said: it is reaching the holder again. Asked to end the
    // terminal now, it can't tell the program, so it refuses, rather than
    // answering `Done` for a hangup that goes nowhere. (Past the holder's
    // hello wait the terminal is unreachable, and refused for that.)
    proxy.hold();
    proxy.cut();
    proxy.until_accepted(2).await;
    bob.send(ClientMsg::Kill { id: 0, terminal: "work".into() }).await;
    let answer = loop {
        let m = bob.next().await;
        if matches!(m, ServerMsg::Done { .. } | ServerMsg::Error { id: Some(_), .. }) {
            break m;
        }
    };
    assert!(
        matches!(&answer, ServerMsg::Error { message: e, .. } if e.contains("work/1 can't be ended now")),
        "{answer:?}"
    );

    // Once it is reached, the program is still running, and ending it ends it.
    proxy.let_through();
    let status = bob.status_until(all_answering).await;
    assert!(status.lost.is_empty(), "{status:?}");
    let mut alice = Client::connect(&d).await;
    alice.attach("work").await;
    alice.send(ClientMsg::Input(b"still-running\r".to_vec().into())).await;
    alice.until_screen_shows("still-running").await;
    bob.end("work").await;
    proxy.task.abort();
}

impl Proxy {
    /// Hang up what it held, and from now on what it accepts: the holder
    /// listens but doesn't answer.
    fn hang_up_held(&self) {
        self.forward.store(false, Ordering::SeqCst);
        drop(self.held.lock().unwrap().take());
    }
}

/// A daemon that waits `WAIT` for a holder it reaches to say hello, so a
/// connection the test holds open stays "being reached again" for as long
/// as the test needs, however loaded the machine (never unreachable for
/// the wait running out).
async fn patient_daemon(home: &Path) -> Arc<Daemon> {
    let mut config = Config::new(Some(home.into()), None, build("aaaaaaaaaaaa"), Launch::InProcess, Vec::new());
    config.holder_hello_wait = WAIT;
    started(config).await
}

/// A terminal `work` running `script` (which says `ready-2` first) in a
/// holder behind a proxy, a patient daemon showing it, and `alice`
/// attached to it.
async fn proxied(home: &Path, script: &str) -> (Proxy, Arc<Daemon>, Client) {
    let real = home.join("real.sock");
    standalone_holder(&real, "aaaaaaaaaaaa");
    start_in_holder(&real, "work", script, "ready-2").await;
    std::fs::create_dir_all(home.join("holders")).unwrap();
    let proxy = Proxy::start(&home.join("holders").join("in-process-proxy.sock"), real);
    let d = patient_daemon(home).await;
    let mut alice = Client::connect(&d).await;
    alice.attach("work").await;
    (proxy, d, alice)
}

/// [`proxied`], running `cat` with no echo (so each line on its screen is
/// one the program read), `alice` driving it, its first keys read.
async fn behind_a_proxy(home: &Path) -> (Proxy, Arc<Daemon>, Client) {
    let (proxy, d, mut alice) = proxied(home, "stty -echo; echo ready-$((1+1)); exec cat").await;
    alice.send(ClientMsg::Input(b"one\r".to_vec().into())).await;
    alice.until_screen_shows("one").await;
    (proxy, d, alice)
}

/// Wait until `bytes` of keys are held for `work` while its holder is
/// reached again.
async fn until_held(d: &Arc<Daemon>, bytes: u64) {
    let held = eventually(WAIT, async || {
        let now = d.input_held("work");
        if now == Some(bytes) { Ok(()) } else { Err(now) }
    });
    assert_eq!(held.await, Ok(()), "the keys typed meanwhile weren't held");
}

/// The keys typed while the daemon reaches a terminal's holder again (its
/// connection broke) are held, and the program reads them, in order,
/// once the holder is reached, before any typed after.
#[tokio::test]
async fn keys_typed_while_a_holder_is_reached_again_are_held_and_sent_in_order() {
    let home = Scratch::new();
    let (proxy, d, mut alice) = behind_a_proxy(&home.0).await;

    // The connection breaks, and the daemon's next one is held open with
    // nothing said: it is reaching the holder again. Keys typed now have
    // nowhere to go yet.
    proxy.hold();
    proxy.cut();
    proxy.until_accepted(2).await;
    alice.send(ClientMsg::Input(b"two\r".to_vec().into())).await;
    alice.send(ClientMsg::Input(b"three\r".to_vec().into())).await;
    until_held(&d, 10).await;

    // Reached: they go, in order, and then what is typed after them.
    proxy.let_through();
    alice.send(ClientMsg::Input(b"four\r".to_vec().into())).await;
    alice.until_screen_shows("four").await;
    let text = alice.screen.text();
    assert!(text.contains("one\ntwo\nthree\nfour\n"), "read in order, nothing lost: {text}");
    assert_eq!(d.input_held("work"), Some(0));
    proxy.task.abort();
}

/// Past 64 KiB, keys typed while the holder is reached again are refused
/// with the notice of a terminal not taking input for now, and so is
/// everything after them until those held are sent: the program reads
/// what was held, in order, and nothing typed after the refusal.
#[tokio::test]
async fn keys_held_past_the_bound_are_refused_and_nothing_is_reordered() {
    let home = Scratch::new();
    let (proxy, d, mut alice) = behind_a_proxy(&home.0).await;
    proxy.hold();
    proxy.cut();
    proxy.until_accepted(2).await;

    alice.send(ClientMsg::Input(b"first\r".to_vec().into())).await;
    until_held(&d, 6).await;
    // 6 bytes held and 64 KiB more: past the bound, refused whole.
    alice.send(ClientMsg::Input(vec![b'x'; 64 << 10].into())).await;
    loop {
        match alice.next().await {
            ServerMsg::Notice(proto::Notice::InputStopped) => break,
            ServerMsg::Output(_) | ServerMsg::Presence(_) | ServerMsg::ControlMoved(_) => {}
            other => panic!("{other:?}"),
        }
    }
    // Refused from then on, told once, though it would fit.
    alice.send(ClientMsg::Input(b"after\r".to_vec().into())).await;
    assert_eq!(d.input_held("work"), Some(6), "nothing more held");

    // Reached: what was held goes, and input is taken again.
    proxy.let_through();
    loop {
        match alice.next().await {
            ServerMsg::Notice(proto::Notice::InputTakenAgain) => break,
            ServerMsg::Output(_) | ServerMsg::Presence(_) | ServerMsg::ControlMoved(_) => {}
            other => panic!("{other:?}"),
        }
    }
    alice.send(ClientMsg::Input(b"later\r".to_vec().into())).await;
    alice.until_screen_shows("later").await;
    let text = alice.screen.text();
    assert!(text.contains("one\nfirst\nlater\n"), "refused keys never arrive, nothing reordered: {text}");
    proxy.task.abort();
}

/// If the holder turns out not to answer while keys are held for it, the
/// terminal is unreachable: the held keys are dropped, and whoever typed
/// them is told, as input to an unreachable terminal is; they never
/// arrive once it answers.
#[tokio::test]
async fn keys_held_for_a_holder_that_doesnt_answer_are_dropped_and_the_typist_told() {
    let home = Scratch::new();
    let (proxy, d, mut alice) = behind_a_proxy(&home.0).await;
    proxy.hold();
    proxy.cut();
    proxy.until_accepted(2).await;
    alice.send(ClientMsg::Input(b"lost-keys\r".to_vec().into())).await;
    until_held(&d, 10).await;

    // The connection it was reaching it by ends unanswered, and so does
    // each try after it: it listens but isn't answering.
    proxy.hang_up_held();
    let mut told = (false, false);
    while told != (true, true) {
        match alice.next().await {
            ServerMsg::Error { id: None, message: e } if e.contains("work/1 is unreachable") => {
                if e.ends_with("your input wasn't delivered") {
                    told.1 = true;
                } else {
                    told.0 = true;
                }
            }
            ServerMsg::Output(_) | ServerMsg::Presence(_) | ServerMsg::ControlMoved(_) => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(d.input_held("work"), Some(0), "dropped");

    // It answers again: the terminal carries on, without the dropped keys.
    proxy.forward.store(true, Ordering::SeqCst);
    let mut bob = Client::connect(&d).await;
    bob.status_until(all_answering).await;
    alice.send(ClientMsg::Input(b"again\r".to_vec().into())).await;
    alice.until_screen_shows("again").await;
    assert!(!alice.screen.text().contains("lost-keys"), "{}", alice.screen.text());
    proxy.task.abort();
}

/// A driver's new size given while the daemon reaches the holder again
/// (not unreachable) reaches the terminal's PTY once it is reached: the
/// program sees the size the screen has.
#[tokio::test]
async fn a_drivers_size_given_while_a_holder_is_reached_again_reaches_the_terminal_when_it_is() {
    let home = Scratch::new();
    // Says its PTY's size ("rows cols") for each line typed.
    let script = "stty -echo; echo ready-$((1+1)); while read line; do stty size; done";
    let (proxy, d, mut alice) = proxied(&home.0, script).await;
    // Its screen was rebuilt (approximate), so it is nudged a row smaller
    // for a moment: wait until it has its own size again.
    alice.until_screen_shows("ready-2").await;
    while alice.size_said().await != "24 80" {}
    proxy.hold();
    proxy.cut();
    proxy.until_accepted(2).await;
    alice.send(ClientMsg::Resize { id: 0, cols: 100, rows: 30 }).await;
    // (The status answer comes after the resize was handled: one connection.)
    alice.status().await;

    proxy.let_through();
    Client::connect(&d).await.status_until(all_answering).await;
    assert_eq!(alice.size_said().await, "30 100", "the program sees the screen's size");
    proxy.task.abort();
}

impl Client {
    /// Type a line into a program that says its PTY's size for each, and
    /// return what it says.
    async fn size_said(&mut self) -> String {
        self.send(ClientMsg::Input(b"size\r".to_vec().into())).await;
        let mut out = Vec::new();
        loop {
            if let ServerMsg::Output(b) = self.next().await {
                out.extend_from_slice(&b);
            }
            if let Some(end) = out.windows(2).position(|w| w == b"\r\n") {
                return String::from_utf8_lossy(&out[..end]).into_owned();
            }
        }
    }
}

#[tokio::test]
async fn a_drivers_size_given_while_unreachable_reaches_the_terminal_when_it_answers() {
    let home = Scratch::new();
    let real = home.0.join("real.sock");
    standalone_holder(&real, "aaaaaaaaaaaa");
    // Says its PTY's size ("rows cols") for each line typed.
    start_in_holder(&real, "work", "echo ready-$((1+1)); while read line; do stty size; done", "ready-2").await;
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    let proxy = Proxy::start(&home.0.join("holders").join("in-process-proxy.sock"), real);
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.attach("work").await;

    // Unreachable: the driver's new window can't reach the PTY yet.
    proxy.forward.store(false, Ordering::SeqCst);
    proxy.cut();
    let mut bob = Client::connect(&d).await;
    bob.status_until(|s| s.terminals.first().is_some_and(|t| t.unreachable)).await;
    assert!(matches!(alice.reply().await, ServerMsg::Error { message: e, .. } if e.contains("work/1 is unreachable")));
    alice.send(ClientMsg::Resize { id: 0, cols: 100, rows: 30 }).await;
    // (The status answer comes after the resize was handled: one connection.)
    alice.status().await;

    // It answers: the terminal takes the driver's size, and says so.
    let tried = proxy.accepted();
    proxy.forward.store(true, Ordering::SeqCst);
    proxy.until_accepted(tried + 1).await;
    bob.status_until(all_answering).await;
    loop {
        if let ServerMsg::Presence(p) = alice.next().await
            && (p.cols, p.rows) == (100, 30)
        {
            break;
        }
    }
    alice.send(ClientMsg::Input(b"size\r".to_vec().into())).await;
    alice.until_screen_shows("30 100").await;
    bob.end("work").await;
    proxy.task.abort();
}

#[tokio::test]
async fn a_holder_that_isnt_answering_during_a_restart_keeps_its_terminals_and_their_exact_screens() {
    let home = Scratch::new();
    let later = fifo(&home.0);
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    let script = format!("printf 'before-%s\\n' $((40+2)); cat {}; exec cat", later.display());
    alice.create("work", &["/bin/sh", "-c", &script]).await;
    alice.attach("work").await;
    alice.until_screen_shows("before-42").await;
    assert_eq!(
        alice.hand_over(build("bbbbbbbbbbbb"), false, false).await,
        ServerMsg::HandoverOk { id: 1, terminals: 1 }
    );

    // The holder keeps running, but the next daemon gets no answer from
    // its socket: a proxy there that hangs up until told to forward.
    let socket = holder_socket(&home.0);
    let real = home.0.join("real.sock");
    std::fs::rename(&socket, &real).unwrap();
    let proxy = Proxy::start(&socket, real);
    proxy.forward.store(false, Ordering::SeqCst);

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    let status = bob.status().await;
    assert!(status.lost.is_empty(), "never reported lost: {status:?}");
    assert_eq!(status.terminals.len(), 1, "{status:?}");
    assert!(status.terminals[0].unreachable, "{status:?}");
    let holder = status.holders.iter().find(|h| h.problem.is_some()).expect("the holder is listed");
    assert_eq!((holder.build.as_str(), holder.terminals), ("aaaaaaaaaaaa", 1), "{status:?}");
    assert!(state::restart_file(&home.0).exists(), "its saved screen is kept");
    // Its saved screen is shown, and it can't be driven or ended yet.
    bob.attach("work").await;
    assert!(bob.screen.text().contains("before-42"), "{}", bob.screen.text());
    assert!(matches!(bob.next().await, ServerMsg::Error { message: e, .. } if e.contains("unreachable")));
    bob.send(ClientMsg::Input(b"too-early\r".to_vec().into())).await;
    assert!(matches!(bob.reply().await, ServerMsg::Error { message: e, .. } if e.contains("wasn't delivered")));
    // Printed while no daemon reaches it: the holder keeps it.
    write_fifo(later, b"while-unreachable\n".to_vec()).await;

    // It answers: the saved screen plus what the holder kept, exactly.
    let tried = proxy.accepted();
    proxy.forward.store(true, Ordering::SeqCst);
    proxy.until_accepted(tried + 1).await;
    let status = bob.status_until(all_answering).await;
    assert!(status.lost.is_empty() && status.terminals[0].approximate.is_none(), "{status:?}");
    bob.until_screen_shows("while-unreachable").await;
    let text = bob.screen.text();
    assert!(text.starts_with("before-42\nwhile-unreachable"), "exactly once each: {text:?}");
    assert!(!bob.approximate, "the kept screen is exact");
    assert!(!state::restart_file(&home.0).exists(), "the kept screen was taken over");
    bob.send(ClientMsg::Input(b"still-here\r".to_vec().into())).await;
    bob.until_screen_shows("still-here").await;
    bob.end("work").await;
    proxy.task.abort();
}

#[tokio::test]
async fn a_holder_that_keeps_hanging_up_is_reached_again_with_a_growing_wait() {
    let home = Scratch::new();
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    let path = home.0.join("holders").join("in-process-flap.sock");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    // A holder of legacy (no major file) with one terminal that hangs up
    // as soon as it has said so.
    let (at_tx, mut at) = tokio::sync::mpsc::unbounded_channel::<tokio::time::Instant>();
    let flapping = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let _ = at_tx.send(tokio::time::Instant::now());
            let (r, w) = stream.into_split();
            let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
            let _: Option<legacy::Hello> = proto::recv(&mut rd).await.unwrap_or_default();
            let hello = legacy_holder::hello(legacy::REVISION, "aaaaaaaaaaaa", 77);
            let held = legacy_holder::held(1, "flap", "fake", 0);
            let _ = proto::send(&mut wr, &hello).await;
            let _ = proto::send(&mut wr, &legacy::FromHolder::Terminals(vec![held])).await;
            let _ = proto::send(&mut wr, &legacy::FromHolder::StartedFolders(vec![])).await;
        }
    });

    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    // The first connection (adopting it), one at once when it breaks, then
    // waits of 100, 200, 400 and 800 ms: not a tight loop.
    let mut times = Vec::new();
    while times.len() < 6 {
        times.push(timeout(WAIT, at.recv()).await.expect("it was tried again").unwrap());
    }
    let gaps: Vec<Duration> = times.windows(2).map(|w| w[1] - w[0]).collect();
    for (gap, least) in gaps[1..].iter().zip([100, 200, 400, 800]) {
        assert!(*gap >= Duration::from_millis(least * 9 / 10), "{gaps:?}");
    }
    let mut alice = Client::connect(&d).await;
    let status = alice.status().await;
    assert!(status.lost.is_empty() && status.terminals.len() == 1, "kept, not lost: {status:?}");

    // Then it dies: nothing listens any more, and only now is it lost.
    flapping.abort();
    let _ = flapping.await;
    let status = alice.status_until(|s| !s.lost.is_empty()).await;
    assert_eq!(status.lost, ["flap/1"], "{status:?}");
    assert!(status.terminals.is_empty() && status.holders.is_empty(), "{status:?}");
}

// Scrollback across restarts (a planned
// restart saves the full snapshot). No person is shown scrollback yet (a
// joiner gets a redraw, which has none), so this checks what the daemon
// serves the next daemon: the snapshot it saves on its own handover.

/// The saved screen of terminal `name` in `home`'s restart.state, decoded.
fn saved_screen(home: &Path, name: &str) -> yori_vt::Screen {
    let Some(r) = state::load_restart(home).unwrap().value() else { panic!("nothing saved") };
    let s = r.screens.into_iter().find(|s| s.name == format!("{name}/1")).expect("its screen was saved");
    let state::SavedImage::Snapshot { format, ghostty, bytes } = s.screen else { panic!("saved as a redraw") };
    assert_eq!(Some(format), yori_vt::snapshot_format(&bytes));
    assert_eq!(ghostty, yori_vt::GHOSTTY_COMMIT);
    yori_vt::Screen::from_snapshot(&bytes).unwrap()
}

#[tokio::test]
async fn scrollback_from_before_a_restart_is_still_there_after_it() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    let script = "for i in $(seq 1 60); do echo scrolled-$i; done; exec cat";
    alice.create("long", &["/bin/sh", "-c", script]).await;
    alice.attach("long").await;
    alice.until_screen_shows("scrolled-60").await;
    assert!(!alice.screen.text().contains("scrolled-1\n"), "line 1 has scrolled off the visible screen");
    alice.hand_over(build("bbbbbbbbbbbb"), false, false).await;
    assert_eq!(saved_screen(&home.0, "long").scrollback()[0], "scrolled-1", "saved with its scrollback");

    // The next daemon restores it, scrollback and all, and carries on.
    let middle = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&middle).await;
    bob.attach("long").await;
    bob.until_screen_shows("scrolled-60").await;
    assert!(!bob.approximate);
    bob.send(ClientMsg::Input(b"typed-after\r".to_vec().into())).await;
    bob.until_screen_shows("typed-after").await;

    // What it serves the daemon after it: line 1, from before the first
    // restart, is still in the scrollback.
    bob.hand_over(build("cccccccccccc"), false, false).await;
    let screen = saved_screen(&home.0, "long");
    assert_eq!(screen.scrollback()[0], "scrolled-1", "{:?}", &screen.scrollback()[..3]);
    assert!(screen.text().contains("typed-after"), "{}", screen.text());

    let last = daemon(&home.0, build("cccccccccccc")).await;
    Client::connect(&last).await.end("long").await;
}

#[tokio::test]
async fn a_saved_screen_that_cant_be_restored_is_rebuilt_never_ended() {
    let home = Scratch::new();
    let one = home.0.join("holders").join("in-process-one.sock");
    let two = home.0.join("holders").join("in-process-two.sock");
    let (h1, h2) = (standalone_holder(&one, "aaaaaaaaaaaa"), standalone_holder(&two, "aaaaaaaaaaaa"));
    start_in_holder(&one, "damaged", "echo still-here-$((1+1)); exec cat", "still-here-2").await;
    start_in_holder(&two, "foreign", "echo also-here-$((2+2)); exec cat", "also-here-4").await;
    let snapshot = |format, bytes: &[u8]| state::SavedImage::Snapshot {
        format,
        ghostty: "a different ghostty".into(),
        bytes: bytes.to_vec(),
    };
    let screen = |name: &str, instance, image| state::SavedScreen {
        holder: "aaaaaaaaaaaa".into(),
        instance,
        terminal: 1,
        name: name.into(),
        cols: 80,
        rows: 24,
        offset: 0,
        screen: image,
        approximate: None,
        command: "cat".into(),
        socket: None,
        agent: Default::default(),
    };
    let mut good = yori_vt::Screen::new(80, 24).unwrap();
    good.feed(b"from the snapshot");
    let ours = yori_vt::snapshot_format(&good.snapshot().unwrap()).unwrap();
    let saved = state::Restart {
        events: None,
        forwards: Vec::new(),
        saved_by: (&build("aaaaaaaaaaaa")).into(),
        screens: vec![
            screen("damaged", h1.instance(), snapshot(ours, b"GHOSTSNP\x01\x00 not records")),
            screen("foreign", h2.instance(), snapshot(ours + 1, &good.snapshot().unwrap())),
        ],
    };
    state::make_dir(&home.0).unwrap();
    state::save_restart(&home.0, &saved, &mut Default::default()).unwrap();

    let d = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut alice = Client::connect(&d).await;
    let status = alice.status().await;
    let why = |name: &str| {
        let t = status
            .terminals
            .iter()
            .find(|t| t.name == format!("{name}/1"))
            .unwrap_or_else(|| panic!("{name} kept: {status:?}"));
        t.approximate.clone().unwrap_or_default()
    };
    assert!(why("damaged").contains("couldn't be read"), "{}", why("damaged"));
    assert!(why("foreign").contains("snapshot format"), "{}", why("foreign"));
    // Rebuilt from the holders' output, and the programs still run.
    for (name, seen) in [("damaged", "still-here-2"), ("foreign", "also-here-4")] {
        let mut bob = Client::connect(&d).await;
        bob.attach(name).await;
        bob.until_screen_shows(seen).await;
        bob.send(ClientMsg::Input(b"alive\r".to_vec().into())).await;
        bob.until_screen_shows("alive").await;
        bob.end(name).await;
    }
}

#[tokio::test]
async fn an_approximate_screen_is_nudged_so_a_full_screen_program_draws_itself_again() {
    let home = Scratch::new();
    let (tall, flat) =
        (home.0.join("holders").join("in-process-tall.sock"), home.0.join("holders").join("in-process-flat.sock"));
    let _holders = (standalone_holder(&tall, "aaaaaaaaaaaa"), standalone_holder(&flat, "aaaaaaaaaaaa"));
    // Like a full-screen program: it draws the whole screen again, from a
    // cleared one, each time its size changes.
    let script = "trap 'n=$((n+1)); printf \"\\033[H\\033[2Jdrawn-%s-at-%s-rows\" $n $(stty size | cut -d\" \" -f1)' WINCH; \
                  printf first-screen; while :; do sleep 1 & wait; done";
    start_sized_in_holder(&tall, "tall", script, "first-screen", 24).await;
    start_sized_in_holder(&flat, "flat", script, "first-screen", 1).await;

    // The daemon stopped without saving the screens: they are rebuilt from
    // the holders' output, approximate, and nudged.
    let d = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&d).await;
    bob.attach("tall").await;
    bob.until_screen_shows("-at-24-rows").await;
    let text = bob.screen.text();
    assert!(text.starts_with("drawn-") && !text.contains("first-screen"), "drawn again, whole: {text:?}");
    assert_eq!(bob.screen.size(), (80, 24), "the size it had");
    let status = bob.status().await;
    assert!(status.terminals.iter().all(|t| t.approximate.is_some()), "still marked approximate: {status:?}");

    // One row high: left alone (a viewer, so attaching doesn't resize it).
    let mut kai = Client::connect_in(&d, "flat", Role::Viewer).await;
    kai.attach("flat").await;
    let text = kai.screen.text();
    assert!(text.contains("first-screen") && !text.contains("drawn-"), "not nudged: {text:?}");
    bob.end("tall").await;
    bob.end("flat").await;
}

#[tokio::test]
async fn damaged_terminal_records_are_moved_aside_never_written_over() {
    let home = Scratch::new();
    std::fs::create_dir_all(home.0.join("state")).unwrap();
    let damaged = [0, 0, 0, 2, 0xff, 0xff, 0xff];
    state::make_dir(&home.0).unwrap();
    state::write_atomic(&state::terminals_file(&home.0), &damaged).unwrap();

    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let aside: Vec<PathBuf> = std::fs::read_dir(home.0.join("state"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("terminals.state.corrupt-"))
        .collect();
    assert_eq!(aside.len(), 1, "moved aside once: {aside:?}");
    assert_eq!(std::fs::read(&aside[0]).unwrap(), damaged, "kept as it was");
    // The daemon carries on.
    let mut alice = Client::connect(&d).await;
    alice.create("work", &["cat"]).await;
    alice.end("work").await;
}

#[tokio::test]
async fn without_cgroups_each_program_gets_rlimit_nproc_and_status_says_per_user() {
    // In-process holders have no systemd scope: the fallback. A tiny cap,
    // read back with the shell's builtins (a fork might be refused by it;
    // dash calls it `ulimit -p`).
    let home = Scratch::new();
    let mut config = Config::new(Some(home.0.clone()), None, build("aaaaaaaaaaaa"), Launch::InProcess, Vec::new());
    config.limits.process_cap = 32;
    // A user far below the cap (the real count would be above 32).
    config.limits.user_tasks = || Some(1);
    let d = started(config).await;
    let mut alice = Client::connect(&d).await;
    alice
        .create(
            "capped",
            &["/bin/sh", "-c", "printf nproc-; ulimit -u 2>/dev/null || ulimit -p; echo the-end; exec cat"],
        )
        .await;
    alice.attach("capped").await;
    alice.until_screen_shows("the-end").await;
    let screen = alice.screen.text();
    let (soft, _) = yori_daemon::platform::limits::nproc_limit(32).unwrap();
    assert!(screen.contains(&format!("nproc-{soft}")), "{screen}");
    let (_, limits) = alice.status_and_limits().await;
    match &limits.memory {
        yori_proto::MemoryGuard::None { why } => assert!(why.contains("inside another program"), "{why}"),
        other => panic!("an in-process daemon has no memory guard: {other:?}"),
    }
    let t = limits.terminals.iter().find(|t| t.name == "capped/1").expect("the terminal's limits");
    match &t.cap {
        Some(yori_proto::ProcessCap::Rlimit { max, why }) => {
            assert_eq!(*max, soft);
            assert!(why.contains("systemd scope"), "{why}");
        }
        other => panic!("expected RLIMIT_NPROC, got {other:?}"),
    }
    assert!(!t.hit, "an rlimit can't tell whether it was hit");
    assert!(matches!(&limits.holders[0].cap, Some(yori_proto::ProcessCap::Rlimit { .. })), "{limits:?}");
    alice.end("capped").await;
}

#[tokio::test]
async fn without_cgroups_a_user_already_near_the_cap_gets_none_and_is_told_why() {
    // A count given, not thousands of real processes: 4000 is within an
    // eighth of a 4096 cap (or over a lower limit the user already has).
    let home = Scratch::new();
    let mut config = Config::new(Some(home.0.clone()), None, build("aaaaaaaaaaaa"), Launch::InProcess, Vec::new());
    config.limits.user_tasks = || Some(4000);
    let (log, said) = {
        let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let into = said.clone();
        (yori_daemon::Log::to(move |m| into.lock().unwrap().push(m.to_string())), said)
    };
    config.log = log;
    let d = started(config).await;
    let (soft, _) = yori_daemon::platform::limits::nproc_limit(yori_daemon::platform::limits::PROCESS_CAP).unwrap();
    if soft < u64::from(yori_daemon::platform::limits::PROCESS_CAP) {
        // Their own lower limit stays and is said so (a unit test covers it).
        eprintln!("skipped: this user's own RLIMIT_NPROC ({soft}) is below the cap");
        return;
    }
    // What RLIMIT_NPROC counts: threads too on Linux, processes elsewhere.
    let counted = if cfg!(target_os = "linux") { "processes and threads" } else { "processes" };
    let why = format!("you already run 4000 {counted} (a per-user cap of {soft} would block you)");
    let startup = d.limits_said().await;
    assert!(startup.iter().any(|l| l.contains(&format!("no process cap: {why}"))), "{startup:?}");

    let mut alice = Client::connect(&d).await;
    // The program keeps the limit it was started with: Yori set none.
    alice
        .create("busy", &["/bin/sh", "-c", "printf nproc-; ulimit -u 2>/dev/null || ulimit -p; echo the-end; exec cat"])
        .await;
    alice.attach("busy").await;
    alice.until_screen_shows("the-end").await;
    // SAFETY: a zeroed plain-data struct for getrlimit to fill, and a valid resource.
    let mine = unsafe {
        let mut now: libc::rlimit = std::mem::zeroed();
        assert_eq!(libc::getrlimit(libc::RLIMIT_NPROC, &mut now), 0);
        now.rlim_cur
    };
    let mine = if mine == libc::RLIM_INFINITY { "unlimited".to_string() } else { mine.to_string() };
    let screen = alice.screen.text();
    assert!(screen.contains(&format!("nproc-{mine}")), "the user's own limit, not {soft}: {screen}");
    let (_, limits) = alice.status_and_limits().await;
    let t = limits.terminals.iter().find(|t| t.name == "busy/1").expect("the terminal's limits");
    assert_eq!(t.cap, Some(yori_proto::ProcessCap::None { why: why.clone() }), "{limits:?}");
    assert_eq!(limits.holders[0].cap, Some(yori_proto::ProcessCap::None { why: why.clone() }), "{limits:?}");
    let logged = said.lock().unwrap().clone();
    assert!(logged.iter().any(|l| l.ends_with(&format!(": no process cap: {why}"))), "{logged:?}");
    alice.end("busy").await;
}

/// Each session as a restart must keep it: its id and name, and its
/// terminals' ids, numbers and names, in order. None of it ever changes.
type Kept = Vec<(u64, String, Vec<(u64, u32, Option<String>)>)>;

/// What `sessions.state` keeps, once it keeps `n` sessions: the daemon
/// writes it off the async threads, a moment after a change.
async fn saved_sessions(home: &Path, n: usize) -> state::SessionsFile {
    // Once the time is up, what it keeps then (the caller's check says how it differs).
    let saved = eventually(WAIT, async || {
        let saved = state::load_sessions(home).unwrap().value().unwrap();
        if saved.sessions.len() == n { Ok(saved) } else { Err(saved) }
    })
    .await;
    saved.unwrap_or_else(|last| last)
}

async fn kept(c: &mut Client) -> Kept {
    c.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
    loop {
        if let ServerMsg::Snapshot { sessions: list, .. } = c.reply().await {
            return list
                .into_iter()
                .map(|s| (s.id, s.name, s.terminals.into_iter().map(|t| (t.id, t.number, t.name)).collect()))
                .collect();
        }
    }
}

#[tokio::test]
async fn sessions_come_back_whole_and_unchanged_after_a_restart_and_after_a_crash() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    alice.create("pair", &["cat"]).await;
    for name in [Some("tests"), None] {
        let start = ClientMsg::Start {
            id: 0,
            session: "pair".into(),
            name: name.map(str::to_string),
            command: Some(vec!["cat".into()]),
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        };
        alice.send(start).await;
        assert!(matches!(alice.reply().await, ServerMsg::Created { .. }));
    }
    alice.create("solo", &["cat"]).await;
    let before = kept(&mut alice).await;
    assert_eq!(before.len(), 2);
    assert_eq!(before[0].1, "pair");
    let terminals: Vec<(u32, Option<String>)> = before[0].2.iter().map(|t| (t.1, t.2.clone())).collect();
    assert_eq!(terminals, [(1, None), (2, Some("tests".to_string())), (3, None)]);
    // The sessions are kept in a file of their own.
    let saved = saved_sessions(&home.0, 2).await;
    let saved: Vec<(u64, &str)> = saved.sessions.iter().map(|s| (s.id, s.name.as_str())).collect();
    assert_eq!(saved, [(before[0].0, "pair"), (before[1].0, "solo")]);

    // A planned restart.
    assert_eq!(
        alice.hand_over(build("bbbbbbbbbbbb"), false, false).await,
        ServerMsg::HandoverOk { id: 1, terminals: 4 }
    );
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    assert_eq!(kept(&mut bob).await, before, "ids, names and numbers all as they were");
    // Nothing new takes the id of one that came back.
    bob.create("fresh", &["cat"]).await;
    let now = kept(&mut bob).await;
    let fresh = now.iter().find(|s| s.1 == "fresh").unwrap();
    let old_ids: Vec<u64> = before.iter().flat_map(|s| std::iter::once(s.0).chain(s.2.iter().map(|t| t.0))).collect();
    assert!(!old_ids.contains(&fresh.0) && !old_ids.contains(&fresh.2[0].0), "{now:?}");
    bob.end("fresh").await;
    // Exited, it stays listed until removed.
    bob.send(ClientMsg::Remove { id: 0, terminal: "fresh".into() }).await;
    while kept(&mut bob).await.iter().any(|s| s.1 == "fresh") {}

    // A crash saves no screens: only the records and the sessions, kept as
    // they change, say where each terminal belongs.
    assert!(matches!(bob.hand_over(build("cccccccccccc"), false, false).await, ServerMsg::HandoverOk { .. }));
    std::fs::remove_file(state::restart_file(&home.0)).unwrap();
    let after = daemon(&home.0, build("cccccccccccc")).await;
    let mut carol = Client::connect(&after).await;
    assert_eq!(kept(&mut carol).await, before);
    // By id, too.
    let tests = yori_proto::id_address(before[0].2[1].0);
    carol.attach(&tests).await;
    for t in ["pair/1", "pair/tests", "pair/3", "solo"] {
        carol.send(ClientMsg::Kill { id: 0, terminal: t.into() }).await;
    }
    // Exited, they stay listed until removed.
    eventually(WAIT, async || {
        carol.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
        match carol.reply().await {
            ServerMsg::Snapshot { sessions: list, .. }
                if list
                    .iter()
                    .flat_map(|s| &s.terminals)
                    .all(|t| matches!(t.state, yori_proto::TerminalState::Exited { .. })) =>
            {
                Ok(())
            }
            other => Err(other),
        }
    })
    .await
    .unwrap_or_else(|last| panic!("not all exited: {last:?}"));
    for t in ["pair/1", "pair/tests", "pair/3", "solo"] {
        carol.send(ClientMsg::Remove { id: 0, terminal: t.into() }).await;
    }
    // (A snapshot answered while her channel said `Exited` may come first.)
    let mut tries = 0;
    while !kept(&mut carol).await.is_empty() {
        tries += 1;
        assert!(tries < 50, "still listed once removed");
    }
}

#[tokio::test]
async fn format_4_state_from_the_first_sessions_builds_comes_back_in_sessions_state() {
    // As a format 4 daemon left it: each record held its whole session,
    // and its terminal runs on in a holder of legacy at an older revision.
    let home = Scratch::new();
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    let listener = tokio::net::UnixListener::bind(home.0.join("holders").join("4343.sock")).unwrap();
    let (said, _heard) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(legacy_holder::serve(listener, 2, "pair/1".into(), said));
    let session = 0x0000_0000_0000_0b0b_u64;
    type V4 = (
        Option<String>,
        u64,
        u64,
        String,
        String,
        // The program's session as legacy wrote it: its id, when it started.
        Option<(u32, Option<u64>)>,
        Option<String>,
        Option<(u64, String, bool, String, u32, Option<String>)>,
    );
    let v4: (Vec<V4>,) = (vec![(
        Some("4343.sock".into()),
        legacy_holder::INSTANCE,
        1,
        "pair/1".into(),
        yori_daemon::holder::sweep::new_token().unwrap(),
        None,
        None,
        Some((session, "pair".into(), false, "pair".into(), 1, None)),
    )],);
    let mut bytes = 4u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&v4).unwrap());
    state::make_dir(&home.0).unwrap();
    state::write_atomic(&state::terminals_file(&home.0), &bytes).unwrap();

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    let now = kept(&mut bob).await;
    assert_eq!((now[0].0, now[0].1.as_str(), now[0].2[0].1), (session, "pair", 1), "{now:?}");
    let saved = saved_sessions(&home.0, 1).await;
    assert_eq!(saved.sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["pair"], "in its own file now");
    bob.end("pair").await;
}

#[tokio::test]
async fn no_state_is_written_into_a_home_once_it_goes_or_once_the_daemon_stops_writing() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("one", &["cat"]).await;
    assert_eq!(saved_sessions(&home.0, 1).await.sessions.len(), 1, "its state is kept as it changes");
    let create = |name: &str| {
        let folder = home.0.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let (command, cwd) = (Some(vec!["cat".to_string()]), Some(folder.display().to_string()));
        ClientMsg::Create { id: 0, name: None, command, cwd, cols: 80, rows: 24, keep: None, conversation: None }
    };

    // Its state folder goes (as when a test removes its scratch home): a
    // terminal that can't be written down isn't started, and nothing makes the
    // folder again. Moved away in one step, so a write of `one`'s still under
    // way (its records, say) can't make removing it fail half way.
    std::fs::rename(home.0.join("state"), home.0.join("state-gone")).unwrap();
    alice.send(create("two")).await;
    assert!(matches!(alice.reply().await, ServerMsg::Error { message: e, .. } if e.contains("is gone")));
    assert!(!home.0.join("state").exists(), "state/ was made again");

    // Once it stops writing, nothing at all is written in its home, though
    // the folder is there again. Made only once it has stopped: a write that
    // began before (one of `one`'s, slow under load) is finished by then,
    // and would otherwise land in it before the stop, which is allowed.
    d.stop_writing();
    state::make_dir(&home.0).unwrap();
    alice.send(create("three")).await;
    assert!(matches!(alice.reply().await, ServerMsg::Error { message: e, .. } if e.contains("stopped writing")));
    alice.end("one").await;
    let written: Vec<_> = std::fs::read_dir(home.0.join("state")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(written.is_empty(), "written after it stopped: {written:?}");
}

/// Subscribe resuming after `after`: whether it was told it `Missed`
/// events, and the snapshot's epoch, seq and sessions (or, resumed, the
/// seq it resumed to and none).
async fn resume(c: &mut Client, after: yori_proto::Resume) -> (bool, u64, u64, Vec<yori_proto::SessionInfo>) {
    c.send(ClientMsg::Subscribe { id: 0, session: None, after: Some(after) }).await;
    match c.reply().await {
        ServerMsg::Resumed { seq, .. } => (false, after.epoch, seq, Vec::new()),
        ServerMsg::Missed => match c.reply().await {
            ServerMsg::Snapshot { epoch, seq, sessions, .. } => (true, epoch, seq, sessions),
            other => panic!("expected a Snapshot after Missed, got {other:?}"),
        },
        other => panic!("expected Resumed or Missed, got {other:?}"),
    }
}

#[tokio::test]
async fn the_event_seq_carries_on_across_a_planned_restart_and_a_crash_starts_a_new_epoch() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    alice.create("pair", &["cat"]).await;
    alice.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
    let ServerMsg::Snapshot { epoch, seq, sessions: before, .. } = alice.reply().await else { panic!("no snapshot") };
    assert!(seq > 0, "the session's start was an event");

    // A planned restart: the next daemon carries on in the same epoch, with
    // seqs after the last one's. It doesn't have the last one's events, so
    // a client resuming is told it missed them, with a fresh snapshot, and
    // can't resume from before the restart.
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    let (missed, again, later, sessions) = resume(&mut bob, yori_proto::Resume { epoch, seq }).await;
    assert!(missed && again == epoch && later > seq, "{missed} {again:x} {later} after {seq}");
    let ids = |l: &[yori_proto::SessionInfo]| -> Vec<(u64, Vec<u64>)> {
        l.iter().map(|s| (s.id, s.terminals.iter().map(|t| t.id).collect())).collect()
    };
    assert_eq!(ids(&sessions), ids(&before));
    assert!(!sessions[0].terminals[0].approximate, "a planned restart keeps the screen exact");
    // From where the new daemon is, it resumes.
    assert!(!resume(&mut bob, yori_proto::Resume { epoch, seq: later }).await.0);

    // A crash (the next daemon finds no screens or events saved): another
    // epoch, so a client takes the snapshot and drops what it had.
    assert!(matches!(bob.hand_over(build("cccccccccccc"), false, false).await, ServerMsg::HandoverOk { .. }));
    std::fs::remove_file(state::restart_file(&home.0)).unwrap();
    let after = daemon(&home.0, build("cccccccccccc")).await;
    let mut carol = Client::connect(&after).await;
    let (missed, other, _, sessions) = resume(&mut carol, yori_proto::Resume { epoch, seq: later }).await;
    assert!(missed && other != epoch, "a new epoch after a crash");
    assert_eq!(ids(&sessions), ids(&before), "the same sessions, by id");
    assert!(sessions[0].terminals[0].approximate, "its screen was rebuilt from what its holder kept");
    carol.end("pair").await;
}

#[tokio::test]
async fn changes_while_handing_over_never_let_a_client_resume_onto_the_next_daemons_history() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    alice.create("pair", &["cat"]).await;
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    // The old daemon runs on until it exits, and things change there.
    let mut late = Client::connect(&old).await;
    for _ in 0..20 {
        late.attach("pair").await;
        late.send(ClientMsg::Close).await;
        while late.reply().await != ServerMsg::Closed {}
    }
    // Where a client of the old daemon got to.
    let mut watcher = Client::connect(&old).await;
    watcher.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
    let ServerMsg::Snapshot { epoch, seq, .. } = watcher.reply().await else { panic!("no snapshot") };
    // The next daemon makes changes of its own, more of them.
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    bob.attach("pair").await;
    for cols in 0..50 {
        bob.send(ClientMsg::Resize { id: 0, cols: 60 + cols, rows: 24 }).await;
    }
    bob.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
    let ServerMsg::Snapshot { seq: now, .. } = bob.reply().await else { panic!("no snapshot") };
    assert!(now > seq, "{now} after {seq}");
    // Resuming from there is never resumed onto the next daemon's events.
    let mut carol = Client::connect(&new).await;
    let (missed, same, ..) = resume(&mut carol, yori_proto::Resume { epoch, seq }).await;
    assert!(missed && same == epoch, "resumed from seq {seq}, which the old daemon had after its handover");
    bob.end("pair").await;
}

/// Its home's `state/` folder can't be written while this is held.
struct Unwritable(PathBuf);

impl Unwritable {
    fn new(home: &Path) -> Unwritable {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = home.join("state");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        Unwritable(dir)
    }
}

impl Drop for Unwritable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

#[tokio::test]
async fn a_handover_whose_screens_cant_be_written_carries_on_in_a_new_epoch() {
    // The daemon treats every failure to save alike, since the file may be
    // in place even so (renamed in, then its folder's sync failed); this
    // makes the write fail at its start, the one way a test can.
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: permissions don't stop root from writing the state folder");
        return;
    }
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("pair", &["cat"]).await;
    alice.send(ClientMsg::Subscribe { id: 1, session: None, after: None }).await;
    let ServerMsg::Snapshot { epoch, seq, .. } = alice.reply().await else { panic!("no snapshot") };
    // Saving the screens fails: what was written can't be trusted to be gone.
    let unwritable = Unwritable::new(&home.0);
    let handed = alice.hand_over(build("bbbbbbbbbbbb"), true, false).await;
    assert!(matches!(handed, ServerMsg::Error { .. }), "{handed:?}");
    let mut fresh = None;
    while fresh.is_none() {
        match alice.next().await {
            ServerMsg::Missed => {}
            ServerMsg::Snapshot { id: None, epoch, seq, .. } => fresh = Some((epoch, seq)),
            ServerMsg::Event { .. }
            | ServerMsg::Output(_)
            | ServerMsg::Presence(_)
            | ServerMsg::ControlMoved(_)
            | ServerMsg::AccessChanged
            | ServerMsg::HistoryAdded { .. } => {}
            other => panic!("expected Missed and a fresh snapshot, got {other:?}"),
        }
    }
    drop(unwritable);
    // Its subscriber is told it missed what changed, in a new epoch: a
    // daemon that later starts from that file never numbers these again.
    let (now, later) = fresh.unwrap();
    assert_ne!(now, epoch, "still in the epoch the failed handover may have written");
    assert!(later >= seq);
    let mut bob = Client::connect(&d).await;
    let (missed, ..) = resume(&mut bob, yori_proto::Resume { epoch, seq }).await;
    assert!(missed, "resumed from the old epoch");
    alice.end("pair").await;
}

/// A new session `name` running `cat`, kept.
async fn create_kept(c: &mut Client, name: &str) {
    let folder = c.home.as_ref().expect("a daemon with a home").join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let cwd = Some(folder.display().to_string());
    let command = Some(vec!["cat".to_string()]);
    c.send(ClientMsg::Create {
        id: 0,
        name: None,
        command,
        cwd,
        cols: 80,
        rows: 24,
        keep: Some(true),
        conversation: None,
    })
    .await;
    assert_eq!(c.reply().await, ServerMsg::Created { id: 0, terminal: format!("{name}/1") });
}

/// Each listed terminal by session and number, with its state and keep flag.
async fn listed(c: &mut Client) -> Vec<(String, u32, yori_proto::TerminalState, bool)> {
    c.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
    loop {
        if let ServerMsg::Snapshot { sessions, .. } = c.reply().await {
            return sessions
                .into_iter()
                .flat_map(|s| s.terminals.into_iter().map(move |t| (s.name.clone(), t.number, t.state, t.keep)))
                .collect();
        }
    }
}

/// The terminals `sessions.state` names, by session and number, with their keep flag and whether they exited.
fn on_disk(home: &Path) -> Vec<(String, u32, bool, bool)> {
    let file = state::load_sessions(home).unwrap().value().unwrap();
    file.sessions
        .into_iter()
        .flat_map(|s| s.terminals.into_iter().map(move |t| (s.name.clone(), t.number, t.keep, t.ended.is_some())))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_exits_just_after_the_last_handover_write_is_listed_exited_by_the_next_daemon() {
    let home = Scratch::new();
    let (old, said) = daemon_logging(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    let later = fifo(&home.0);
    let script = format!("read line < '{}'; exit 7", later.display());
    alice.create("pair", &["/bin/sh", "-c", &script]).await;
    // The handover writes for the next daemon for the last time, then stops
    // before letting go of the holders: the program exits just then.
    let hold = old.pause_after_sealing();
    let mut asker = Asker::on(&old, Grant::Machine).await;
    let asked =
        ClientMsg::Handover { id: 1, successor: successor_of(&build("bbbbbbbbbbbb")), force: false, check: false };
    let handing = tokio::spawn(async move { asker.ask(asked).await });
    timeout(WAIT, hold.reached.notified()).await.expect("the handover never sealed");
    write_fifo(later, b"go\n".to_vec()).await;
    // Its holder says so, and the old daemon hears it: it leaves the
    // terminal alone, saying the next daemon lists it.
    let heard = "a terminal ended as this daemon handed over: the next daemon lists it";
    eventually(WAIT, async || holds(said.lock().unwrap().iter().any(|l| l.contains(heard))))
        .await
        .unwrap_or_else(|()| panic!("the old daemon never heard it end: {:?}", said.lock().unwrap()));
    hold.let_go();
    assert!(matches!(handing.await.unwrap(), ServerMsg::HandoverOk { .. }));
    drop(alice);
    // The next daemon finds it in its holder, ended: listed exited, code 7.
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    eventually(WAIT, async || {
        let now = listed(&mut bob).await;
        let exited = |(s, n, st, _): &(String, u32, yori_proto::TerminalState, bool)| {
            s == "pair" && *n == 1 && *st == yori_proto::TerminalState::Exited { code: Some(7), ended_by: None }
        };
        if now.iter().any(exited) { Ok(()) } else { Err(now) }
    })
    .await
    .unwrap_or_else(|now| panic!("not listed exited with code 7: {now:?}"));
}

/// Lets a hold go however the test ends, so no runtime thread is left blocked.
struct LetGo(Arc<yori_daemon::test_hooks::holds::HoldEnded>);

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.let_go();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_start_is_answered_only_once_the_file_says_it_started() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("other", &["cat"]).await;
    let mut bob = Client::connect(&d).await;
    // Alice's kept start is written down, pending; then the next write
    // (Bob's keep, or her start's own) takes the sessions file's lock and
    // stops before writing, so no background write can land meanwhile: only
    // a start that waits for its own write is answered once it says started.
    let first = d.pause_before_applying();
    let _first = LetGo(first.clone());
    let folder = home.0.join("pair");
    std::fs::create_dir_all(&folder).unwrap();
    let (command, cwd) = (Some(vec!["cat".to_string()]), Some(folder.display().to_string()));
    alice
        .send(ClientMsg::Create {
            id: 0,
            name: None,
            command,
            cwd,
            cols: 80,
            rows: 24,
            keep: Some(true),
            conversation: None,
        })
        .await;
    timeout(WAIT, first.reached.notified()).await.expect("its place was never written down");
    let second = d.pause_before_writing();
    let _second = LetGo(second.clone());
    bob.send(ClientMsg::Keep { id: 0, terminal: "other".into(), keep: true }).await;
    first.let_go();
    timeout(WAIT, second.reached.notified()).await.expect("nothing else was written down");
    let answer = match timeout(Duration::from_millis(500), alice.reply()).await {
        Ok(early) => early,
        Err(_) => {
            second.let_go();
            alice.reply().await
        }
    };
    // Read the moment `Created` came: not pending, kept.
    let file = state::load_sessions(&home.0).unwrap().value().unwrap();
    assert_eq!(answer, ServerMsg::Created { id: 0, terminal: "pair/1".into() });
    second.let_go();
    let entry = file.sessions.iter().flat_map(|s| &s.terminals).find(|e| e.keep && e.command == "cat").cloned();
    assert!(entry.as_ref().is_some_and(|e| !e.pending), "answered while the file says {entry:?}");
    alice.end("pair").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_start_whose_start_cant_be_written_down_is_refused_and_leaves_nothing_running() {
    use std::os::unix::fs::PermissionsExt as _;
    // SAFETY: geteuid has no memory effects. Root writes into a read-only folder anyway.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: running as root");
        return;
    }
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    let folder = home.0.join("pair");
    std::fs::create_dir_all(&folder).unwrap();
    // Its place and its record are written down, its program started;
    // then `state/` turns read-only, so the write saying it started can't
    // be made.
    let hold = d.pause_before_listing_start();
    let _go = LetGo(hold.clone());
    let (command, cwd) = (Some(vec!["cat".to_string()]), Some(folder.display().to_string()));
    alice
        .send(ClientMsg::Create {
            id: 0,
            name: None,
            command,
            cwd,
            cols: 80,
            rows: 24,
            keep: Some(true),
            conversation: None,
        })
        .await;
    timeout(WAIT, hold.reached.notified()).await.expect("its program never started");
    let dir = home.0.join("state");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    hold.let_go();
    let answer = alice.reply().await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        matches!(&answer, ServerMsg::Error { message: e, .. } if e.contains("it wasn't started")),
        "told {answer:?}"
    );
    // Nothing is listed or running, and the entry left on disk is pending,
    // so no daemon brings it back.
    assert!(listed(&mut alice).await.is_empty());
    assert!(alice.status().await.terminals.is_empty(), "the started program is still there");
    let file = state::load_sessions(&home.0).unwrap().value().unwrap();
    assert!(file.sessions.iter().flat_map(|s| &s.terminals).all(|e| e.pending), "{file:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remove_that_comes_as_the_terminal_exits_leaves_no_screen_behind() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("pair", &["cat"]).await;
    let id = state::load_sessions(&home.0).unwrap().value().unwrap().sessions[0].terminals[0].id;
    // It exits, and is removed before its last screen is written down.
    let mut settled = d.last_screens_settled();
    let hold = d.pause_before_removing_ended();
    alice.send(ClientMsg::Kill { id: 0, terminal: "pair".into() }).await;
    timeout(WAIT, hold.reached.notified()).await.expect("it never exited");
    let _go = LetGo(hold.clone());
    let mut bob = Client::connect(&d).await;
    bob.send(ClientMsg::Remove { id: 0, terminal: "pair".into() }).await;
    loop {
        match bob.next().await {
            ServerMsg::Done { .. } => break,
            ServerMsg::Error { message, .. } => panic!("an exited terminal is removed: {message}"),
            _ => {}
        }
    }
    hold.let_go();
    let screen = state::screens_dir(&home.0).join(format!("{id:016x}.screen"));
    // Its exit's writes run now: once its last screen is dealt with, none
    // was written.
    timeout(WAIT, settled.wait_for(|n| *n >= 1)).await.expect("its last screen was never dealt with").unwrap();
    assert!(!screen.exists(), "a removed terminal's screen was written after it went");
    assert!(listed(&mut bob).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_exits_as_a_daemon_starts_keeps_its_screen() {
    let home = Scratch::new();
    let first = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&first).await;
    let later = fifo(&home.0);
    let script = format!("echo last-words; read line < '{}'; exit 3", later.display());
    alice.create("pair", &["/bin/sh", "-c", &script]).await;
    alice.attach("pair").await;
    alice.until_screen_shows("last-words").await;
    let id = state::load_sessions(&home.0).unwrap().value().unwrap().sessions[0].terminals[0].id;
    // A restart, whose next daemon stops just before it prunes the
    // screens; the program exits then.
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    drop(alice);
    let mut config = Config::new(Some(home.0.clone()), None, build("bbbbbbbbbbbb"), Launch::InProcess, Vec::new());
    let hold = Arc::new(yori_daemon::test_hooks::holds::HoldEnded::default());
    config.before_pruning = Some(hold.clone());
    let _go = LetGo(hold.clone());
    let starting = tokio::spawn(started(config));
    timeout(WAIT, hold.reached.notified()).await.expect("the daemon never got to its pruning");
    write_fifo(later, b"go\n".to_vec()).await;
    let screen = state::screens_dir(&home.0).join(format!("{id:016x}.screen"));
    eventually(WAIT, async || holds(screen.exists())).await.expect("its last screen was never written");
    hold.let_go();
    let next = starting.await.unwrap();
    assert!(screen.exists(), "the start's pruning deleted the screen of a terminal that exited meanwhile");
    let mut bob = Client::connect(&next).await;
    let now = listed(&mut bob).await;
    assert!(
        now.iter()
            .any(|(s, _, st, _)| s == "pair"
                && *st == yori_proto::TerminalState::Exited { code: Some(3), ended_by: None })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keep_that_an_exit_overtakes_is_refused_not_done() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("pair", &["cat"]).await;
    // Alice's keep is written down; before it is made, the terminal exits.
    let hold = d.pause_before_applying();
    alice.send(ClientMsg::Keep { id: 0, terminal: "pair".into(), keep: true }).await;
    timeout(WAIT, hold.reached.notified()).await.expect("the keep never got written down");
    let mut bob = Client::connect(&d).await;
    bob.end("pair").await;
    hold.let_go();
    let answer = alice.reply().await;
    assert!(
        matches!(&answer, ServerMsg::Error { message: e, .. } if e.contains("has ended, so it can't be kept")),
        "told {answer:?}"
    );
    // Nothing says it is kept: not the listing, and, once written again, not the file.
    let now = listed(&mut bob).await;
    assert!(now.iter().all(|(_, _, _, keep)| !keep), "{now:?}");
    eventually(WAIT, async || {
        let now = on_disk(&home.0);
        if now == [("pair".to_string(), 1, false, true)] { Ok(()) } else { Err(now) }
    })
    .await
    .unwrap_or_else(|now| panic!("on disk: {now:?}"));
}

#[tokio::test]
async fn exited_screens_are_kept_when_the_sessions_file_is_a_newer_builds_or_was_damaged() {
    for (case, header) in [("newer", 99u32), ("damaged", yori_daemon::version::STATE_FORMAT)] {
        let home = Scratch::new();
        state::make_dir(&home.0).unwrap();
        // Two exited terminals' screens, which only the sessions file names.
        for id in [0x11u64, 0x22] {
            state::save_screen(&home.0, id, b"last screen").unwrap();
        }
        // A later release's file, or one of this format that can't be decoded.
        let mut bytes = header.to_be_bytes().to_vec();
        bytes.extend([0xff; 16]);
        std::fs::write(state::sessions_file(&home.0), &bytes).unwrap();
        let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
        let mut alice = Client::connect(&d).await;
        assert!(listed(&mut alice).await.is_empty(), "{case}");
        let mut left: Vec<_> =
            std::fs::read_dir(state::screens_dir(&home.0)).unwrap().flatten().map(|e| e.file_name()).collect();
        left.sort();
        assert_eq!(left.len(), 2, "{case}: the screens the file names were deleted: {left:?}");
        let aside = std::fs::read_dir(home.0.join("state"))
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("sessions.state.corrupt-"));
        match case {
            "newer" => assert_eq!(std::fs::read(state::sessions_file(&home.0)).unwrap(), bytes, "left as it is"),
            _ => assert!(aside, "the damaged file was moved aside"),
        }
        d.stop_writing();
    }
}

#[tokio::test]
async fn a_refused_kept_start_never_comes_back_after_a_crash_nor_does_one_left_pending() {
    // `yori new --keep -- /nonexistent`: written down first, then refused.
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    let folder = home.0.join("tmp");
    std::fs::create_dir_all(&folder).unwrap();
    let (command, cwd) = (Some(vec!["/nonexistent-xyz".to_string()]), Some(folder.display().to_string()));
    alice
        .send(ClientMsg::Create {
            id: 0,
            name: None,
            command,
            cwd,
            cols: 80,
            rows: 24,
            keep: Some(true),
            conversation: None,
        })
        .await;
    let refused = alice.reply().await;
    assert!(matches!(refused, ServerMsg::Error { .. }), "{refused:?}");
    assert!(listed(&mut alice).await.is_empty(), "nothing is listed");
    // The sessions file says so as the refusal comes, not at a later change.
    assert_eq!(on_disk(&home.0), [], "the refused start is still written down");
    // A crash (no handover), and the next daemon: nothing comes back.
    d.stop_writing();
    drop(alice);
    drop(d);
    let next = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut bob = Client::connect(&next).await;
    assert!(listed(&mut bob).await.is_empty(), "a refused start came back after a crash");
    next.stop_writing();
    drop(bob);
    drop(next);

    // Had even that write failed, its entry would be left pending: a daemon
    // starting never brings a pending one back.
    let pending = state::TerminalEntry {
        id: 0x1234,
        number: 1,
        name: None,
        command: "/nonexistent-xyz".into(),
        keep: true,
        folder: Some(folder.display().to_string()),
        ended: None,
        pending: true,
        started_by: yori_daemon::RecordedStarter::Unnamed,
        token_hash: None,
        started_name: None,
        parent: None,
        outlive: false,
        conversation: None,
        mic_ready: false,
    };
    let session = state::SessionRecord { id: 0x99, name: "tmp".into(), terminals: vec![pending] };
    state::save_sessions(&home.0, &state::SessionsFile { sessions: vec![session] }, &mut Default::default()).unwrap();
    let last = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut carol = Client::connect(&last).await;
    assert!(listed(&mut carol).await.is_empty(), "a pending entry came back as a shell");
}

#[tokio::test]
async fn a_daemon_that_handed_over_refuses_remove_keep_exec_files_and_put_and_writes_the_sessions_no_more() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    create_kept(&mut alice, "pair").await;
    alice.create("gone", &["cat"]).await;
    alice.end("gone").await;
    let mut late = Client::connect(&old).await;
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let before = std::fs::read(state::sessions_file(&home.0)).unwrap();
    assert_eq!(on_disk(&home.0), [("pair".into(), 1, true, false), ("gone".into(), 1, false, true)]);

    // A late client of the old daemon: refused, and nothing written.
    late.send(ClientMsg::Remove { id: 0, terminal: "gone".into() }).await;
    assert!(matches!(late.reply().await, ServerMsg::Error { message: e, .. } if e.contains("restarting")));
    late.send(ClientMsg::Keep { id: 0, terminal: "pair".into(), keep: false }).await;
    assert!(matches!(late.reply().await, ServerMsg::Error { message: e, .. } if e.contains("restarting")));
    // So are execs, file requests and puts: nothing
    // runs, nothing is read or written, no channel is opened.
    let (file, folder) = (home.0.join("notes.md"), home.0.display().to_string());
    std::fs::write(&file, b"kept\n").unwrap();
    let path = file.display().to_string();
    let edit = vec![yori_proto::Replace { old: "kept".into(), new: "lost".into() }];
    let argv = vec!["sh".into(), "-c".into(), "echo ran > ran".into()];
    for ask in [
        ClientMsg::Exec { id: 0, argv, cwd: Some(folder.clone()), env: vec![], stdin: None, timeout: None },
        ClientMsg::ReadFile { id: 0, path: path.clone() },
        ClientMsg::WriteFile { id: 0, path: path.clone(), size: 1, unchanged: None },
        ClientMsg::EditFile { id: 0, path: path.clone(), edits: edit, unchanged: None },
        ClientMsg::ListFolder { id: 0, path: folder },
        ClientMsg::Put { id: 0, terminal: "pair".into(), name: "a.txt".into(), size: 1 },
    ] {
        let what = format!("{ask:?}");
        late.send(ask).await;
        let answer = late.reply().await;
        assert!(
            matches!(&answer, ServerMsg::Error { message: e, .. } if e.contains("restarting")),
            "{what}: {answer:?}"
        );
    }
    assert_eq!(std::fs::read(&file).unwrap(), b"kept\n", "nothing was written");
    assert!(!home.0.join("ran").exists(), "nothing ran");
    // Nothing can still be on its way: the handover sealed the file under
    // its lock, and every write checks the seal under that lock.
    assert_eq!(std::fs::read(state::sessions_file(&home.0)).unwrap(), before, "the old daemon wrote nothing more");

    // The new daemon has it all as it was.
    let mut bob = Client::connect(&new).await;
    let exited = |s: &yori_proto::TerminalState| matches!(s, yori_proto::TerminalState::Exited { .. });
    let now = listed(&mut bob).await;
    assert!(now.iter().any(|(s, n, st, keep)| s == "pair" && *n == 1 && *keep && !exited(st)), "{now:?}");
    assert!(now.iter().any(|(s, _, st, _)| s == "gone" && exited(st)), "{now:?}");
    bob.end("pair").await;
}

#[tokio::test]
async fn a_change_that_cant_be_written_down_is_refused_and_changes_nothing() {
    use std::os::unix::fs::PermissionsExt as _;
    // SAFETY: geteuid has no memory effects. Root writes into a read-only folder anyway.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: running as root");
        return;
    }
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("pair", &["cat"]).await;
    alice.create("gone", &["cat"]).await;
    alice.end("gone").await;
    // An exit is listed before the sessions file says so, which is written
    // in the background after it: the file is read once that write is done.
    let mut settled = d.last_screens_settled();
    timeout(WAIT, settled.wait_for(|n| *n >= 1)).await.expect("its exit was never written down").unwrap();
    let before = listed(&mut alice).await;
    let disk = on_disk(&home.0);
    let dir = home.0.join("state");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();

    alice.send(ClientMsg::Keep { id: 0, terminal: "pair".into(), keep: true }).await;
    assert!(matches!(alice.reply().await, ServerMsg::Error { message: e, .. } if e.contains("it isn't kept")));
    alice.send(ClientMsg::Remove { id: 0, terminal: "gone".into() }).await;
    assert!(matches!(alice.reply().await, ServerMsg::Error { message: e, .. } if e.contains("it wasn't removed")));
    let folder = home.0.join("more");
    std::fs::create_dir_all(&folder).unwrap();
    let (command, cwd) = (Some(vec!["cat".to_string()]), Some(folder.display().to_string()));
    alice
        .send(ClientMsg::Create {
            id: 0,
            name: None,
            command,
            cwd,
            cols: 80,
            rows: 24,
            keep: Some(true),
            conversation: None,
        })
        .await;
    assert!(matches!(alice.reply().await, ServerMsg::Error { message: e, .. } if e.contains("it wasn't started")));
    assert_eq!(listed(&mut alice).await, before, "memory says what it said");
    assert_eq!(on_disk(&home.0), disk, "and so does the file");

    // Writable again, the same change is made.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    alice.send(ClientMsg::Keep { id: 0, terminal: "pair".into(), keep: true }).await;
    while !listed(&mut alice).await.iter().any(|(s, _, _, keep)| s == "pair" && *keep) {}
    assert_eq!(on_disk(&home.0)[0], ("pair".into(), 1, true, false));
    alice.end("pair").await;
}

#[tokio::test]
async fn a_kept_terminal_whose_holder_isnt_answering_after_a_crash_waits_for_it_and_stays_kept() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    create_kept(&mut alice, "work").await;
    // A crash: nothing saved for the next daemon but the state files.
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    std::fs::remove_file(state::restart_file(&home.0)).unwrap();
    // Its holder keeps running, but doesn't answer the next daemon.
    let socket = holder_socket(&home.0);
    let real = home.0.join("real.sock");
    std::fs::rename(&socket, &real).unwrap();
    let proxy = Proxy::start(&socket, real);
    proxy.forward.store(false, Ordering::SeqCst);

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    // Not listed, and not brought back as a fresh shell: its program may
    // still run. The sessions file still has it, kept.
    assert!(listed(&mut bob).await.is_empty());
    assert!(bob.status().await.terminals.is_empty());
    assert_eq!(on_disk(&home.0), [("work".into(), 1, true, false)]);

    // It answers: the same terminal, still kept.
    let tried = proxy.accepted();
    proxy.forward.store(true, Ordering::SeqCst);
    proxy.until_accepted(tried + 1).await;
    bob.status_until(all_answering).await;
    let mut now = listed(&mut bob).await;
    while now.is_empty() {
        now = listed(&mut bob).await;
    }
    assert_eq!(now, [("work".into(), 1, yori_proto::TerminalState::Running, true)]);
    bob.end("work").await;
    proxy.task.abort();
}

#[tokio::test]
async fn a_terminal_whose_record_never_landed_before_a_crash_comes_back_with_its_id_in_its_session() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    alice.create("pair", &["cat"]).await;
    let start = ClientMsg::Start {
        id: 0,
        session: "pair".into(),
        name: Some("tests".into()),
        command: Some(vec!["cat".into()]),
        cwd: None,
        cols: 80,
        rows: 24,
        keep: Some(false),
        conversation: None,
    };
    alice.send(start).await;
    assert_eq!(alice.reply().await, ServerMsg::Created { id: 0, terminal: "pair/tests".into() });
    create_kept(&mut alice, "solo").await;
    let before = kept(&mut alice).await;
    let late = [before[0].2[1].0, before[1].2[0].0];
    // Answered only once its record is on disk: a crash right after the
    // answer finds which holder has it.
    let (records, _) = state::load_terminals(&home.0).unwrap().value().unwrap();
    let recorded = |id: u64| records.records.iter().any(|r| r.session.as_ref().is_some_and(|s| s.id == id));
    assert!(late.iter().all(|&id| recorded(id)), "{records:?}");

    // A crash, with the state files as a daemon that stopped before those
    // two records landed left them (as a lost `terminals.state` does too):
    // their holder has them, and the sessions file says where they belong,
    // `pair/tests` still pending (written down before its start).
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    std::fs::remove_file(state::restart_file(&home.0)).unwrap();
    let (mut records, _) = state::load_terminals(&home.0).unwrap().value().unwrap();
    records.records.retain(|r| !r.session.as_ref().is_some_and(|s| late.contains(&s.id)));
    assert_eq!(records.records.len(), 1, "{records:?}");
    state::save_terminals(&home.0, &records, &mut Default::default()).unwrap();
    let mut file = state::load_sessions(&home.0).unwrap().value().unwrap();
    for e in file.sessions.iter_mut().flat_map(|s| &mut s.terminals).filter(|e| e.id == late[0]) {
        e.pending = true;
    }
    state::save_sessions(&home.0, &file, &mut Default::default()).unwrap();

    // Each comes back as itself: its id, number and name, in its session,
    // kept if it was, and the kept one only once (no fresh shell beside it).
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    assert_eq!(kept(&mut bob).await, before, "ids, sessions, numbers and names as they were");
    let running = yori_proto::TerminalState::Running;
    assert_eq!(
        listed(&mut bob).await,
        [
            ("pair".into(), 1, running.clone(), false),
            ("pair".into(), 2, running.clone(), false),
            ("solo".into(), 1, running, true)
        ]
    );
    // By id, as a client reattaching after the crash asks for it.
    bob.attach(&yori_proto::id_address(late[0])).await;
    for t in ["pair/1", "pair/tests"] {
        bob.send(ClientMsg::Kill { id: 0, terminal: t.into() }).await;
    }
    bob.end("pair").await;
    bob.end("solo").await;
}

/// A crash of the daemon `c` is connected to, leaving the state files as a
/// daemon that stopped before its terminals' records landed leaves them
/// (as a lost `terminals.state` does too).
async fn crash_with_no_records(home: &Path, c: &mut Client) {
    assert!(matches!(c.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    std::fs::remove_file(state::restart_file(home)).unwrap();
    state::save_terminals(home, &state::Terminals::default(), &mut Default::default()).unwrap();
}

/// A holder that doesn't answer until the test says so, but may yet (as
/// one that is stopped or stuck may): its socket can't be reached, since
/// nobody may connect to it.
struct Silent(PathBuf);

impl Silent {
    /// [`crash_with_no_records`], with the holder silent. None when running
    /// as root, who may connect anyway.
    async fn after_a_crash_with_no_records(home: &Path, c: &mut Client) -> Option<Silent> {
        use std::os::unix::fs::PermissionsExt as _;
        // SAFETY: geteuid has no memory effects.
        if unsafe { libc::geteuid() } == 0 {
            eprintln!("skipped: running as root");
            return None;
        }
        crash_with_no_records(home, c).await;
        let socket = holder_socket(home);
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o000)).unwrap();
        Some(Silent(socket))
    }

    /// It answers.
    fn answers(&self) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    /// It dies: nothing listens on its socket any more.
    fn dies(&self) {
        std::fs::remove_file(&self.0).unwrap();
    }
}

/// What is listed once something is: the terminals a holder that answers
/// at last brought back.
async fn listed_once_back(c: &mut Client) -> Vec<(String, u32, yori_proto::TerminalState, bool)> {
    timeout(WAIT, async {
        loop {
            let now = listed(c).await;
            if !now.is_empty() {
                return now;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("nothing came back")
}

#[tokio::test]
async fn a_kept_terminal_with_no_record_waits_for_its_silent_holder_and_comes_back_once_as_itself() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    create_kept(&mut alice, "work").await;
    let before = kept(&mut alice).await;
    let Some(silent) = Silent::after_a_crash_with_no_records(&home.0, &mut alice).await else { return };

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    // Not brought back as a fresh shell meanwhile: the holder that isn't
    // answering may have it.
    assert!(listed(&mut bob).await.is_empty(), "brought back while its holder may have it");
    assert_eq!(on_disk(&home.0), [("work".into(), 1, true, false)]);

    // It answers: the same terminal, once, under its id, still kept.
    silent.answers();
    let now = listed_once_back(&mut bob).await;
    assert_eq!(now, [("work".into(), 1, yori_proto::TerminalState::Running, true)]);
    assert_eq!(kept(&mut bob).await, before);
    bob.end("work").await;
}

/// A helper's parent whose holder isn't answering yet may still run: the
/// helper isn't taken for orphaned, and runs on while it waits.
#[tokio::test]
async fn a_helper_whose_parent_waits_for_its_silent_holder_runs_on() {
    use std::os::unix::fs::PermissionsExt as _;
    // SAFETY: geteuid has no memory effects.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: running as root, who may connect anyway");
        return;
    }
    // The parent in the first build's holder, the helper in the next's.
    let home = Scratch::new();
    let first = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&first).await;
    alice.create("parent", &["cat"]).await;
    let parents = holder_socket(&home.0);
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    let second = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut alice = Client::connect(&second).await;
    alice.create("helper", &["cat"]).await;
    crash_with_no_records(&home.0, &mut alice).await;
    make_helper_of(&home.0, "helper", "parent");
    std::fs::set_permissions(&parents, std::fs::Permissions::from_mode(0o000)).unwrap();

    let third = daemon(&home.0, build("cccccccccccc")).await;
    let mut bob = Client::connect(&third).await;
    bob.attach("helper").await;
    bob.send(ClientMsg::Input(b"still-here\r".to_vec().into())).await;
    bob.until_screen_shows("still-here").await;
    std::fs::set_permissions(&parents, std::fs::Permissions::from_mode(0o600)).unwrap();
    bob.status_until(all_answering).await;
    bob.end("helper").await;
    bob.end("parent").await;
}

/// Make the terminal of session `helper` in `home`'s sessions file a
/// helper of the terminal of session `parent`, not to outlive it.
fn make_helper_of(home: &Path, helper: &str, parent: &str) {
    let state::Loaded::Read { value: mut file, mut kept } = state::load_sessions(home).unwrap() else {
        panic!("unread")
    };
    let terminal_of = |name: &str| file.sessions.iter().position(|s| s.name == name).expect("no such session");
    let (helper, parent) = (terminal_of(helper), terminal_of(parent));
    let parent = file.sessions[parent].terminals[0].id;
    let entry = &mut file.sessions[helper].terminals[0];
    (entry.parent, entry.outlive) = (Some(parent), false);
    state::save_sessions(home, &file, &mut kept).unwrap();
}

#[tokio::test]
async fn a_terminal_with_no_record_waits_for_its_silent_holder_even_across_another_crash() {
    for another_crash in [false, true] {
        let home = Scratch::new();
        let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
        let mut alice = Client::connect(&old).await;
        alice.create("work", &["cat"]).await;
        let before = kept(&mut alice).await;
        let Some(silent) = Silent::after_a_crash_with_no_records(&home.0, &mut alice).await else { return };

        let mut d = daemon(&home.0, build("bbbbbbbbbbbb")).await;
        let mut bob = Client::connect(&d).await;
        assert!(listed(&mut bob).await.is_empty());
        if another_crash {
            // Held in the sessions file, not only in memory: the next
            // daemon still waits for that holder with it.
            assert!(matches!(bob.hand_over(build("cccccccccccc"), false, false).await, ServerMsg::HandoverOk { .. }));
            let _ = std::fs::remove_file(state::restart_file(&home.0));
            assert_eq!(on_disk(&home.0), [("work".into(), 1, false, false)], "not written down as held");
            d = daemon(&home.0, build("cccccccccccc")).await;
            bob = Client::connect(&d).await;
            assert!(listed(&mut bob).await.is_empty());
        }

        silent.answers();
        let now = listed_once_back(&mut bob).await;
        assert_eq!(now, [("work".into(), 1, yori_proto::TerminalState::Running, false)], "{another_crash}");
        assert_eq!(kept(&mut bob).await, before, "{another_crash}");
        bob.end("work").await;
    }
}

#[tokio::test]
async fn a_terminal_with_no_record_held_for_a_silent_holder_goes_when_that_holder_dies() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    alice.create("work", &["cat"]).await;
    let Some(silent) = Silent::after_a_crash_with_no_records(&home.0, &mut alice).await else { return };
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    assert!(listed(&mut bob).await.is_empty());

    // Nothing listens on its socket any more: that holder is gone, and so
    // is the terminal held for it, from the sessions file too.
    silent.dies();
    let gone = timeout(WAIT, async {
        while !on_disk(&home.0).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(gone.is_ok(), "still held: {:?}", on_disk(&home.0));
    assert!(saved_sessions(&home.0, 0).await.sessions.is_empty(), "its session stays");
    assert!(listed(&mut bob).await.is_empty());
}

#[tokio::test]
async fn a_kept_terminal_with_no_record_whose_silent_holder_dies_is_listed_lost_and_kept() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    create_kept(&mut alice, "work").await;
    let before = kept(&mut alice).await;
    let Some(silent) = Silent::after_a_crash_with_no_records(&home.0, &mut alice).await else { return };
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    assert!(listed(&mut bob).await.is_empty());

    // Its holder dies: no holder may have it any more, so it is lost, and
    // kept, listed so under its id, as one lost while the
    // daemon runs; the sessions file still has it, kept.
    silent.dies();
    let now = listed_once_back(&mut bob).await;
    assert_eq!(now, [("work".into(), 1, yori_proto::TerminalState::LostKept, true)]);
    assert_eq!(kept(&mut bob).await, before);
    assert_eq!(on_disk(&home.0), [("work".into(), 1, true, false)]);
    // Removed like any lost kept one, it never comes back.
    bob.send(ClientMsg::Remove { id: 0, terminal: "work".into() }).await;
    let removed = timeout(WAIT, async {
        while !listed(&mut bob).await.is_empty() || !on_disk(&home.0).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(removed.is_ok(), "{:?}", on_disk(&home.0));
}

#[tokio::test]
async fn a_holder_that_hangs_up_without_a_hello_holds_back_no_terminal_without_a_record() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    create_kept(&mut alice, "work").await;
    alice.create("other", &["cat"]).await;
    let before = kept(&mut alice).await;
    crash_with_no_records(&home.0, &mut alice).await;
    // Its holder is gone from where the next daemon looks (its programs
    // with it, as far as that daemon can tell); in its place, something
    // that accepts and hangs up, as no holder this daemon can speak to
    // ever could (another protocol generation is the same).
    let socket = holder_socket(&home.0);
    std::fs::rename(&socket, home.0.join("gone.sock")).unwrap();
    let hangs_up = Proxy::start(&home.0.join("holders").join("hangs-up.sock"), home.0.join("nowhere.sock"));
    hangs_up.forward.store(false, Ordering::SeqCst);

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    // The kept one comes back at once as a fresh shell, with its id; the
    // other is gone, from the sessions file too.
    let now = listed_once_back(&mut bob).await;
    assert_eq!(now, [("work".into(), 1, yori_proto::TerminalState::Running, true)]);
    let work = before.iter().find(|s| s.1 == "work").unwrap();
    assert_eq!(kept(&mut bob).await, std::slice::from_ref(work));
    let disk = timeout(WAIT, async {
        loop {
            let now = on_disk(&home.0);
            if now.len() == 1 {
                return now;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the other one is still in the sessions file");
    assert_eq!(disk, [("work".into(), 1, true, false)]);
    bob.end("work").await;
    hangs_up.task.abort();
}

#[tokio::test]
async fn terminals_with_no_record_wait_for_a_holder_that_accepts_but_never_answers_until_it_does() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    create_kept(&mut alice, "work").await;
    alice.create("other", &["cat"]).await;
    let before = kept(&mut alice).await;
    crash_with_no_records(&home.0, &mut alice).await;
    // On the holder's socket, something that accepts and keeps every
    // connection open, never saying anything, as a stopped or stuck holder
    // does: each try ends at the hello's timeout, and it may yet answer.
    let socket = holder_socket(&home.0);
    let real = home.0.join("real.sock");
    std::fs::rename(&socket, &real).unwrap();
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let stuck = tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((conn, _)) = listener.accept().await {
            open.push(conn);
        }
    });

    // Starting takes one timeout; then at least one more passes. Each try
    // at the stuck holder waits out the hello (the short timers' holder
    // hello wait), and the waits below are sized from it, so they still
    // span two more tries.
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let hello = yori_proto::timers::get().holder_hello_wait;
    let mut bob = Client::connect(&new).await;
    let held = [("work".to_string(), 1, true, false), ("other".to_string(), 1, false, false)];
    for _ in 0..2 {
        // Nothing listed: no fresh shell, nothing lost (kept); both held,
        // in the sessions file too.
        assert!(listed(&mut bob).await.is_empty(), "{:?}", listed(&mut bob).await);
        assert_eq!(on_disk(&home.0), held);
        tokio::time::sleep(hello + hello / 2).await;
    }
    assert!(listed(&mut bob).await.is_empty());
    assert_eq!(on_disk(&home.0), held);

    // The real holder takes its socket back, in one step: both come back
    // with their ids, the kept one still kept.
    std::fs::rename(&real, &socket).unwrap();
    let both = timeout(Duration::from_secs(30), async {
        loop {
            let now = listed(&mut bob).await;
            if now.len() == 2 {
                return now;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("they never came back");
    let running = yori_proto::TerminalState::Running;
    assert_eq!(both, [("work".into(), 1, running.clone(), true), ("other".into(), 1, running, false)]);
    assert_eq!(kept(&mut bob).await, before);
    bob.end("work").await;
    bob.end("other").await;
    stuck.abort();
}

#[tokio::test]
async fn a_start_is_answered_only_once_its_record_is_written() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("first", &["cat"]).await;
    let records = |home: &Path| state::load_terminals(home).unwrap().value().unwrap().0.records.len();
    for (name, keep) in [("plain", false), ("kept", true)] {
        // Settled first: only `first` runs, and the write that drops the
        // last one's record (it ended) has landed, so no other write lands
        // or takes the pause below.
        let settled = timeout(WAIT, async {
            while records(&home.0) != 1 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(settled.is_ok(), "the records never came to `first`'s alone");
        let had = records(&home.0);
        // The record's write is slow (as on a slow disk): the answer waits
        // for it. (Let go if the test fails, so the home's removal, which
        // waits for writes, doesn't hang.)
        struct LetGo(Arc<yori_daemon::test_hooks::holds::HoldEnded>);
        impl Drop for LetGo {
            fn drop(&mut self) {
                self.0.let_go();
            }
        }
        let slow = LetGo(d.pause_before_writing_records());
        let slow = &slow.0;
        let folder = home.0.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let (command, cwd) = (Some(vec!["cat".to_string()]), Some(folder.display().to_string()));
        alice
            .send(ClientMsg::Create {
                id: 0,
                name: None,
                command,
                cwd,
                cols: 80,
                rows: 24,
                keep: Some(keep),
                conversation: None,
            })
            .await;
        timeout(WAIT, slow.reached.notified()).await.expect("the record was never written");
        let early = timeout(Duration::from_millis(300), alice.reply()).await;
        assert!(early.is_err(), "{name}: answered before its record was written: {early:?}");
        assert_eq!(records(&home.0), had);
        slow.let_go();
        assert_eq!(alice.reply().await, ServerMsg::Created { id: 0, terminal: format!("{name}/1") });
        assert_eq!(records(&home.0), had + 1, "{name}");
        alice.end(name).await;
    }
    alice.end("first").await;
}

/// A start whose record can't be written before its program starts is
/// refused, kept or not, and nothing is started: a program running with
/// no record would come back after a crash with no one's authority but
/// the owner's.
#[tokio::test]
async fn a_start_whose_record_cant_be_written_first_is_refused_and_starts_nothing() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("first", &["cat"]).await;
    // `terminals.state` can't be written over (a folder in its place); the
    // sessions file still can.
    let records = state::terminals_file(&home.0);
    std::fs::remove_file(&records).unwrap();
    std::fs::create_dir(&records).unwrap();
    std::fs::write(records.join("in-the-way"), b"").unwrap();
    let folder = home.0.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let start = |keep: bool| {
        let (command, cwd) = (Some(vec!["cat".to_string()]), Some(folder.display().to_string()));
        ClientMsg::Create { id: 0, name: None, command, cwd, cols: 80, rows: 24, keep: Some(keep), conversation: None }
    };
    for keep in [true, false] {
        alice.send(start(keep)).await;
        let refused = alice.reply().await;
        assert!(
            matches!(&refused, ServerMsg::Error { message, .. } if message.contains("its record couldn't be written")),
            "kept {keep}: {refused:?}"
        );
        let now = listed(&mut alice).await;
        assert!(now.iter().all(|t| t.0 == "first"), "kept {keep}: {now:?}");
        assert_eq!(alice.status().await.terminals.len(), 1, "kept {keep}: a program was started");
    }
    assert!(on_disk(&home.0).iter().all(|t| t.0 == "first"), "{:?}", on_disk(&home.0));
    std::fs::remove_dir_all(&records).unwrap();
    alice.end("first").await;
}

/// A lost kept terminal, its session's last, no longer kept: its session
/// ends with it, and its history still says who stopped keeping it, before
/// it ended.
#[tokio::test]
async fn a_lost_kept_terminal_no_longer_kept_is_in_its_sessions_history_before_its_end() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    create_kept(&mut alice, "work").await;
    let session = kept(&mut alice).await[0].0;
    let Some(silent) = Silent::after_a_crash_with_no_records(&home.0, &mut alice).await else { return };
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    silent.dies();
    listed_once_back(&mut bob).await;
    bob.send(ClientMsg::Keep { id: 0, terminal: "work".into(), keep: false }).await;
    let history = timeout(WAIT, async {
        loop {
            let session = yori_proto::id_address(session);
            bob.send(ClientMsg::SessionHistory { id: 0, session, before: None, limit: 500 }).await;
            if let ServerMsg::SessionHistory { entries, .. } = bob.reply().await
                && entries.last().is_some_and(|e| e.what == yori_proto::Happened::SessionEnded)
            {
                return entries;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("its session's history ends");
    let at = |want: fn(&yori_proto::Happened) -> bool| history.iter().position(|e| want(&e.what));
    let lost = at(|w| matches!(w, yori_proto::Happened::TerminalLost { .. }));
    let kept_off = at(|w| matches!(w, yori_proto::Happened::TerminalKept { keep: false, .. }));
    let ended = at(|w| *w == yori_proto::Happened::SessionEnded);
    assert!(lost.is_some() && lost < kept_off && kept_off < ended, "{history:#?}");
}

/// The listing of session `name`'s first terminal's agent, as `c` is told
/// it in a fresh snapshot: its turns and what `c`'s person has seen.
async fn agent_seen(c: &mut Client, name: &str) -> Option<(u64, u64)> {
    c.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
    loop {
        match c.reply().await {
            ServerMsg::Snapshot { sessions, .. } => {
                return sessions
                    .iter()
                    .filter(|s| s.name == name)
                    .flat_map(|s| &s.terminals)
                    .find_map(|t| t.agent.as_ref().map(|a| (a.turn, a.seen)));
            }
            // The attached terminal's own news.
            ServerMsg::AgentStatus(_) => {}
            other => panic!("expected a snapshot, got {other:?}"),
        }
    }
}

/// What a person has seen of a terminal's agent is kept in
/// its record, so the daemon after a planned restart has it, read back
/// from `terminals.state` with the turns counted then.
#[tokio::test]
async fn what_a_person_has_seen_survives_a_planned_restart() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    alice.create("agent", &["/bin/cat"]).await;
    alice.attach("agent").await;
    // `cat` writes the reports back to its terminal: a turn ends.
    for state in ["working", "done"] {
        alice.send(ClientMsg::Input(format!("\x1b]7501;state={state}:app=cat\x1b\\\r").into_bytes().into())).await;
    }
    eventually(WAIT, async || holds(agent_seen(&mut alice, "agent").await == Some((1, 0))))
        .await
        .expect("the turn never ended");
    alice.send(ClientMsg::Seen { turn: 1 }).await;
    eventually(WAIT, async || {
        let kept = state::load_terminals(&home.0).unwrap().value().unwrap().0;
        if kept.records.iter().any(|r| r.seen == [(state::Seer::Owners, 1)] && r.turns == 1) {
            Ok(())
        } else {
            Err(kept.records)
        }
    })
    .await
    .unwrap_or_else(|records| panic!("never written: {records:?}"));
    assert_eq!(
        alice.hand_over(build("bbbbbbbbbbbb"), false, false).await,
        ServerMsg::HandoverOk { id: 1, terminals: 1 }
    );
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    assert_eq!(agent_seen(&mut bob, "agent").await, Some((1, 1)), "the owners' seen turn, carried on");
    bob.end("agent").await;
}

/// A terminal whose holder isn't answering when a daemon
/// starts, with no saved screen (as after a crash), isn't listed until
/// it answers; its record still says which conversation it runs, so a
/// start of that conversation is refused meanwhile.
#[tokio::test]
async fn a_conversation_whose_terminal_isnt_listed_yet_is_refused_all_the_same() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    let c = Conversation { program: "an-agent".into(), id: "c-1".into() };
    let agent = ["/bin/sh", "-c", "exec cat", "an-agent", "c-1"];
    let created = alice.create_running("work", &agent, Some(c.clone())).await;
    assert_eq!(created, ServerMsg::Created { id: 0, terminal: "work/1".into() });
    assert_eq!(
        alice.hand_over(build("bbbbbbbbbbbb"), false, false).await,
        ServerMsg::HandoverOk { id: 1, terminals: 1 }
    );
    // No saved screen, and the holder doesn't answer the next daemon.
    std::fs::remove_file(state::restart_file(&home.0)).unwrap();
    let socket = holder_socket(&home.0);
    let real = home.0.join("real.sock");
    std::fs::rename(&socket, &real).unwrap();
    let proxy = Proxy::start(&socket, real);
    proxy.forward.store(false, Ordering::SeqCst);

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    let status = bob.status().await;
    assert!(status.terminals.is_empty(), "not listed while its holder doesn't answer: {status:?}");
    let refused = bob.create_running("other", &agent, Some(c)).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message == "that conversation is running in work/1"),
        "{refused:?}"
    );
    // It answers, and is listed and ended as any other.
    let tried = proxy.accepted();
    proxy.forward.store(true, Ordering::SeqCst);
    proxy.until_accepted(tried + 1).await;
    bob.status_until(all_answering).await;
    bob.end("work").await;
    proxy.task.abort();
}

/// A holder that hangs up between its
/// terminal list and where those terminals started is reached again as
/// any holder that hangs up is, never adopted without the folders: the
/// start it holds, written down but never recorded, is recorded once it
/// answers whole, with the folder it says.
#[tokio::test(flavor = "multi_thread")]
async fn a_holder_that_hangs_up_before_saying_where_its_terminals_started_is_reached_again() {
    let home = Scratch::new();
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    std::fs::create_dir_all(home.0.join("state")).unwrap();
    // The sessions file as a planned restart that overtook a start left it.
    let c = Conversation { program: "an-agent".into(), id: "c-1".into() };
    let entry = state::TerminalEntry {
        id: 0x0000_0000_0000_0b0b,
        number: 1,
        name: None,
        command: "an-agent".into(),
        keep: false,
        folder: None,
        ended: None,
        pending: true,
        started_by: yori_daemon::RecordedStarter::Unnamed,
        token_hash: None,
        started_name: None,
        parent: None,
        outlive: false,
        conversation: Some(c.clone()),
        mic_ready: false,
    };
    let record = state::SessionRecord { id: 0x0000_0000_0000_0a0a, name: "work".into(), terminals: vec![entry] };
    state::save_sessions(&home.0, &state::SessionsFile { sessions: vec![record] }, &mut Default::default()).unwrap();
    // Its holder, of legacy (no major file), hangs up after its terminal
    // list the first time, and answers whole after.
    let path = home.0.join("holders").join("in-process-late.sock");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let answering = tokio::spawn(async move {
        let mut first = true;
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (r, w) = stream.into_split();
            let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
            let _: Option<legacy::Hello> = proto::recv(&mut rd).await.unwrap_or_default();
            let hello = legacy_holder::hello(legacy::REVISION, "aaaaaaaaaaaa", 78);
            let held = legacy_holder::held(1, "work/1", "an-agent", 0);
            let _ = proto::send(&mut wr, &hello).await;
            let _ = proto::send(&mut wr, &legacy::FromHolder::Terminals(vec![held])).await;
            if std::mem::take(&mut first) {
                continue;
            }
            let folder = legacy::StartedFolder { id: 1, folder: Some("/somewhere".into()) };
            let _ = proto::send(&mut wr, &legacy::FromHolder::StartedFolders(vec![folder])).await;
            while let Ok(Some(_)) = proto::recv::<_, legacy::ToHolder>(&mut rd).await {}
        }
    });

    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    let started = eventually(WAIT, async || {
        alice.send(ClientMsg::SessionHistory { id: 0, session: "work".into(), before: None, limit: 500 }).await;
        match alice.reply().await {
            ServerMsg::SessionHistory { entries, .. } => {
                let starts: Vec<_> = entries
                    .into_iter()
                    .filter_map(|e| match e.what {
                        yori_proto::Happened::TerminalStarted { conversation, folder, .. } => {
                            Some((conversation, folder))
                        }
                        _ => None,
                    })
                    .collect();
                if starts.is_empty() { Err(format!("{starts:?}")) } else { Ok(starts) }
            }
            // Not listed until its holder answers whole.
            ServerMsg::Error { message, .. } => Err(message),
            other => panic!("{other:?}"),
        }
    })
    .await
    .expect("its start was never recorded");
    assert_eq!(started, [(Some(c), Some("/somewhere".to_string()))]);
    answering.abort();
}
