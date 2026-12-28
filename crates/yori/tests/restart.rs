//! Restarting the daemon with real processes: programs
//! keep running in holders while the daemon restarts onto a new build,
//! crashes, or loses a holder; `yori attach` reconnects by itself; and
//! `just install` run from inside a Yori terminal restarts the daemon onto
//! the new build while that terminal keeps running (the M2 acceptance).
//! At the end, with the same scratch machines: the command line's sessions
//! commands, addressing and refusals.
//!
//! Everything runs in a scratch home under `/tmp/yori-*`, with scratch
//! copies of the binary; "a new build" is a copy whose build salt differs
//! (crates/yori/src/home.rs), so it is another build that behaves the same.
//! Every process of a scratch machine is stopped on drop, its daemons and
//! holders and any its test never learned of, such as the daemon `yori
//! restart` starts. No sleeps: every wait is for a message, a process exit
//! or a FIFO, or, for what nothing announces, a condition polled until a
//! deadline (`support::eventually`).

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};
use support::{eventually, eventually_blocking, holds};
use tokio::io::AsyncWriteExt as _;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;
use yori_proto::keeping::{Body, FileKind, Lies, Step};
use yori_proto::m1;
use yori_proto::major::SPOKEN_AFTER_LEGACY;
use yori_proto::settle::answer::{Answer, Heard, read_answer};
use yori_proto::settle::preamble::encode_preamble;
use yori_proto::{self as proto, ClientMsg, DaemonStatus, Greeting, Hello, PROTOCOL_VERSION, ServerMsg, TerminalState};

use crate::support;

mod build_told;
mod login_shell;

/// The version every build of this checkout says.
const V: &str = yori_version::stamped!();

/// The most any wait here takes. Every wait is for something to happen
/// (a message, a process exiting, a line a daemon prints), so a passing
/// test never waits it out; it is generous because a busy machine (two
/// copies of this suite at once, each starting a dozen daemons) is slow.
pub(crate) const WAIT: Duration = Duration::from_secs(60);

/// A scratch machine: a home, the daemons and holders started for it.
/// Its builds of the binary go in `bins`, on disk under Cargo's test temp
/// dir, not in `/tmp` (often a small RAM disk), and so do the copies
/// daemons keep for their holders: the home's `builds/` is a link to
/// `bins/home-builds`.
pub(crate) struct Machine {
    root: PathBuf,
    pub(crate) home: PathBuf,
    bins: PathBuf,
    pub(crate) children: Mutex<Vec<Child>>,
    /// Daemons running in this test process ([`Machine::in_process_daemon`]).
    in_process: Mutex<Vec<Arc<yori_daemon::Daemon>>>,
    /// Every line the daemons this test started directly wrote to stderr
    /// (a daemon restarted in place keeps writing there).
    said: Arc<Mutex<Vec<String>>>,
}

impl Machine {
    pub(crate) fn new() -> Machine {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let root = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        let name = root.file_name().unwrap().to_string_lossy().into_owned();
        let bins = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(bins.join("home-builds")).unwrap();
        let home = root.join("home");
        make_home(&home, &bins);
        Machine {
            root,
            home,
            bins,
            children: Mutex::new(Vec::new()),
            in_process: Mutex::new(Vec::new()),
            said: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Remove the home and make it again, empty, as a person might while a
    /// daemon still runs there.
    fn make_home_again(&self) {
        std::fs::remove_dir_all(&self.home).unwrap();
        make_home(&self.home, &self.bins);
    }

    /// `yori` at `path` as build number `n`: a link to [`salted`]'s copy
    /// (or, where linking fails, a copy of it). Replacing it, as `just
    /// install` does, renames another file over it, so the shared copy is
    /// never changed.
    fn build_at(&self, path: &Path, n: u32) -> PathBuf {
        let built = salted(n);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if std::fs::hard_link(&built, path).is_err() {
            write_binary(path, &std::fs::read(&built).unwrap());
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path.to_path_buf()
    }

    pub(crate) fn build(&self, n: u32) -> PathBuf {
        self.build_at(&self.bins.join(format!("build-{n}")).join("yori"), n)
    }

    /// `bin` with only the scratch home in its environment.
    pub(crate) fn cmd(&self, bin: &Path) -> Command {
        let mut cmd = Command::new(bin);
        cmd.env_clear()
            .envs([yori_proto::timers::short_env()])
            .env("YORI_HOME", &self.home)
            .env("HOME", &self.home)
            .env(yori_daemon::PUT_BASE_VAR, &self.home)
            .env(yori_daemon::ANY_PORT_VAR, "1")
            .env(yori_daemon::TEST_STARTED_VAR, "1")
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", "/bin/sh")
            .env("USER", "test")
            .stdin(Stdio::null());
        cmd
    }

    /// Start `bin daemon` and wait until it says it's listening, failing
    /// with what it said if it exits first. Its build's copy is put in the
    /// home first, as a link to the shared build, as if a daemon of that
    /// build had already run there: the daemon finds it checks out and
    /// copies nothing ([`Machine::start_daemon_copying`] leaves it to the
    /// daemon).
    pub(crate) fn start_daemon(&self, bin: &Path) {
        self.start_daemon_with(bin, &[], &[]);
    }

    /// [`Machine::start_daemon`], with `args` after `daemon` (`--service`:
    /// as a service manager starts it) and `env` added to the daemon's own
    /// environment.
    pub(crate) fn start_daemon_with(&self, bin: &Path, args: &[&str], env: &[(&str, &str)]) {
        self.place_copy_of(bin);
        self.start_daemon_copying_with(bin, args, env);
    }

    /// [`Machine::start_daemon_with`], the daemon holding where a test
    /// may hold it ([`yori_daemon::HOLDS_VAR`]): returned once it holds
    /// before it says it listens, with its stdin, a line on which lets
    /// each hold go (and dropping it, every one).
    pub(crate) fn start_daemon_held(&self, bin: &Path, args: &[&str]) -> std::process::ChildStdin {
        self.place_copy_of(bin);
        let mut cmd = self.cmd(bin);
        cmd.env(yori_daemon::HOLDS_VAR, "1").arg("daemon").args(args).stdin(Stdio::piped());
        self.start_daemon_until(cmd, HELD_BEFORE_LISTENING);
        self.children.lock().unwrap().last_mut().unwrap().stdin.take().unwrap()
    }

    /// How the `n`th daemon this test started directly ended, waiting for
    /// it at most [`WAIT`].
    pub(crate) fn ended(&self, n: usize) -> std::process::ExitStatus {
        let ended = eventually_blocking(WAIT, || self.children.lock().unwrap()[n].try_wait().unwrap().ok_or(()));
        ended.unwrap_or_else(|()| panic!("daemon {n} still ran {} s on", WAIT.as_secs()))
    }

    /// [`Machine::start_daemon`], through a program that ignores SIGINT
    /// first, as whatever starts a daemon might: what it inherits.
    pub(crate) fn start_daemon_ignoring_sigint(&self, bin: &Path) {
        self.place_copy_of(bin);
        let mut cmd = self.cmd(Path::new("/usr/bin/perl"));
        cmd.args(["-e", "$SIG{INT} = 'IGNORE'; exec @ARGV or die \"exec: $!\\n\""]).arg(bin).arg("daemon");
        self.start_daemon_command(cmd);
    }

    /// Wait until the daemons this test started directly have said
    /// `what` `times` times in all.
    pub(crate) fn until_said(&self, what: &str, times: usize) {
        let said = eventually_blocking(WAIT, || holds(said_with(self, what).len() >= times));
        assert!(said.is_ok(), "{what:?} wasn't said {times} times: {:?}", self.said.lock().unwrap());
    }

    /// Put the copy of `bin`'s build in the home, as a link to the shared
    /// build, as if a daemon of that build had already run there: a daemon
    /// finds it checks out and copies nothing.
    fn place_copy_of(&self, bin: &Path) {
        if let Some((built, build)) = salted_build_of(bin) {
            let copy = self.copy_of(&build);
            if !copy.exists() {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
                std::fs::set_permissions(copy.parent().unwrap(), std::fs::Permissions::from_mode(0o700)).unwrap();
                std::fs::hard_link(&built, &copy).unwrap();
            }
        }
    }

    /// [`Machine::start_daemon`], leaving the daemon to make its build's
    /// copy (about 100 MB in a debug build) if there is none.
    fn start_daemon_copying(&self, bin: &Path) {
        self.start_daemon_copying_with(bin, &[], &[]);
    }

    fn start_daemon_copying_with(&self, bin: &Path, args: &[&str], env: &[(&str, &str)]) {
        let mut cmd = self.cmd(bin);
        cmd.envs(env.iter().copied()).arg("daemon").args(args);
        self.start_daemon_command(cmd);
    }

    /// Start `daemon`, a `yori daemon` command, and wait until it says it's
    /// listening, failing with what it said if it exits first.
    fn start_daemon_command(&self, daemon: Command) {
        self.start_daemon_until(daemon, "daemon listening on");
    }

    /// Start `daemon`, a `yori daemon` command, and wait until it says
    /// `until`, failing with what it said if it exits first.
    fn start_daemon_until(&self, mut daemon: Command, until: &'static str) {
        // Its `Child` is kept (and ended on drop), never its bare pid: once
        // it has been waited for, the pid may be someone else's.
        let mut child = daemon.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let (said, saying) = std::sync::mpsc::channel();
        let stderr = child.stderr.take().unwrap();
        let all = self.said.clone();
        // Keeps reading after `until`, so the daemon never blocks on stderr.
        std::thread::spawn(move || {
            let mut before = Vec::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                all.lock().unwrap().push(line.clone());
                if line.contains(until) {
                    let _ = said.send(Ok(()));
                } else {
                    before.push(line);
                }
            }
            let _ = said.send(Err(before.join("\n")));
        });
        self.children.lock().unwrap().push(child);
        match saying.recv_timeout(WAIT) {
            Ok(Ok(())) => {}
            Ok(Err(said)) => panic!("the daemon exited before it said {until:?}, saying:\n{said}"),
            Err(_) => panic!("the daemon didn't say {until:?} within {} s", WAIT.as_secs()),
        }
    }

    /// Wait for the daemons this test started directly to have exited.
    fn wait_for_started_daemons_to_exit(&self) {
        for child in self.children.lock().unwrap().iter_mut() {
            child.wait().unwrap();
        }
    }

    pub(crate) async fn connect(&self) -> Client {
        Client::connect(&self.home.join("daemon.sock")).await
    }

    /// A connection in major 1, as `yori restart` makes to a daemon of
    /// this flow: the only one it hands over on.
    async fn connect_in_major_one(&self) -> Client {
        Client::connect_in_major_one(&self.home.join("daemon.sock")).await
    }

    /// A clean `/bin/sh` for terminals, as scenarios use,
    /// keeping only its terminal's token, as a person's shell would: what
    /// it starts ends with it.
    fn shell(&self) -> Vec<String> {
        let home = self.home.display();
        let token = yori_daemon::holder::sweep::TOKEN_VAR;
        let clean = format!(
            "exec /usr/bin/env -i PATH=/usr/bin:/bin HOME={home} YORI_HOME={home} TERM=xterm-256color \
             'PS1=$ ' {token}=\"${token}\" /bin/sh"
        );
        vec!["/bin/sh".into(), "-c".into(), clean]
    }

    /// Where the daemon keeps the copy of `build`'s binary its holders start from.
    fn copy_of(&self, build: &str) -> PathBuf {
        self.home.join("builds").join(build).join("yori")
    }

    /// The holders running for this home, by their sockets.
    pub(crate) fn holders(&self) -> Vec<u32> {
        let want = format!(" holder --home {} ", self.home.display());
        let Ok(entries) = std::fs::read_dir(self.home.join("holders")) else { return Vec::new() };
        entries
            .filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".sock")?.parse().ok())
            .filter(|&pid| platform::command_line(pid).is_some_and(|a| a.contains(&want)))
            .collect()
    }
}

/// Make the home at `home`, the copies its daemons keep going in `bins`.
fn make_home(home: &Path, bins: &Path) {
    std::fs::create_dir(home).unwrap();
    // Private whatever the umask, as a home is (and its puts go here).
    std::fs::set_permissions(home, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    // Never on a LAN: no announcing, no looking; and,
    // should it ever trust someone, on loopback only, on a port the OS
    // picks ([`yori_daemon::ANY_PORT_VAR`]), never the real 4710.
    std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
    std::os::unix::fs::symlink(bins.join("home-builds"), home.join("builds")).unwrap();
}

impl Drop for Machine {
    fn drop(&mut self) {
        let outlived = self.stop_every_process();
        // Nothing written in the home while it is removed.
        for daemon in self.in_process.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
            daemon.stop_writing();
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.bins);
        // A second panic while the test unwinds would abort the run.
        if !outlived.is_empty() && !std::thread::panicking() {
            panic!("processes of this machine outlived it: {outlived:?}");
        }
    }
}

impl Machine {
    /// Stop every process of this machine, whether its test knows of it or
    /// not: the daemons and holders it started and any started for it,
    /// such as the daemon `yori restart` starts, which may still be waiting
    /// for the one handing over to let go of the home. Left alone, that one
    /// takes the home once the daemon before it is stopped, and runs on
    /// after the home is removed, reachable by nobody. A process stopped as
    /// it starts another leaves that one, so they are looked for again
    /// until none is left. What still runs once [`WAIT`] is up.
    fn stop_every_process(&self) -> Vec<(u32, String)> {
        let deadline = Instant::now() + WAIT;
        loop {
            let found = self.processes();
            if found.is_empty() || Instant::now() >= deadline {
                return found;
            }
            for &(pid, _) in &found {
                // SAFETY: kill has no memory effects; each runs from or for this machine.
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                    libc::kill(pid as i32, libc::SIGKILL);
                }
            }
            // This test's own children are waited for here; any other is
            // waited for by whoever its parent is now. Taken poisoned too:
            // a test that panicked holding it still has them stopped.
            for child in self.children.lock().unwrap_or_else(PoisonError::into_inner).iter_mut() {
                // Signals nothing if it was already waited for.
                let _ = child.kill();
                let _ = child.wait();
            }
            for &(pid, _) in &found {
                platform::exits_within(pid, deadline.saturating_duration_since(Instant::now()));
            }
        }
    }

    /// Every process but this test's whose command line names this
    /// machine's folders, with that line: each runs a build of `yori` from
    /// them (a daemon, a successor, a holder from its build's copy) or was
    /// given a path in them. The folders are made for this machine alone,
    /// so no other test's process, nor a person's, names them.
    fn processes(&self) -> Vec<(u32, String)> {
        let folders = [format!("{}/", self.root.display()), format!("{}/", self.bins.display())];
        platform::command_lines()
            .into_iter()
            .filter(|(pid, line)| *pid != std::process::id() && folders.iter().any(|f| line.contains(f)))
            .collect()
    }
}

pub(crate) struct Client {
    rd: proto::Reader<OwnedReadHalf>,
    wr: proto::Writer<OwnedWriteHalf>,
    pub(crate) screen: yori_vt::Screen,
    approximate: bool,
    lost: bool,
    /// The daemon's home: each session it starts is started in a folder
    /// there named as the test calls it, so the session takes that name.
    home: PathBuf,
    /// The channel of the terminal attached last.
    channel: Option<u16>,
    /// Whether it speaks major 1, else legacy.
    in_major_one: bool,
}

impl Client {
    async fn connect(socket: &Path) -> Client {
        let (r, w) = tokio::net::UnixStream::connect(socket).await.expect("connecting to the daemon").into_split();
        let mut c = Client::on(socket, r, w, false);
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: "test".into() }).await.unwrap();
        assert!(matches!(proto::recv_greeting(&mut c.rd).await.unwrap(), Some(Greeting::Welcome(_))));
        c
    }

    /// Connected in major 1, settled by the preamble.
    async fn connect_in_major_one(socket: &Path) -> Client {
        let (mut r, mut w) =
            tokio::net::UnixStream::connect(socket).await.expect("connecting to the daemon").into_split();
        w.write_all(&encode_preamble(SPOKEN_AFTER_LEGACY)).await.unwrap();
        assert_eq!(read_answer(&mut r).await.unwrap(), Heard::Answer(Answer::Chosen(1)));
        let mut c = Client::on(socket, r, w, true);
        let hello = m1::Hello { name: "test".into(), capabilities: vec![] };
        proto::send_frame(&mut c.wr, m1::encode_hello(&hello).into()).await.unwrap();
        let frame = proto::recv_frame(&mut c.rd).await.unwrap().expect("a greeting");
        assert!(matches!(m1::decode_greeting(&frame).unwrap(), m1::Greeting::Welcome(_)));
        c
    }

    fn on(socket: &Path, r: OwnedReadHalf, w: OwnedWriteHalf, in_major_one: bool) -> Client {
        Client {
            rd: proto::reader(r),
            wr: proto::writer(w),
            screen: yori_vt::Screen::new(80, 24).unwrap(),
            approximate: false,
            lost: false,
            home: socket.parent().unwrap().to_path_buf(),
            channel: None,
            in_major_one,
        }
    }

    /// Send `msg`: a request on channel 0, anything else on the channel of
    /// the terminal attached last.
    async fn send(&mut self, msg: ClientMsg) {
        let channel = if msg.is_request() { 0 } else { self.channel.expect("attach a terminal first") };
        self.send_on(channel, &msg).await.unwrap();
    }

    async fn send_on(&mut self, channel: u16, msg: &ClientMsg) -> anyhow::Result<()> {
        if !self.in_major_one {
            return proto::send_on(&mut self.wr, channel, msg).await;
        }
        let frame = m1::encode_client(channel, msg).expect("major 1 carries it");
        proto::send_frame(&mut self.wr, frame.into()).await
    }

    /// The next message on its channel, `None` once the daemon hung up. In
    /// major 1 a request refused as it was heard is its error.
    async fn received(&mut self) -> Option<(u16, ServerMsg)> {
        if !self.in_major_one {
            return proto::recv_on(&mut self.rd).await.ok().flatten();
        }
        let frame = proto::recv_frame(&mut self.rd).await.ok().flatten()?;
        Some(match m1::decode_told(&frame).unwrap() {
            m1::Told::Message { channel, msg } => (channel, msg),
            m1::Told::Refused(r) => (0, ServerMsg::Error { id: Some(r.id), message: r.why }),
            other => panic!("expected a message, got {other:?}"),
        })
    }

    /// The next message, granting back the credit of what it shows; `None`
    /// once the daemon hung up.
    async fn next(&mut self) -> Option<ServerMsg> {
        let msg = timeout(WAIT, self.received()).await.expect("timed out waiting for the daemon");
        let (channel, msg) = msg?;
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
            ServerMsg::Lost => self.lost = true,
            _ => {}
        }
        if msg.credited() > 0 {
            let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
            self.send_on(channel, &credit).await.ok()?;
        }
        Some(msg)
    }

    async fn reply(&mut self) -> ServerMsg {
        loop {
            match self.next().await.expect("the daemon hung up") {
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

    pub(crate) async fn create(&mut self, name: &str, argv: Vec<String>) {
        let folder = self.home.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let cwd = Some(folder.display().to_string());
        self.send(ClientMsg::Create {
            id: 0,
            name: None,
            command: Some(argv),
            cwd,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
        assert_eq!(self.reply().await, ServerMsg::Created { id: 0, terminal: format!("{name}/1") });
    }

    pub(crate) async fn attach(&mut self, name: &str) {
        self.send(ClientMsg::Attach { id: 0, terminal: name.into(), cols: 80, rows: 24 }).await;
        assert!(matches!(self.reply().await, ServerMsg::Attached { .. }));
    }

    async fn types(&mut self, text: &str) {
        self.send(ClientMsg::Input(text.as_bytes().to_vec().into())).await;
    }

    pub(crate) async fn until_screen_shows(&mut self, text: &str) {
        while !self.screen.text().contains(text) {
            self.next().await.unwrap_or_else(|| panic!("hung up before showing {text:?}: {}", self.screen.text()));
        }
    }

    async fn until_hung_up(&mut self) {
        while self.next().await.is_some() {}
    }

    async fn status(&mut self) -> DaemonStatus {
        self.send(ClientMsg::Status { id: 0 }).await;
        match self.reply().await {
            ServerMsg::Status { status, .. } => status,
            other => panic!("expected Status, got {other:?}"),
        }
    }

    /// Every terminal listed: its address, state and whether it is kept.
    async fn listed(&mut self) -> Vec<(String, TerminalState, bool)> {
        self.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
        loop {
            if let ServerMsg::Snapshot { sessions, .. } = self.reply().await {
                return sessions
                    .iter()
                    .flat_map(|s| s.terminals.iter().map(move |t| (t.address(&s.name), t.state.clone(), t.keep)))
                    .collect();
            }
        }
    }

    /// The answer to the request just sent: `Done` too.
    async fn answer(&mut self) -> ServerMsg {
        loop {
            match self.next().await.expect("the daemon hung up") {
                ServerMsg::Output(_)
                | ServerMsg::Screen(_)
                | ServerMsg::Presence(_)
                | ServerMsg::ControlMoved(_)
                | ServerMsg::AccessChanged
                | ServerMsg::HistoryAdded { .. }
                | ServerMsg::Event { .. } => {}
                news if news.is_owners_news() => {}
                ServerMsg::Error { id: None, .. } => {}
                other => return other,
            }
        }
    }

    /// Send `msg`, expecting it refused: why.
    async fn refused(&mut self, msg: ClientMsg) -> String {
        self.send(msg).await;
        match self.answer().await {
            ServerMsg::Error { message, .. } => message,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// End session `name`'s terminal and wait until it has ended: it stays
    /// listed, exited, or it was lost.
    /// A refused `Kill` fails at once, saying why, rather than waiting.
    async fn end(&mut self, name: &str) {
        self.send(ClientMsg::Kill { id: 0, terminal: name.into() }).await;
        // Its answer: `Done`, or a refusal (an `Error` with an id); what
        // else comes meanwhile (its exit, if attached) is skipped.
        loop {
            match self.next().await.expect("the daemon hung up") {
                ServerMsg::Done { .. } => break,
                ServerMsg::Error { id: Some(_), message } if message.contains("has already ended") => break,
                ServerMsg::Error { id: Some(_), message } => panic!("ending {name} was refused: {message}"),
                _ => {}
            }
        }
        let ended = eventually(WAIT, async || {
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
        });
        ended.await.unwrap_or_else(|last| panic!("{name} never ended: {last:?}"));
    }
}

/// A copy of `yori` whose build salt is `n` (crates/yori/src/home.rs):
/// build number `n`, made once per test process. A debug `yori` is about
/// 100 MB (it was over 200 MB with full debug info), and writing one for every machine that asked kept the disk
/// busy enough that daemons, which copy their binary when they start, took
/// longer to listen than the tests waited. The copies are in
/// [`salted_dir`], removed when this process exits; those of test
/// processes that are gone are removed when the first copy is made.
fn salted(n: u32) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let mut made = SALTED.lock().unwrap();
    if let Some(s) = made.iter().find(|s| s.n == n) {
        return s.path.clone();
    }
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    if made.is_empty() {
        extern "C" fn remove_salted() {
            let _ = std::fs::remove_dir_all(salted_dir());
        }
        // SAFETY: registers a plain function to run at exit; libtest
        // leaves through `exit` whether the tests pass or fail.
        unsafe { libc::atexit(remove_salted) };
        for entry in std::fs::read_dir(tmp).into_iter().flatten().filter_map(Result::ok) {
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(|n| n.strip_prefix("salted-")).and_then(|p| p.parse::<i32>().ok())
            else {
                continue;
            };
            // SAFETY: signal 0 only checks whether the process exists.
            let gone = unsafe { libc::kill(pid, 0) } != 0
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            if gone {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    const SALT: &[u8] = b"yori-build-salt:";
    let mut bytes = std::fs::read(env!("CARGO_BIN_EXE_yori")).unwrap();
    let at = bytes.windows(SALT.len()).position(|w| w == SALT).expect("the binary has a build salt");
    bytes[at + SALT.len()..at + SALT.len() + 16].copy_from_slice(format!("{n:016}").as_bytes());
    let path = salted_dir().join(format!("build-{n}")).join("yori");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    write_binary(&path, &bytes);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    if cfg!(target_os = "macos") {
        let signed = Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(&path).status().unwrap();
        assert!(signed.success());
    }
    let build = build_id(&path);
    made.push(Salted { n, path: path.clone(), build });
    path
}

/// Where this process keeps [`salted`]'s builds, on disk.
fn salted_dir() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("salted-{}", std::process::id()))
}

/// The builds [`salted`] made.
static SALTED: Mutex<Vec<Salted>> = Mutex::new(Vec::new());

struct Salted {
    n: u32,
    path: PathBuf,
    build: String,
}

/// If `bin` is (a link to) one of [`salted`]'s builds: that file and its build.
fn salted_build_of(bin: &Path) -> Option<(PathBuf, String)> {
    use std::os::unix::fs::MetadataExt as _;
    let ino = std::fs::metadata(bin).ok()?.ino();
    let made = SALTED.lock().unwrap();
    let s = made.iter().find(|s| std::fs::metadata(&s.path).is_ok_and(|m| m.ino() == ino))?;
    Some((s.path.clone(), s.build.clone()))
}

/// Write a binary we'll run, through a child process: had this process
/// opened it for writing, a child forked meanwhile by another test (which
/// holds every descriptor until it execs) could make running it fail with
/// "text file busy".
fn write_binary(path: &Path, bytes: &[u8]) {
    let mut cat = Command::new("/bin/sh").args(["-c", "cat > \"$0\""]).arg(path).stdin(Stdio::piped()).spawn().unwrap();
    cat.stdin.take().unwrap().write_all(bytes).unwrap();
    assert!(cat.wait().unwrap().success(), "writing {}", path.display());
}

/// The number after `marker` on the screen.
pub(crate) fn number_after(screen: &str, marker: &str) -> String {
    let after = screen.rsplit(marker).next().unwrap_or_default();
    let n: String = after.chars().take_while(char::is_ascii_digit).collect();
    assert!(!n.is_empty(), "no number after {marker:?} in {screen:?}");
    n
}

fn build_id(bin: &Path) -> String {
    yori_daemon::version::build_of(bin).unwrap().build
}

/// Does the holder `pid` run from `copy`, the copy of its build?
fn runs_from(pid: u32, copy: &Path) -> bool {
    platform::command_line(pid).is_some_and(|line| line.starts_with(&format!("{} holder ", copy.display())))
}

#[tokio::test(flavor = "multi_thread")]
async fn restarting_onto_a_new_build_keeps_the_program_and_its_exact_screen() {
    let m = Machine::new();
    let (old, new) = (m.build(1), m.build(2));
    m.start_daemon(&old);
    let mut alice = m.connect().await;
    alice.create("work", m.shell()).await;
    alice.attach("work").await;
    alice.types("echo before-$((40+2)) pid-$$\r").await;
    alice.until_screen_shows("before-42 pid-").await;
    let shell = number_after(&alice.screen.text(), "before-42 pid-");
    // Its holder runs from the copy of its build the daemon keeps.
    let holder = alice.status().await.holders[0].pid.unwrap();
    assert!(runs_from(holder, &m.copy_of(&build_id(&old))), "{:?}", platform::command_line(holder));

    let out = m.cmd(&new).arg("restart").output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
    let expected = format!("restarted onto {V} (build {}); 1 terminal kept; 1 old holder draining", build_id(&new));
    let lines: Vec<&str> = said.trim().lines().collect();
    let handing = format!("handing 1 terminal over to {V} (build {})", build_id(&new));
    assert_eq!(lines, [handing.as_str(), expected.as_str()], "{said}");
    alice.until_hung_up().await;
    m.wait_for_started_daemons_to_exit();

    let mut bob = m.connect().await;
    let status = bob.status().await;
    assert_eq!(status.build.build, build_id(&new));
    bob.attach("work").await;
    bob.until_screen_shows("before-42").await;
    assert!(!bob.approximate, "a planned restart restores the screen exactly");
    bob.types("echo after-$((5*5)) pid-$$\r").await;
    bob.until_screen_shows(&format!("after-25 pid-{shell}")).await;

    // New terminals start in the new build's holder; the old one drains.
    bob.create("fresh", vec!["/bin/cat".into()]).await;
    let status = bob.status().await;
    let current: Vec<_> = status.holders.iter().filter(|h| h.current).map(|h| h.build.as_str()).collect();
    assert_eq!(current, [build_id(&new)]);
    let old_holder = status.holders.iter().find(|h| h.build == build_id(&old)).expect("the old holder");
    assert_eq!(old_holder.terminals, 1);
    let old_pid = old_holder.pid.unwrap();
    assert!(m.copy_of(&build_id(&old)).exists() && m.copy_of(&build_id(&new)).exists());
    bob.end("work").await;
    assert!(platform::exits_within(old_pid, WAIT), "the old holder exits once drained");
    let old_copy = m.home.join("builds").join(build_id(&old));
    assert!(eventually(WAIT, async || holds(!old_copy.exists())).await.is_ok(), "the drained build's copy is removed");
    assert!(m.copy_of(&build_id(&new)).exists(), "the running daemon's build's copy is kept");
    bob.end("fresh").await;
}

/// `yori restart` says each file the daemon it restarted onto left as it
/// is, and why, in the words `yori holders` says it: here a trust store
/// of a later file major, which no build of this release reads.
#[tokio::test(flavor = "multi_thread")]
async fn restart_says_each_file_the_new_daemon_left_as_it_is_as_yori_holders_does() {
    let m = Machine::new();
    let (old, new) = (m.build(1), m.build(2));
    std::fs::write(m.home.join("trust.json"), r#"{"format": 99}"#).unwrap();
    m.start_daemon(&old);

    let out = m.cmd(&new).arg("restart").output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
    let line = "trust file left as it is: a later release wrote it (file major 99)";
    let lines: Vec<&str> = said.trim().lines().collect();
    assert_eq!(lines.last(), Some(&line), "said after the summary: {said}");
    let holders = m.cmd(&new).arg("holders").output().unwrap();
    let holders = String::from_utf8_lossy(&holders.stdout);
    assert!(holders.lines().any(|l| l == line), "the same words as yori holders: {holders}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_holder_stopped_across_a_restart_keeps_its_terminal_unreachable_then_restores_it_exactly() {
    let m = Machine::new();
    let (old, new) = (m.build(1), m.build(2));
    m.start_daemon(&old);
    let mut alice = m.connect().await;
    alice.create("work", m.shell()).await;
    alice.attach("work").await;
    alice.types("echo before-$((40+2)) pid-$$\r").await;
    alice.until_screen_shows("before-42 pid-").await;
    let shell = number_after(&alice.screen.text(), "before-42 pid-");
    let holder = alice.status().await.holders[0].pid.unwrap();

    // The holder is alive but answers nobody (the machine kills it on drop,
    // stopped or not).
    // SAFETY: kill has no memory effects; the holder is this test's.
    unsafe { libc::kill(holder as i32, libc::SIGSTOP) };
    let out = m.cmd(&new).arg("restart").output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
    assert!(said.contains("1 terminal kept; 1 holder not answering (1 terminal unreachable"), "{said}");
    alice.until_hung_up().await;
    m.wait_for_started_daemons_to_exit();

    let mut bob = m.connect().await;
    let status = bob.status().await;
    assert!(status.lost.is_empty(), "never reported lost: {status:?}");
    assert!(status.terminals[0].unreachable, "{status:?}");
    assert!(m.home.join("state").join("restart.state").exists(), "its saved screen is kept");
    bob.attach("work").await;
    assert!(bob.screen.text().contains("before-42"), "its saved screen is shown: {}", bob.screen.text());
    assert!(matches!(bob.reply().await, ServerMsg::Error { message: e, .. } if e.contains("work/1 is unreachable")));
    let holders = m.cmd(&new).arg("holders").output().unwrap();
    let listed = String::from_utf8_lossy(&holders.stdout);
    assert!(listed.contains("terminal work/1: unreachable"), "{listed}");

    // It answers again: the daemon, still trying, takes it over with the
    // saved screen, exactly.
    // SAFETY: as above.
    unsafe { libc::kill(holder as i32, libc::SIGCONT) };
    let status = loop {
        let status = bob.status().await;
        if !status.terminals[0].unreachable {
            break status;
        }
    };
    assert!(status.lost.is_empty() && status.terminals[0].approximate.is_none(), "{status:?}");
    assert!(!m.home.join("state").join("restart.state").exists(), "the kept screen was taken over");
    bob.types("echo after-$((5*5)) pid-$$\r").await;
    bob.until_screen_shows(&format!("after-25 pid-{shell}")).await;
    assert!(bob.screen.text().contains("before-42"), "{}", bob.screen.text());
    assert!(!bob.approximate, "the screen is exact");
    bob.end("work").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_crash_programs_survive_and_screens_are_marked_approximate() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let mut alice = m.connect().await;
    alice.create("work", m.shell()).await;
    alice.attach("work").await;
    alice.types("echo before-$((40+2)) pid-$$\r").await;
    alice.until_screen_shows("before-42 pid-").await;
    let shell = number_after(&alice.screen.text(), "before-42 pid-");

    for child in m.children.lock().unwrap().iter_mut() {
        child.kill().unwrap(); // SIGKILL: no screens saved
        child.wait().unwrap();
    }
    alice.until_hung_up().await;

    m.start_daemon(&bin);
    let mut bob = m.connect().await;
    bob.attach("work").await;
    // The mark comes right after `Attached`.
    while !bob.approximate {
        bob.next().await.expect("the daemon stays up");
    }
    bob.until_screen_shows("before-42").await;
    let why = bob.status().await.terminals[0].approximate.clone().unwrap_or_default();
    assert!(why.contains("the daemon stopped without saving its screen"), "{why}");
    bob.types("echo after-$((5*5)) pid-$$\r").await;
    bob.until_screen_shows(&format!("after-25 pid-{shell}")).await;
    bob.end("work").await;
}

/// A session's history is on disk as each entry is
/// decided (synced within a second): a daemon killed (SIGKILL, nothing
/// saved) loses none of what was written, and the next one reads it back,
/// as `yori history --json` (the export) says before and after.
#[tokio::test(flavor = "multi_thread")]
async fn a_sessions_history_outlives_a_crash_and_yori_history_says_the_same_after_it() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let mut alice = m.connect().await;
    alice.create("work", vec!["/bin/cat".into()]).await;
    alice.attach("work").await;
    let read = |m: &Machine| -> Vec<serde_json::Value> {
        let out = m.cmd(&bin).args(["history", "work", "--json"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    };
    let mut before = read(&m);
    assert!(
        eventually(WAIT, async || holds({
            before = read(&m);
            before.iter().any(|e| e["kind"] == "control" && e["how"] == "attached")
        }))
        .await
        .is_ok()
    );
    let kinds: Vec<&str> = before.iter().filter_map(|e| e["kind"].as_str()).collect();
    assert_eq!(kinds, ["terminal-started", "joined", "control"], "{before:#?}");
    assert_eq!(before[2]["text"], "test drives work/1");
    // On disk, every one of them (the daemon's writer has them).
    let on_disk =
        || yori_daemon::history::read_all(&m.home).iter().find(|(_, name, _)| name == "work").map_or(0, |s| s.2.len());
    assert!(
        eventually(WAIT, async || holds(on_disk() == before.len())).await.is_ok(),
        "{} of {} on disk",
        on_disk(),
        before.len()
    );

    for child in m.children.lock().unwrap().iter_mut() {
        child.kill().unwrap(); // SIGKILL: nothing saved
        child.wait().unwrap();
    }
    alice.until_hung_up().await;
    m.start_daemon(&bin);
    // Back within a minute: nobody has left yet, nothing new is recorded.
    assert_eq!(read(&m), before);
    let ended = m.cmd(&bin).args(["history", "--ended"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&ended.stdout).trim(), "no ended session's history is kept");
    let mut bob = m.connect().await;
    bob.end("work").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_whose_holder_dies_is_lost_and_what_it_started_ends() {
    let m = Machine::new();
    m.start_daemon(&m.build(1));
    let mut alice = m.connect().await;
    alice.create("work", escaping_program()).await;
    alice.attach("work").await;
    alice.until_screen_shows("-end").await;
    let (escaped, _cleanup) = escaped_and_cleanup(&alice.screen.text());
    let holder = m.connect().await.status().await.holders[0].pid.unwrap();
    // SAFETY: kill has no memory effects; the holder is this test's.
    unsafe { libc::kill(holder as i32, libc::SIGKILL) };
    while !alice.lost {
        alice.next().await.expect("the daemon stays up");
    }
    let socket = m.home.join("holders").join(format!("{holder}.sock"));
    assert!(!socket.exists() && !socket.with_extension("major").exists(), "the dead holder's files are removed");
    // In a session of its own, nothing but the daemon's sweep reaches it.
    assert!(platform::exits_within(escaped, WAIT), "what the lost terminal's program started was ended");
    let mut bob = m.connect().await;
    let status = bob.status().await;
    assert_eq!(status.lost, ["work/1"]);
    assert!(status.terminals.is_empty());
    // And the next terminal starts in a fresh holder.
    bob.create("next", vec!["/bin/cat".into()]).await;
    bob.end("next").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_holder_says_its_major_beside_its_socket_until_it_exits_and_its_release_in_its_hello() {
    use std::os::unix::fs::PermissionsExt as _;
    let m = Machine::new();
    m.start_daemon(&m.build(1));
    let mut alice = m.connect().await;
    alice.create("work", vec!["/bin/cat".into()]).await;
    let status = alice.status().await;
    let holder = &status.holders[0];
    // As major 1 says a build's release: never the commit.
    assert_eq!(holder.version, yori_version::Version::parse(V).release);
    let pid = holder.pid.unwrap();
    let major = m.home.join("holders").join(format!("{pid}.major"));
    assert_eq!(std::fs::read_to_string(&major).unwrap(), "1\n");
    assert_eq!(std::fs::metadata(&major).unwrap().permissions().mode() & 0o777, 0o600);
    alice.end("work").await;
    assert!(platform::exits_within(pid, WAIT), "the holder exits once drained");
    assert!(!major.exists() && !major.with_extension("sock").exists(), "it removes both as it exits");
}

/// What a program in a PTY printed, read on a thread, with waits for text.
struct Pty {
    seen: Arc<(Mutex<Vec<u8>>, Condvar)>,
    writer: Box<dyn std::io::Write + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

impl Pty {
    fn spawn(m: &Machine, bin: &Path, args: &[&str]) -> Pty {
        Pty::spawn_in(m, bin, args, &m.home)
    }

    /// As [`Pty::spawn`], in the folder `cwd` (a session `yori new` starts
    /// is named after it).
    fn spawn_in(m: &Machine, bin: &Path, args: &[&str], cwd: &Path) -> Pty {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        let pair =
            native_pty_system().openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 }).unwrap();
        let mut cmd = CommandBuilder::new(bin);
        cmd.args(args);
        cmd.cwd(cwd);
        cmd.env_clear();
        let (k, v) = yori_proto::timers::short_env();
        cmd.env(k, v);
        cmd.env(yori_daemon::TEST_STARTED_VAR, "1");
        let put = yori_daemon::PUT_BASE_VAR;
        for (k, v) in [("YORI_HOME", m.home.as_os_str()), ("HOME", m.home.as_os_str()), (put, m.home.as_os_str())] {
            cmd.env(k, v);
        }
        cmd.env("PATH", "/usr/bin:/bin");
        cmd.env("TERM", "xterm-256color");
        cmd.env("USER", "pat");
        let child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let writer = pair.master.take_writer().unwrap();
        let seen = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let filling = seen.clone();
        std::thread::spawn(move || {
            let _master = pair.master; // the PTY stays open while this reads
            let mut buf = [0u8; 8192];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                filling.0.lock().unwrap().extend_from_slice(&buf[..n]);
                filling.1.notify_all();
            }
        });
        Pty { seen, writer, child }
    }

    fn len(&self) -> usize {
        self.seen.0.lock().unwrap().len()
    }

    /// Wait until `text` was printed after byte `from`; returns where it ended.
    fn until(&self, text: &str, from: usize) -> usize {
        let deadline = Instant::now() + WAIT;
        let mut seen = self.seen.0.lock().unwrap();
        loop {
            if let Some(at) = seen[from.min(seen.len())..].windows(text.len()).position(|w| w == text.as_bytes()) {
                return from + at + text.len();
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "{text:?} never came; saw {:?}",
                String::from_utf8_lossy(&seen[from.min(seen.len())..])
            );
            seen = self.seen.1.wait_timeout(seen, left).unwrap().0;
        }
    }

    fn types(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).unwrap();
        self.writer.flush().unwrap();
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn yori_attach_reconnects_by_itself_when_the_daemon_restarts() {
    let m = Machine::new();
    let (old, new) = (m.build(1), m.build(2));
    m.start_daemon(&old);
    m.connect().await.create("work", vec!["/bin/cat".into()]).await;

    let mut pat = Pty::spawn(&m, &old, &["attach", "work"]);
    pat.until("you drive", 0);
    pat.types(b"one-$((1))\r");
    pat.until("one-$((1))", 0);

    let mark = pat.len();
    let out = m.cmd(&new).arg("restart").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let reconnecting = pat.until("reconnecting", mark);
    // Back on the new daemon: the screen is drawn again and keys reach cat.
    let redrawn = pat.until("one-$((1))", reconnecting);
    pat.until("you drive", redrawn);
    pat.types(b"two-after\r");
    pat.until("two-after", redrawn);

    pat.types(b"\x1dd");
    pat.until("[detached]", redrawn);
    m.connect().await.end("work").await;
}

/// Wait until a program inside a terminal writes to the FIFO at `path`.
fn wait_for_fifo(path: &Path) -> String {
    let (got, said) = std::sync::mpsc::channel();
    let reading = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = got.send(std::fs::read_to_string(&reading).unwrap_or_default());
    });
    // Generous: what runs before it writes (an install's restart, which
    // reads and copies the whole debug binary) took over 60 s once under a
    // full test run on a loaded machine.
    let within = Duration::from_secs(240);
    match said.recv_timeout(within) {
        Ok(text) => text,
        Err(_) => {
            // Let the reader go before failing: open the write end once.
            let _ = std::fs::write(path, b"");
            panic!("nothing was written to {} within {} s", path.display(), within.as_secs());
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn just_install_from_inside_a_terminal_restarts_the_daemon_and_the_terminal_keeps_running() {
    let m = Machine::new();
    let bin_dir = m.bins.join("bin");
    let installed = m.build_at(&bin_dir.join("yori"), 1);
    let new = m.build(2);
    m.start_daemon(&installed);
    let done = m.root.join("done");
    let c = std::ffi::CString::new(done.to_str().unwrap()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);

    let mut alice = m.connect().await;
    alice.create("build", m.shell()).await;
    alice.attach("build").await;
    alice.types("echo before-$((40+2)) pid-$$\r").await;
    alice.until_screen_shows("before-42 pid-").await;
    let shell = number_after(&alice.screen.text(), "before-42 pid-");
    let old_holder = alice.status().await.holders[0].pid.unwrap();
    let old_build = build_id(&installed);

    // What `just install` runs (scripts/install.sh), from inside the terminal,
    // installing a ready build into the scratch bin dir.
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh");
    let line = format!(
        "YORI_INSTALL_FROM={} {} {} 2>&1 | tee {}/install.out; echo finished >{}\r",
        new.display(),
        script.display(),
        bin_dir.display(),
        m.root.display(),
        done.display()
    );
    alice.types(&line).await;
    assert_eq!(wait_for_fifo(&done).trim(), "finished");
    let said = std::fs::read_to_string(m.root.join("install.out")).unwrap();
    let restarted = format!("restarted onto {V} (build {}); 1 terminal kept; 1 old holder draining", build_id(&new));
    assert!(said.contains(&restarted), "install said:\n{said}");
    assert_eq!(
        std::fs::read(bin_dir.join("yori")).unwrap(),
        std::fs::read(&new).unwrap(),
        "the new build is installed"
    );
    alice.until_hung_up().await; // the old daemon handed over and exited
    m.wait_for_started_daemons_to_exit();

    let mut bob = m.connect().await;
    let status = bob.status().await;
    assert_eq!(status.build.build, build_id(&new), "the daemon runs the new build");
    // The installed binary was replaced; the old holder runs on, from its copy.
    assert!(runs_from(old_holder, &m.copy_of(&old_build)), "{:?}", platform::command_line(old_holder));
    assert_eq!(build_id(&m.copy_of(&old_build)), old_build);
    bob.attach("build").await;
    // The same shell, with its screen: what it printed before and during the install.
    // (That line is 81 columns: it wraps on this 80-column screen.)
    bob.until_screen_shows("1 terminal kept").await;
    let text = bob.screen.text();
    assert!(text.contains("before-42") && text.contains("installed"), "{text}");
    assert!(!bob.approximate);
    bob.types("echo still-$((6*7)) pid-$$\r").await;
    bob.until_screen_shows(&format!("still-42 pid-{shell}")).await;

    // The new daemon was started from inside "build", whose token its shell
    // carries; neither it nor the holders it starts carry it, so ending
    // "build" ends neither them nor the other terminals.
    bob.create("fresh", vec!["/bin/cat".into()]).await;
    let new_holder = bob.status().await.holders.iter().find(|h| h.current).and_then(|h| h.pid).unwrap();
    if cfg!(target_os = "linux") {
        for pid in [status.pid, new_holder] {
            let env = match std::fs::read(format!("/proc/{pid}/environ")) {
                Ok(env) => env,
                // The daemon isn't dumpable (it holds the key), so its
                // environment is root's: it can't be read, nor inherited.
                Err(e) if pid == status.pid && e.kind() == std::io::ErrorKind::PermissionDenied => continue,
                Err(e) => panic!("reading {pid}'s environment: {e}"),
            };
            assert!(!String::from_utf8_lossy(&env).contains(sweep::TOKEN_VAR), "{pid} carries the token");
        }
    }
    let mut carol = m.connect().await;
    carol.end("build").await;
    let status = carol.status().await;
    assert_eq!(status.terminals.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["fresh/1"], "{status:?}");
    assert!(!platform::exits_within(new_holder, Duration::ZERO), "the new holder runs on");
    carol.end("fresh").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_with_no_daemon_running_only_says_so() {
    let m = Machine::new();
    let bin = m.build(1);
    let out = m.cmd(&bin).arg("restart").output().unwrap();
    assert!(out.status.success());
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.starts_with(&format!("no daemon running; the next yori command starts {V}")), "{said}");
    let checked = m.cmd(&bin).args(["restart", "--check"]).output().unwrap();
    assert!(checked.status.success() && checked.stdout.is_empty());
}

/// A test that panics while it holds its machine's children still has
/// every process of the machine stopped, and its folders removed, as the
/// machine is dropped: the poisoned list doesn't stop the cleanup.
#[test]
fn a_machine_stops_its_processes_after_a_panic_while_its_children_are_held() {
    let (said, seen) = std::sync::mpsc::channel();
    let panicked = std::thread::spawn(move || {
        let m = Machine::new();
        let bin = m.build(1);
        m.start_daemon(&bin);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async { m.connect().await.create("work", vec!["/bin/cat".into()]).await });
        said.send((m.processes(), m.root.clone())).unwrap();
        let _children = m.children.lock().unwrap();
        panic!("a test failing while it holds its machine's children");
    })
    .join();
    assert!(panicked.is_err(), "the test's thread didn't panic");
    let (running, root) = seen.recv().unwrap();
    assert!(running.iter().any(|(_, line)| line.contains(" holder --home ")), "no holder to stop: {running:?}");
    let folder = format!("{}/", root.display());
    let left: Vec<_> = platform::command_lines().into_iter().filter(|(_, line)| line.contains(&folder)).collect();
    assert!(left.is_empty(), "still running once the machine was dropped: {left:?}");
    assert!(!root.exists(), "its folders stayed");
}

mod platform {
    use std::time::Duration;

    /// The process's arguments joined by spaces, with a trailing space.
    pub fn command_line(pid: u32) -> Option<String> {
        if cfg!(target_os = "linux") {
            let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let args: Vec<String> = raw.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
            return Some(format!("{} ", args.join(" ").trim_end()));
        }
        let out = std::process::Command::new("/bin/ps").args(["-o", "args=", "-p", &pid.to_string()]).output().ok()?;
        let args = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!args.is_empty()).then(|| format!("{args} "))
    }

    /// Every process's pid and arguments joined by spaces, at full length
    /// (`-ww`). A zombie has none: it shows only its name.
    pub fn command_lines() -> Vec<(u32, String)> {
        let out = std::process::Command::new("/bin/ps").args(["-A", "-ww", "-o", "pid=,args="]).output().unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let (pid, args) = line.trim_start().split_once(' ')?;
                Some((pid.parse().ok()?, args.to_string()))
            })
            .collect()
    }

    /// Whether `pid` has exited and been reaped by its parent: gone, not a
    /// zombie (a zombie still holds its pid, and is a parent's bug).
    pub fn exits_within(pid: u32, within: Duration) -> bool {
        let deadline = std::time::Instant::now() + within;
        if !exits_at_all_within(pid, within) {
            return false;
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        super::eventually_blocking(left, || super::holds(!is_zombie(pid))).is_ok()
    }

    /// The children of `parent` that are zombies: exited, never waited for.
    pub fn zombie_children(parent: u32) -> Vec<u32> {
        let out = std::process::Command::new("/bin/ps").args(["-A", "-o", "pid=,ppid=,stat="]).output().unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| match line.split_whitespace().collect::<Vec<_>>()[..] {
                [pid, ppid, stat] if ppid == parent.to_string() && stat.starts_with('Z') => pid.parse().ok(),
                _ => None,
            })
            .collect()
    }

    /// Whether `pid` is a zombie: exited, its parent not having waited.
    fn is_zombie(pid: u32) -> bool {
        if cfg!(target_os = "linux") {
            // The state follows the command's closing parenthesis.
            return std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')));
        }
        let out = std::process::Command::new("/bin/ps").args(["-o", "stat=", "-p", &pid.to_string()]).output();
        out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim_start().starts_with('Z'))
    }

    /// Linux: a pidfd becomes readable when the process exits.
    #[cfg(target_os = "linux")]
    fn exits_at_all_within(pid: u32, within: Duration) -> bool {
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
    fn exits_at_all_within(pid: u32, within: Duration) -> bool {
        // SAFETY: plain kqueue calls on a queue we own and close.
        unsafe {
            let kq = libc::kqueue();
            assert!(kq >= 0);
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

// What the review found: daemons racing, the lock passing on a handover,
// a daemon older than 0.1.1, stubborn programs, output during the
// handover window, refused installs, and attach never starting a daemon.

/// The frames a daemon older than 0.1.1 was sent after the hello, in order.
type Asked = Arc<Mutex<Vec<Vec<u8>>>>;

impl Machine {
    /// A daemon inside this test process on the machine's socket, of
    /// `build`, its clients keeping `clients'` kinds of file. Its holders
    /// run in this process.
    async fn in_process_daemon(
        &self,
        build: yori_proto::BuildInfo,
        clients: Vec<FileKind>,
    ) -> tokio::task::JoinHandle<()> {
        let socket = self.home.join("daemon.sock");
        let listener = yori_daemon::Daemon::bind_unix(&socket).unwrap();
        let mut config = yori_daemon::Config::new(
            Some(self.home.clone()),
            Some(socket),
            build,
            yori_daemon::Launch::InProcess,
            clients,
        );
        // As the processes' daemons: never on the real port.
        config.any_port = true;
        let daemon = yori_daemon::Daemon::start(config).await.unwrap();
        self.in_process.lock().unwrap().push(daemon.clone());
        tokio::spawn(async move {
            let _ = daemon.serve_unix(listener).await;
        })
    }

    /// A daemon older than 0.1.1 on the machine's socket: it speaks only
    /// client protocol `speaks`, and refuses this build's hello saying so.
    /// Every frame it is sent after a hello is recorded in the returned
    /// list.
    fn older_daemon(&self, speaks: u32) -> (tokio::task::JoinHandle<()>, Asked) {
        let socket = self.home.join("daemon.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let recorded = asked.clone();
        let serving = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { return };
                let (r, w) = stream.into_split();
                let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
                let Ok(Some(hello)) = proto::recv_hello(&mut rd).await else { continue };
                let no = format!("protocol {} is not supported (this daemon speaks {speaks})", hello.version);
                let _ = proto::send_greeting(&mut wr, &Greeting::Refused(no)).await;
                while let Ok(Some(frame)) = proto::recv_frame(&mut rd).await {
                    recorded.lock().unwrap().push(frame.to_vec());
                }
            }
        });
        (serving, asked)
    }

    /// Spawn `bin daemon [args]` without waiting; its stderr lines go to
    /// `lines` tagged with `tag`.
    fn spawn_daemon(
        &self,
        bin: &Path,
        args: &[&str],
        tag: usize,
        lines: std::sync::mpsc::Sender<(usize, String)>,
    ) -> Child {
        let mut child =
            self.cmd(bin).arg("daemon").args(args).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let stderr = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = lines.send((tag, line));
            }
            let _ = lines.send((tag, "<closed>".into()));
        });
        child
    }
}

impl Client {
    /// Ask the daemon, in major 1, to hand over in place to the build at
    /// `successor` (installed where the daemon was started from);
    /// the connection stays open (the daemon execs only once it closes).
    async fn hand_over_in_place_to(&mut self, successor: &Path) -> ServerMsg {
        let successor = successor_at(successor);
        self.send(ClientMsg::HandoverInPlace { id: 1, successor, force: false }).await;
        self.reply().await
    }

    /// Ask the daemon, in major 1, to hand over to `successor`; the
    /// connection stays open (the daemon exits only once it closes).
    async fn hand_over_to(&mut self, successor: &Path) -> ServerMsg {
        let successor = successor_at(successor);
        self.send(ClientMsg::Handover { id: 1, successor, force: false, check: false }).await;
        self.reply().await
    }
}

/// The build at `binary` as a hand-over's successor: everything this
/// build speaks and reads.
fn successor_at(binary: &Path) -> yori_proto::Successor {
    let build = yori_daemon::version::build_of(binary).unwrap();
    yori_daemon::this_build_as_successor(yori_daemon::version::release_of(&build.version), &build.build, &[])
}

fn mkfifo(path: &Path) {
    let c = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "{}", std::io::Error::last_os_error());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_older_than_0_1_1_is_left_running_and_the_cli_says_to_stop_it() {
    // From before holders (protocol 1), and the last build before 0.1.1.
    for speaks in [1, yori_proto::PROTOCOL_VERSION - 1] {
        is_left_running_and_told_to_stop(speaks).await;
    }
}

/// A daemon older than 0.1.1, speaking `speaks`, is asked nothing: each
/// command says to stop it, `yori restart` and `yori holders` with exit 3.
async fn is_left_running_and_told_to_stop(speaks: u32) {
    let m = Machine::new();
    let bin = m.build(1);
    let (serving, asked) = m.older_daemon(speaks);
    for command in ["holders", "restart", "restart --check"] {
        let out = m.cmd(&bin).args(command.split(' ')).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(3), "yori {command}: {said}");
        assert!(said.contains("is older than 0.1.1") && said.contains("Stop it"), "yori {command}: {said}");
    }
    let ls = m.cmd(&bin).arg("ls").output().unwrap();
    let said = String::from_utf8_lossy(&ls.stderr);
    assert!(!ls.status.success(), "{said}");
    assert!(said.contains("is older than 0.1.1 and can't hand its terminals over to this build: stop it"), "{said}");
    let refused = format!("protocol {} is not supported (this daemon speaks {speaks})", yori_proto::PROTOCOL_VERSION);
    assert!(said.contains(&refused), "{said}");
    assert!(asked.lock().unwrap().is_empty(), "nothing was asked of it");
    serving.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_crash_several_daemons_starting_at_once_leave_exactly_one_running() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    m.connect().await.create("work", vec!["/bin/cat".into()]).await;
    for round in 0..3 {
        for child in m.children.lock().unwrap().iter_mut() {
            let _ = child.kill(); // SIGKILL: a crash, the socket file stays
            let _ = child.wait();
        }
        m.children.lock().unwrap().clear();
        let (lines, said) = std::sync::mpsc::channel();
        for i in 0..6 {
            // The machine owns each the moment it starts: whatever fails
            // next, every one of them is ended.
            let child = m.spawn_daemon(&bin, &[], i, lines.clone());
            m.children.lock().unwrap().push(child);
        }
        let (mut running, mut refused) = (None, Vec::new());
        while running.is_none() || refused.len() < 5 {
            let (i, line) = said.recv_timeout(WAIT).expect("every daemon either runs or refuses");
            if line.contains("listening on") {
                assert!(running.replace(i).is_none(), "round {round}: two daemons run: {i} and {running:?}");
            } else if line.contains("a daemon is already running for this home") {
                refused.push(i);
            }
        }
        for &i in &refused {
            let status = m.children.lock().unwrap()[i].wait().unwrap();
            assert!(!status.success(), "round {round}: a refused daemon exits with a failure");
        }
        let running = m.children.lock().unwrap()[running.unwrap()].id();
        let mut alice = m.connect().await;
        let status = alice.status().await;
        assert_eq!(status.pid, running);
        assert_eq!(status.terminals.len(), 1, "round {round}: {status:?}");
        assert!(status.lost.is_empty(), "round {round}: {status:?}");
    }
    m.connect().await.end("work").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_daemon_waits_for_the_one_handing_over_to_let_go() {
    let m = Machine::new();
    let (old, new) = (m.build(1), m.build(2));
    m.start_daemon(&old);
    let old_pid = m.children.lock().unwrap()[0].id();
    m.connect().await.create("work", vec!["/bin/cat".into()]).await;

    let mut asking = m.connect_in_major_one().await;
    assert_eq!(asking.hand_over_to(&new).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
    let (lines, said) = std::sync::mpsc::channel();
    let next = m.spawn_daemon(&new, &["--after-handover"], 0, lines);
    // The old daemon still holds the home: the new one waits for it.
    assert_eq!(yori_daemon::lock::holder(&m.home), Some(old_pid));
    assert!(said.try_recv().is_err(), "the new daemon started while the old one held the home");

    drop(asking); // the old daemon exits; its lock goes last
    m.wait_for_started_daemons_to_exit();
    loop {
        let (_, line) = said.recv_timeout(WAIT).expect("the new daemon took over");
        if line.contains("listening on") {
            break;
        }
    }
    assert_eq!(yori_daemon::lock::holder(&m.home), Some(next.id()));
    let status = m.connect().await.status().await;
    assert_eq!(status.terminals.len(), 1);
    m.children.lock().unwrap().push(next);
    m.connect().await.end("work").await;
}

/// A test that ends while a hand-over is under way, its successor still
/// waiting for the home and never made known to the machine (as the one
/// `yori restart` starts isn't), leaves nothing running: the machine
/// stops the successor with everything else of its own, before the daemon
/// handing over lets go of the home. Stopped later, it would take the
/// home once that daemon is stopped, and run on after the home is removed.
#[tokio::test(flavor = "multi_thread")]
async fn a_successor_still_waiting_for_the_home_is_stopped_with_its_machine() {
    use std::os::unix::process::ExitStatusExt as _;
    let m = Machine::new();
    let (old, new) = (m.build(1), m.build(2));
    m.start_daemon(&old);
    m.connect().await.create("work", vec!["/bin/cat".into()]).await;
    let mut asking = m.connect_in_major_one().await;
    assert_eq!(asking.hand_over_to(&new).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
    let mut next =
        m.cmd(&new).args(["daemon", "--after-handover"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let pid = next.id();
    // Waited for here, at once, so whatever ends it finds it gone.
    let (ended, ending) = std::sync::mpsc::channel();
    std::thread::spawn(move || ended.send(next.wait().unwrap()));

    drop(m);
    drop(asking);
    let ended = ending.recv_timeout(WAIT);
    if ended.is_err() {
        // It outlived its machine: this test stops it.
        // SAFETY: kill has no memory effects; the successor is this test's child.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }
    let signal = ended.as_ref().ok().and_then(|status| status.signal());
    assert_eq!(signal, Some(libc::SIGKILL), "the machine didn't stop the successor: {ended:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn yori_kill_says_ended_only_once_a_program_that_ignores_hangup_has_ended() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let mut alice = m.connect().await;
    let script = "trap '' HUP TERM; echo stubborn-pid-$$; while :; do sleep 1; done".to_string();
    alice.create("stubborn", vec!["/bin/sh".into(), "-c".into(), script]).await;
    alice.attach("stubborn").await;
    alice.until_screen_shows("stubborn-pid-").await;
    let program: u32 = number_after(&alice.screen.text(), "stubborn-pid-").parse().unwrap();

    let asked = Instant::now();
    let out = m.cmd(&bin).args(["kill", "stubborn"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ended stubborn");
    assert!(asked.elapsed() >= 2 * yori_daemon::holder::kill_grace(), "it waited for hangup, then terminate");
    assert!(platform::exits_within(program, Duration::ZERO), "the program had really ended");
}

#[tokio::test(flavor = "multi_thread")]
async fn output_printed_during_the_handover_is_replayed_exactly() {
    let m = Machine::new();
    let (old, new) = (m.build(1), m.build(2));
    let (go, printed) = (m.root.join("go"), m.root.join("printed"));
    mkfifo(&go);
    mkfifo(&printed);
    m.start_daemon(&old);
    let mut alice = m.connect().await;
    let script = format!(
        "echo before-$((40+2)); cat {} >/dev/null; echo during-the-$((2*3)); echo >{}; exec cat",
        go.display(),
        printed.display()
    );
    alice.create("printer", vec!["/bin/sh".into(), "-c".into(), script]).await;
    alice.attach("printer").await;
    alice.until_screen_shows("before-42").await;

    let mut asking = m.connect_in_major_one().await;
    assert_eq!(asking.hand_over_to(&new).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
    // No daemon is watching now: the program prints into its holder.
    std::fs::write(&go, b"go\n").unwrap();
    assert_eq!(wait_for_fifo(&printed).trim(), "");
    drop(asking);
    m.wait_for_started_daemons_to_exit();

    m.start_daemon(&new);
    let mut bob = m.connect().await;
    bob.attach("printer").await;
    bob.until_screen_shows("during-the-6").await;
    let text = bob.screen.text();
    assert!(text.starts_with("before-42\nduring-the-6"), "each line once, in order: {text:?}");
    assert!(!bob.approximate, "replayed from the saved position: exact");
    bob.end("printer").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn install_refuses_a_build_that_cant_take_over_even_forced_and_installs_nothing() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh");
    for force in [&[][..], &["--force"][..]] {
        let m = Machine::new();
        let bin = m.build(1);
        // The running daemon's clients keep notes, which this build's
        // don't: it can't read them.
        let mut clients = yori_client::session_chat::file_kinds();
        clients.push(notes());
        let serving = m.in_process_daemon(yori_daemon::version::info("runningbuild"), clients).await;
        std::fs::create_dir_all(m.home.join("notes")).unwrap();
        let note = m.home.join("notes").join("first");
        std::fs::write(&note, [&b"yorinote"[..], &1u32.to_be_bytes()].concat()).unwrap();
        let dir = m.bins.join("bin");
        let mut install = m.cmd(Path::new("/bin/bash"));
        install.arg(&script).args(force).arg(&dir).env("YORI_INSTALL_FROM", &bin);
        let out = install.output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(!out.status.success(), "{said}");
        let why = format!("{} (notes file) is in file major 1", note.display());
        assert!(said.contains(&why) && said.contains("nothing was replaced"), "{force:?}: {said}");
        assert!(!dir.join("yori").exists(), "nothing was installed: {said}");
        serving.abort();
    }

    let m = Machine::new();
    let missing = m.bins.join("not-built").join("yori");
    let out = m
        .cmd(Path::new("/bin/bash"))
        .arg(&script)
        .arg(m.bins.join("bin"))
        .env("YORI_INSTALL_FROM", &missing)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("missing or isn't a working yori binary"), "{said}");
}

/// A kind of file a running daemon's clients keep and this build's don't:
/// each in `notes/` of the home, starting `yorinote`, in file major 1.
fn notes() -> FileKind {
    const NOTES: &[Step] = &[Step::Each(|_| true)];
    let lies = Lies::Magic { folder: |home| home.join("notes"), path: NOTES, magic: b"yorinote", body: Body::Whole };
    FileKind { kind: "notes".into(), reads: 1..=1, first_major: 1, knows: Vec::new(), lies }
}

/// A file of the chat folder, which only clients open, is checked as the
/// daemon's own files are: a successor that doesn't read its kind is
/// refused naming it, and one that does takes over. Only the places its
/// kind's files are at are checked: a copy set aside, or another file in
/// its chat's folder, isn't one, whatever its first bytes.
#[tokio::test(flavor = "multi_thread")]
async fn a_successor_that_doesnt_read_a_chat_folder_file_is_refused_naming_it() {
    let m = Machine::new();
    let clients = yori_client::session_chat::file_kinds();
    let chat_state = clients.iter().find(|kind| kind.kind == "chat-state").unwrap();
    let Lies::Magic { folder, magic, .. } = &chat_state.lies else { panic!("{:?}", chat_state.lies) };
    let state = folder(&m.home).join("chats").join("0a1b").join("state");
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();
    let header = [&magic[..], &chat_state.reads.end().to_be_bytes()].concat();
    std::fs::write(&state, &header).unwrap();
    for other in ["state.corrupt-1", "pieces"] {
        std::fs::write(state.with_file_name(other), &header).unwrap();
    }
    let serving = m.in_process_daemon(yori_daemon::version::info("runningbuild"), clients.clone()).await;
    let mut asking = m.connect_in_major_one().await;
    let release = yori_daemon::version::release_of(yori_daemon::version::current());
    let mut successor = yori_daemon::this_build_as_successor(release, "nextbuild000", &clients);
    successor.files.retain(|reading| reading.kind != "chat-state");
    let why = asking.refused(ClientMsg::Handover { id: 1, successor, force: true, check: true }).await;
    let major = chat_state.reads.end();
    assert!(why.contains(&format!("{} (chat-state file) is in file major {major}", state.display())), "{why}");
    assert!(!why.contains("corrupt") && !why.contains("pieces"), "{why}");
    let successor = yori_daemon::this_build_as_successor(release, "nextbuild000", &clients);
    let asked = ClientMsg::Handover { id: 1, successor, force: false, check: true };
    asking.send(asked).await;
    assert_eq!(asking.answer().await, ServerMsg::HandoverOk { id: 1, terminals: 0 });
    serving.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reconnecting_attach_never_starts_a_daemon_of_its_own() {
    let m = Machine::new();
    let (old, new) = (m.build(1), m.build(2));
    m.start_daemon(&old);
    m.connect().await.create("work", vec!["/bin/cat".into()]).await;
    let pat = Pty::spawn(&m, &old, &["attach", "work"]);
    pat.until("you drive", 0);
    let mark = pat.len();

    let mut asking = m.connect_in_major_one().await;
    assert_eq!(asking.hand_over_to(&new).await, ServerMsg::HandoverOk { id: 1, terminals: 1 });
    drop(asking);
    m.wait_for_started_daemons_to_exit();
    let reconnecting = pat.until("reconnecting", mark);
    // Between daemons: nobody holds the home, and the attach waits.
    assert_eq!(yori_daemon::lock::holder(&m.home), None);

    m.start_daemon(&new);
    let redrawn = pat.until("you drive", reconnecting);
    let status = m.connect().await.status().await;
    assert_eq!(status.build.build, yori_daemon::version::build_of(&new).unwrap().build);
    // The attach (the old binary) never started one: anything started in
    // the background logs to daemon.log.
    let log = std::fs::read_to_string(m.home.join("daemon.log")).unwrap_or_default();
    assert!(!log.contains("listening on"), "a daemon was started in the background: {log}");
    let _ = redrawn;
    m.connect().await.end("work").await;
}

// Each build's private copy of its binary, and a terminal's descendants ending
// with it.

use yori_daemon::holder::sweep;

/// A command that runs the rest of its line in a new session: `setsid`
/// (Linux), or else a perl script of the same name written once into the
/// test's scratch directory (macOS has no `setsid` command), which fails
/// rather than run it in the old session. A path, so it goes in any
/// quoting.
fn setsid() -> String {
    if let Some(path) = ["/usr/bin/setsid", "/bin/setsid"].into_iter().find(|p| Path::new(p).exists()) {
        return path.to_string();
    }
    static SCRIPT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SCRIPT
        .get_or_init(|| {
            use std::os::unix::fs::PermissionsExt as _;
            let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("setsid");
            let text = "#!/usr/bin/perl\nuse POSIX;\nPOSIX::setsid() or die \"setsid: $!\\n\";\nexec @ARGV or die \"exec: $!\\n\";\n";
            // Written beside, then renamed over: other test binaries may be at it too.
            let tmp = path.with_extension(std::process::id().to_string());
            std::fs::write(&tmp, text).unwrap();
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::rename(&tmp, &path).unwrap();
            path.to_str().unwrap().to_string()
        })
        .clone()
}

/// A `sleep` whose environment other processes can read, so the sweep can
/// find a token in it: the system's on Linux; on macOS a copy of it signed
/// anew, as macOS hides the environment of its own programs.
fn sleep_binary() -> &'static str {
    let system = ["/bin/sleep", "/usr/bin/sleep"].into_iter().find(|p| Path::new(p).exists()).unwrap();
    if !cfg!(target_os = "macos") {
        return system;
    }
    static COPY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    COPY.get_or_init(|| {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sleep");
        // Made beside, then renamed over: other test binaries may be at it too.
        let tmp = path.with_extension(std::process::id().to_string());
        std::fs::copy(system, &tmp).unwrap();
        let signed = Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(&tmp).status();
        assert!(signed.unwrap().success(), "signing a copy of {system}");
        std::fs::rename(&tmp, &path).unwrap();
        path.to_str().unwrap().to_string()
    })
}

/// A program that starts a process in a session of its own (out of reach
/// of its terminal's hangup), prints its pid and its token, and runs on.
fn escaping_program() -> Vec<String> {
    let script = format!(
        "{} {} 300 </dev/null >/dev/null 2>&1 & echo escaped-$!-token-${}-end; exec cat",
        setsid(),
        sleep_binary(),
        sweep::TOKEN_VAR
    );
    vec!["/bin/sh".into(), "-c".into(), script]
}

/// The pid and the token a program from [`escaping_program`] printed, and
/// what ends whatever still carries the token when the test ends.
fn escaped_and_cleanup(screen: &str) -> (u32, SweepOnDrop) {
    let escaped = number_after(screen, "escaped-").parse().unwrap();
    let token: String = screen.rsplit("-token-").next().unwrap().chars().take_while(char::is_ascii_hexdigit).collect();
    assert!(sweep::is_token(&token), "{token:?} in {screen:?}");
    let cleanup = SweepOnDrop(token.clone());
    // Polled: while it execs, a process reads for a moment as if it had no
    // environment.
    assert!(
        eventually_blocking(WAIT, || holds(sweep::carrying(&token, &[]).contains(&escaped))).is_ok(),
        "it carries its terminal's token"
    );
    // Escaped only once it runs `sleep`: `$!` is printed as soon as the
    // shell forks, and until `setsid` has made its session and run `sleep`
    // (slow on a busy machine) it is still in its terminal's, so a hangup
    // there (its holder dying) would end it.
    let sleeping = || platform::command_line(escaped).is_some_and(|args| args.starts_with(sleep_binary()));
    assert!(eventually_blocking(WAIT, || holds(sleeping())).is_ok(), "it never left its terminal's session");
    (escaped, cleanup)
}

/// Ends whatever still carries a test's token when the test ends.
struct SweepOnDrop(String);

impl Drop for SweepOnDrop {
    fn drop(&mut self) {
        sweep::sweep(&self.0, &[]);
    }
}

/// Install `bin` at `dest` as `just install` does: written beside it and
/// renamed over it.
fn install_over(bin: &Path, dest: &Path) {
    let tmp = dest.with_extension("new");
    write_binary(&tmp, &std::fs::read(bin).unwrap());
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&tmp, dest).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_keeps_its_build_and_its_copy_when_its_binary_is_replaced() {
    use std::os::unix::fs::PermissionsExt as _;
    let m = Machine::new();
    let installed = m.build_at(&m.bins.join("bin").join("yori"), 1);
    let build = build_id(&installed);
    m.start_daemon_copying(&installed);
    let copy = m.copy_of(&build);
    assert_eq!(build_id(&copy), build, "it copied its binary when it started");
    assert_eq!(std::fs::metadata(copy.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
    let mut alice = m.connect().await;

    // Start a terminal (and so a holder) and end it again: the holder exits.
    async fn holder_comes_and_goes(m: &Machine, alice: &mut Client, name: &str) -> u32 {
        alice.create(name, vec!["/bin/cat".into()]).await;
        let status = alice.status().await;
        let holder = status.holders.iter().find(|h| h.terminals == 1).expect("its holder");
        let pid = holder.pid.unwrap();
        assert!(runs_from(pid, &m.copy_of(&holder.build)), "{:?}", platform::command_line(pid));
        alice.end(name).await;
        assert!(platform::exits_within(pid, WAIT));
        pid
    }

    // A missing or damaged copy is made again from the daemon's binary,
    // which is still its build.
    holder_comes_and_goes(&m, &mut alice, "first").await;
    std::fs::remove_file(&copy).unwrap();
    holder_comes_and_goes(&m, &mut alice, "missing").await;
    assert_eq!(build_id(&copy), build);
    install_over(&m.build(9), &copy);
    holder_comes_and_goes(&m, &mut alice, "damaged").await;
    assert_eq!(build_id(&copy), build);

    // `just install` replaces the binary: the running daemon still is, and
    // says it is, the build it started as, and its holders are too.
    install_over(&m.build(2), &installed);
    assert_ne!(build_id(&installed), build);
    assert_eq!(alice.status().await.build.build, build);
    alice.create("after", vec!["/bin/cat".into()]).await;
    let status = alice.status().await;
    assert_eq!((status.build.build.as_str(), status.holders[0].build.as_str()), (build.as_str(), build.as_str()));
    let holder = status.holders[0].pid.unwrap();
    assert!(runs_from(holder, &copy));
    alice.end("after").await;
    assert!(platform::exits_within(holder, WAIT));

    // Now a missing copy can't be made from the binary: it says so.
    std::fs::remove_file(&copy).unwrap();
    alice
        .send(ClientMsg::Create {
            id: 0,
            name: Some("lost".into()),
            command: Some(vec!["/bin/cat".into()]),
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    match alice.reply().await {
        ServerMsg::Error { message: why, .. } => {
            assert!(why.contains("is missing") && why.contains("yori restart"), "{why}")
        }
        other => panic!("expected an error, got {other:?}"),
    }
}

/// Which `yori` to run never reaches a program: a daemon started with
/// `YORI_BIN` and `YORI_APP_YORI` (an app's, or a test's, pointing at another
/// build) passes neither to its terminals or its execs, nor does an exec that
/// asks for one.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_and_an_exec_never_get_which_yori_to_run_from_the_daemon() {
    let m = Machine::new();
    let bin = m.build(1);
    let named = bin.display().to_string();
    m.start_daemon_with(&bin, &[], &[("YORI_BIN", &named), ("YORI_APP_YORI", &named), ("YORI_TEST_SEEN", "yes")]);
    let says = "echo \"bin=${YORI_BIN-none} app=${YORI_APP_YORI-none} seen=${YORI_TEST_SEEN-none}\"-end";
    let mut alice = m.connect().await;
    alice.create("env", vec!["/bin/sh".into(), "-c".into(), format!("{says}; exec cat")]).await;
    alice.attach("env").await;
    alice.until_screen_shows("-end").await;
    // What the daemon was started with otherwise still reaches it.
    assert!(alice.screen.text().contains("bin=none app=none seen=yes-end"), "{}", alice.screen.text());

    let (ok, out, err) = m.yori(&bin, &["exec", "--env", &format!("YORI_BIN={named}"), "--", "sh", "-c", says]);
    assert!(ok, "{err}");
    assert_eq!(out.trim(), "bin=none app=none seen=yes-end", "{err}");
    alice.end("env").await;
}

/// Only a daemon a test started takes the short timers (testing.md,
/// "Settings for tests"): one a person started with the switch in its
/// environment passes none on to its holders, nor so to their programs.
#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_a_person_started_passes_no_timers_switch_to_its_holders() {
    let m = Machine::new();
    let bin = m.build(1);
    m.place_copy_of(&bin);
    let mut person = m.cmd(&bin);
    person.env_remove(yori_daemon::TEST_STARTED_VAR).env_remove(yori_daemon::ANY_PORT_VAR).arg("daemon");
    m.start_daemon_command(person);
    let says = "echo \"timers=${YORI_TEST_TIMERS-none}\"-end";
    let mut alice = m.connect().await;
    alice.create("env", vec!["/bin/sh".into(), "-c".into(), format!("{says}; exec cat")]).await;
    alice.attach("env").await;
    alice.until_screen_shows("-end").await;
    assert!(alice.screen.text().contains("timers=none-end"), "{}", alice.screen.text());
    alice.end("env").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_terminal_has_its_own_token_and_the_daemon_and_holders_carry_none() {
    let m = Machine::new();
    m.start_daemon(&m.build(1));
    let mut tokens = Vec::new();
    let mut cleanup = Vec::new();
    for name in ["one", "two"] {
        let mut alice = m.connect().await;
        alice.create(name, escaping_program()).await;
        alice.attach(name).await;
        alice.until_screen_shows("-end").await;
        let (escaped, swept) = escaped_and_cleanup(&alice.screen.text());
        tokens.push((swept.0.clone(), escaped));
        cleanup.push(swept);
    }
    let ((one, one_pid), (two, two_pid)) = (&tokens[0], &tokens[1]);
    assert_ne!(one, two);
    let (with_one, with_two) = (sweep::carrying(one, &[]), sweep::carrying(two, &[]));
    assert!(with_one.contains(one_pid) && !with_one.contains(two_pid), "{with_one:?}");
    assert!(with_two.contains(two_pid) && !with_two.contains(one_pid), "{with_two:?}");
    let status = m.connect().await.status().await;
    let holder = status.holders[0].pid.unwrap();
    for pid in [status.pid, holder] {
        assert!(!with_one.contains(&pid) && !with_two.contains(&pid));
        if cfg!(target_os = "linux") {
            let env = match std::fs::read(format!("/proc/{pid}/environ")) {
                Ok(env) => env,
                // The daemon isn't dumpable (it holds the key): its
                // environment is root's, unreadable here.
                Err(e) if pid == status.pid && e.kind() == std::io::ErrorKind::PermissionDenied => continue,
                Err(e) => panic!("reading {pid}'s environment: {e}"),
            };
            assert!(!String::from_utf8_lossy(&env).contains(sweep::TOKEN_VAR), "{pid} carries a token");
        }
    }

    // Ending one ends what it started, and nothing of the other.
    let mut bob = m.connect().await;
    // Ended, an orphan has still to be reaped by whoever adopted it.
    bob.end("one").await;
    assert!(platform::exits_within(*one_pid, WAIT));
    assert!(!platform::exits_within(*two_pid, Duration::ZERO), "the other terminal's process runs on");
    bob.end("two").await;
    assert!(platform::exits_within(*two_pid, WAIT));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_terminal_started_ends_even_if_its_holder_died_while_no_daemon_ran() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let mut alice = m.connect().await;
    alice.create("work", escaping_program()).await;
    alice.attach("work").await;
    alice.until_screen_shows("-end").await;
    let (escaped, _cleanup) = escaped_and_cleanup(&alice.screen.text());
    let holder = alice.status().await.holders[0].pid.unwrap();

    // The daemon crashes; then the holder dies while no daemon runs.
    for child in m.children.lock().unwrap().iter_mut() {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    // SAFETY: kill has no memory effects; the holder is this test's.
    unsafe { libc::kill(holder as i32, libc::SIGKILL) };
    assert!(platform::exits_within(holder, WAIT));
    assert!(!platform::exits_within(escaped, Duration::ZERO), "nothing has ended it yet");

    // The next daemon finds the terminal's record (and its token) and the
    // holder gone: it ends what the terminal had started.
    m.start_daemon(&bin);
    assert!(platform::exits_within(escaped, WAIT), "ended by the next daemon");
    let status = m.connect().await.status().await;
    assert!(status.terminals.is_empty(), "{status:?}");
}

// Sessions at the command line (as the owner changed it on
// 2026-11-04): terminals addressed as `<session>/<terminal>` or by id, and
// refusals instead of picking one.

impl Machine {
    /// `bin <args>` against this machine's daemon: whether it succeeded,
    /// and what it printed to stdout and stderr.
    fn yori(&self, bin: &Path, args: &[&str]) -> (bool, String, String) {
        let out = self.cmd(bin).args(args).output().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (out.status.success(), text(&out.stdout), text(&out.stderr))
    }
}

impl Client {
    /// Another terminal running `argv` in `session`, called `name`: its address.
    async fn start(&mut self, session: &str, name: Option<&str>, argv: Vec<String>) -> String {
        let (session, name) = (session.to_string(), name.map(str::to_string));
        self.send(ClientMsg::Start {
            id: 0,
            session,
            name,
            command: Some(argv),
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
        match self.reply().await {
            ServerMsg::Created { terminal, .. } => terminal,
            other => panic!("expected Created, got {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_command_line_addresses_terminals_and_refuses_to_pick_one() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let mut alice = m.connect().await;
    let cat = || vec!["cat".to_string()];
    alice.create("pair", cat()).await;
    assert_eq!(alice.start("pair", Some("tests"), cat()).await, "pair/tests");
    assert_eq!(alice.start("pair", None, cat()).await, "pair/3");

    // `yori ls`: the session, then each of its terminals under it, each
    // with what runs in it (read as it starts) and its id last.
    let mut ls = String::new();
    let read = eventually(WAIT, async || {
        holds({
            let (ok, out, _) = m.yori(&bin, &["ls"]);
            ls = out;
            ok && ls.lines().filter(|l| l.contains("\tcat\t#")).count() == 3
        })
    })
    .await
    .is_ok();
    assert!(read, "{ls}");
    let lines: Vec<&str> = ls.lines().collect();
    assert!(lines[0].starts_with("pair\t3 terminals\t"), "{ls}");
    assert!(lines[1].starts_with("  pair/1\tcat\t80x24\tnobody attached\tcat\t#"), "{ls}");
    assert!(lines[2].starts_with("  pair/tests\tcat\t") && lines[3].starts_with("  pair/3\tcat\t"), "{ls}");
    let id = |line: &str| line.rsplit('\t').next().unwrap().to_string();
    let (session_id, tests_id) = (id(lines[0]), id(lines[2]));
    assert!(yori_proto::parse_id(&session_id).is_some() && yori_proto::parse_id(&tests_id).is_some(), "{ls}");

    // The session alone names none of three: refused, listing them.
    let (ok, _, err) = m.yori(&bin, &["attach", "pair"]);
    assert!(!ok);
    assert!(err.contains("session pair has 3 terminals, so say which one: pair/1, pair/tests, pair/3"), "{err}");
    let (ok, _, err) = m.yori(&bin, &["kill", "pair"]);
    assert!(!ok && err.contains("has 3 terminals") && err.contains("`yori kill pair --all`"), "{err}");
    let (ok, _, err) = m.yori(&bin, &["attach", "pair/9"]);
    assert!(!ok && err.contains("no terminal \"pair/9\""), "{err}");
    let (ok, _, err) = m.yori(&bin, &["attach", "nosuch/1"]);
    assert!(!ok && err.contains("no session called \"nosuch\""), "{err}");
    let (ok, _, err) = m.yori(&bin, &["attach", "#0123456789abcdef"]);
    assert!(!ok && err.contains("no terminal or session \"#0123456789abcdef\""), "{err}");
    let (ok, _, err) = m.yori(&bin, &["new", "--in", "nosuch"]);
    assert!(!ok && err.contains("no session called \"nosuch\""), "{err}");
    let (ok, _, err) = m.yori(&bin, &["new", "--in", "pair", "4"]);
    assert!(!ok && err.contains("can't be a number"), "{err}");
    let (ok, _, err) = m.yori(&bin, &["rename", "pair", "work"]);
    assert!(!ok && err.contains("unrecognized subcommand"), "there is no renaming: {err}");
    let (_, ls_after, _) = m.yori(&bin, &["ls"]);
    assert_eq!(ls_after, ls, "nothing changed");

    // One by its id; another by its session's id and its number.
    let (ok, out, err) = m.yori(&bin, &["kill", &tests_id]);
    assert!(ok && out == format!("ended {tests_id}\n"), "{out}{err}");
    let by_session = format!("{session_id}/3");
    let (ok, out, err) = m.yori(&bin, &["kill", &by_session]);
    assert!(ok && out == format!("ended {by_session}\n"), "{out}{err}");

    // Ended, they stay listed as exited until removed: one
    // that ended isn't ended again, and one still running isn't removed.
    let (_, ls, _) = m.yori(&bin, &["ls"]);
    assert!(ls.contains("  pair/tests\tcat\t80x24\tnobody attached, exited with code"), "{ls}");
    assert!(ls.lines().any(|l| l.starts_with("  pair/tests\t") && l.ends_with(&format!("\t-\t{tests_id}"))), "{ls}");
    let (ok, _, err) = m.yori(&bin, &["kill", &tests_id]);
    assert!(!ok && err.contains("has already ended"), "{err}");
    let (ok, _, err) = m.yori(&bin, &["rm", "pair/1"]);
    assert!(!ok && err.contains("pair/1 is still running"), "{err}");
    let (ok, _, err) = m.yori(&bin, &["keep", "pair/3"]);
    assert!(!ok && err.contains("has ended"), "{err}");
    // A running one is kept, and no longer.
    let (ok, out, err) = m.yori(&bin, &["keep", "pair/1"]);
    assert!(ok && out.starts_with("pair/1 is kept"), "{out}{err}");
    let (_, ls, _) = m.yori(&bin, &["ls"]);
    assert!(ls.contains("  pair/1\tcat\t80x24\tnobody attached, kept\tcat\t#"), "{ls}");
    let (ok, out, err) = m.yori(&bin, &["keep", "--off", "pair/1"]);
    assert!(ok && out == "pair/1 is no longer kept\n", "{out}{err}");

    // All the running ones, saying how many.
    alice.start("pair", None, cat()).await;
    let (ok, out, err) = m.yori(&bin, &["kill", "pair", "--all"]);
    assert!(ok && out == "ended 2 terminals in pair\n", "{out}{err}");
    for t in ["pair/1", "pair/tests", "pair/3", "pair/4"] {
        let (ok, out, err) = m.yori(&bin, &["rm", t]);
        assert!(ok && out == format!("removed {t}\n"), "{out}{err}");
    }
    let (_, ls, _) = m.yori(&bin, &["ls"]);
    assert_eq!(ls, "no sessions; start one with `yori new`\n");
}

/// A kept terminal whose holder dies while the daemon runs is listed `lost
/// (kept)` (not running, read-only), and comes back as a fresh login shell
/// in its folder, as itself, when the daemon next starts.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_terminal_lost_while_the_daemon_runs_comes_back_when_it_next_starts() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let mut alice = m.connect().await;
    let folder = m.home.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    // Resolved, as the shell's $PWD is (the Mac's /tmp is a link).
    let folder = std::fs::canonicalize(&folder).unwrap();
    let cwd = Some(folder.display().to_string());
    alice
        .send(ClientMsg::Create {
            id: 0,
            name: None,
            command: Some(m.shell()),
            cwd,
            cols: 80,
            rows: 24,
            keep: Some(true),
            conversation: None,
        })
        .await;
    assert_eq!(alice.reply().await, ServerMsg::Created { id: 0, terminal: "work/1".into() });
    alice.attach("work").await;
    alice.types("echo first-$((1+1)) pid-$$\r").await;
    alice.until_screen_shows("first-2 pid-").await;
    let before = number_after(&alice.screen.text(), "first-2 pid-");
    let holder = m.connect().await.status().await.holders[0].pid.unwrap();
    // SAFETY: kill has no memory effects; the holder is this test's.
    unsafe { libc::kill(holder as i32, libc::SIGKILL) };
    while !alice.lost {
        alice.next().await.expect("the daemon stays up");
    }
    let socket = m.home.join("holders").join(format!("{holder}.sock"));
    assert!(!socket.exists() && !socket.with_extension("major").exists(), "the dead holder's files are removed");
    let mut carol = m.connect().await;
    let status = carol.status().await;
    assert_eq!(status.lost, ["work/1"]);
    assert!(status.terminals.is_empty(), "nothing runs while the daemon does: {status:?}");
    let listed = carol.listed().await;
    assert_eq!(listed, [("work/1".to_string(), TerminalState::LostKept, true)], "listed, lost (kept)");
    let refused = carol.refused(ClientMsg::Kill { id: 0, terminal: "work/1".into() }).await;
    assert!(refused.contains("has already ended"), "{refused}");

    // The daemon starts again (after a crash, say): it comes back.
    for child in m.children.lock().unwrap().iter_mut() {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    alice.until_hung_up().await;
    m.start_daemon(&bin);
    let mut bob = m.connect().await;
    bob.attach("work").await;
    bob.types("echo back-$((2+3)) pid-$$ shell-$0 in-$PWD\r").await;
    bob.until_screen_shows(&format!("shell--sh in-{}", folder.display())).await;
    let after = number_after(&bob.screen.text(), "back-5 pid-");
    assert_ne!(after, before, "a fresh shell, not the old program");
    bob.end("work").await;
}

/// `lost (kept)` terminals are removed, or no longer kept,
/// like exited ones: either way they leave the list and never come back.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_kept_terminal_removed_or_no_longer_kept_never_comes_back() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let mut alice = m.connect().await;
    for name in ["gone", "unkept", "back"] {
        let folder = m.home.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let cwd = Some(folder.display().to_string());
        let create = ClientMsg::Create {
            id: 0,
            name: None,
            command: Some(m.shell()),
            cwd,
            cols: 80,
            rows: 24,
            keep: Some(true),
            conversation: None,
        };
        alice.send(create).await;
        assert_eq!(alice.reply().await, ServerMsg::Created { id: 0, terminal: format!("{name}/1") });
    }
    let holder = alice.status().await.holders[0].pid.unwrap();
    // SAFETY: kill has no memory effects; the holder is this test's.
    unsafe { libc::kill(holder as i32, libc::SIGKILL) };
    let lost = eventually(WAIT, async || {
        let listed = alice.listed().await;
        if listed.iter().filter(|(_, s, _)| *s == TerminalState::LostKept).count() >= 3 { Ok(()) } else { Err(listed) }
    });
    lost.await.unwrap_or_else(|listed| panic!("not all lost and kept: {listed:?}"));
    alice.send(ClientMsg::Remove { id: 0, terminal: "gone/1".into() }).await;
    assert!(matches!(alice.answer().await, ServerMsg::Done { .. }));
    alice.send(ClientMsg::Keep { id: 0, terminal: "unkept/1".into(), keep: false }).await;
    assert!(matches!(alice.answer().await, ServerMsg::Done { .. }));
    let listed = alice.listed().await;
    assert_eq!(listed, [("back/1".to_string(), TerminalState::LostKept, true)]);

    // The daemon starts again: only the one still kept comes back.
    for child in m.children.lock().unwrap().iter_mut() {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    alice.until_hung_up().await;
    m.start_daemon(&bin);
    let mut bob = m.connect().await;
    let running = eventually(Duration::from_secs(10), async || {
        let back = bob.listed().await;
        if back.iter().any(|(_, s, _)| *s == TerminalState::Running) { Ok(back) } else { Err(back) }
    });
    let back = running.await.unwrap_or_else(|back| back);
    assert_eq!(back, [("back/1".to_string(), TerminalState::Running, true)]);
    bob.end("back").await;
}

/// Keep with exec, files and put: after a simulated reboot
/// (the daemon and every holder killed), a kept terminal comes back as a
/// fresh shell, and `yori exec`, `yori file write` and `yori put` all work
/// with it there: the put lands in the folder of the terminal that came
/// back, and its shell reads it. An exited terminal, listed again after
/// the reboot, refuses a put. Every file is in the scratch home.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_terminal_back_after_a_reboot_takes_exec_file_and_put_and_an_exited_one_refuses_put() {
    let m = Machine::new();
    let bin = m.build(1);
    m.start_daemon(&bin);
    let mut alice = m.connect().await;
    let folder = m.home.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    // Resolved, as the shell's $PWD is (the Mac's /tmp is a link).
    let folder = std::fs::canonicalize(&folder).unwrap();
    let cwd = Some(folder.display().to_string());
    alice
        .send(ClientMsg::Create {
            id: 0,
            name: None,
            command: Some(m.shell()),
            cwd,
            cols: 80,
            rows: 24,
            keep: Some(true),
            conversation: None,
        })
        .await;
    assert_eq!(alice.reply().await, ServerMsg::Created { id: 0, terminal: "work/1".into() });
    alice.create("gone", vec!["cat".into()]).await;
    alice.end("gone").await;
    let listed = |sessions: &[yori_proto::SessionInfo], name: &str| -> yori_proto::TerminalInfo {
        sessions.iter().find(|s| s.name == name).and_then(|s| s.terminals.first()).cloned().expect(name)
    };
    alice.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
    let ServerMsg::Snapshot { sessions, .. } = alice.reply().await else { panic!("no snapshot") };
    let work_id = listed(&sessions, "work").id;
    // Written down before the reboot, as the daemon does in the background.
    assert!(
        eventually(WAIT, async || holds({
            yori_daemon::state::load_sessions(&m.home).ok().and_then(yori_daemon::state::Loaded::value).is_some_and(
                |f| {
                    f.sessions.iter().flat_map(|s| &s.terminals).any(|t| t.id == work_id && t.keep)
                        && f.sessions.iter().flat_map(|s| &s.terminals).any(|t| t.ended.is_some())
                },
            )
        }))
        .await
        .is_ok(),
        "the sessions file never said work/1 is kept and gone/1 exited"
    );

    // A simulated reboot: the daemon and every holder of this home killed,
    // so no program ends by itself; then the daemon starts afresh.
    let holders = m.holders();
    assert!(!holders.is_empty(), "work/1 runs in a holder");
    for child in m.children.lock().unwrap().iter_mut() {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    for &pid in &holders {
        // SAFETY: kill has no memory effects; these are this home's holders.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }
    assert!(eventually(WAIT, async || holds(m.holders().is_empty())).await.is_ok(), "the holders outlived SIGKILL");
    alice.until_hung_up().await;
    m.start_daemon(&bin);

    // It came back, as itself, as a fresh shell in its folder.
    let mut bob = m.connect().await;
    bob.attach("work/1").await;
    bob.types("echo back-$((2+3)) in-$PWD\r").await;
    bob.until_screen_shows(&format!("back-5 in-{}", folder.display())).await;
    bob.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
    let ServerMsg::Snapshot { sessions, .. } = bob.reply().await else { panic!("no snapshot") };
    let (work, gone) = (listed(&sessions, "work"), listed(&sessions, "gone"));
    assert!(work.id == work_id && work.keep, "{work:?}");
    assert!(matches!(gone.state, yori_proto::TerminalState::Exited { .. }), "listed again, exited: {gone:?}");

    // Exec and file write work with the new daemon.
    let (ok, out, err) = m.yori(&bin, &["exec", "--cwd", &folder.display().to_string(), "--", "sh", "-c", "pwd"]);
    assert!(ok && out.trim_end().ends_with("/work"), "{out}{err}");
    let source = m.home.join("source.txt");
    std::fs::write(&source, b"written-after-reboot\n").unwrap();
    let notes = folder.join("notes.md");
    let (from, to) = (source.display().to_string(), notes.display().to_string());
    let (ok, out, err) = m.yori(&bin, &["file", "write", &to, "--from", &from]);
    assert!(ok, "{out}{err}");
    assert_eq!(std::fs::read(&notes).unwrap(), b"written-after-reboot\n");
    bob.types(&format!("cat {to}\r")).await;
    bob.until_screen_shows("written-after-reboot").await;

    // A put lands in the folder of the terminal that came back (in the
    // scratch home: `YORI_PUT_BASE`), and its shell reads it there.
    let shot = m.home.join("shot.txt");
    std::fs::write(&shot, b"put-after-reboot\n").unwrap();
    let (ok, out, err) = m.yori(&bin, &["put", &shot.display().to_string(), "--to", "work/1"]);
    assert!(ok, "{out}{err}");
    // SAFETY: geteuid has no memory effects.
    let uid = unsafe { libc::geteuid() };
    let expected = m.home.join(format!("yori-{uid}/put/{work_id:016x}/shot.txt"));
    assert_eq!(Path::new(out.trim_end()), expected, "{err}");
    bob.types(&format!("cat {}\r", expected.display())).await;
    bob.until_screen_shows("put-after-reboot").await;

    // The exited terminal takes no file, and nothing is made for it.
    let (ok, _, err) = m.yori(&bin, &["put", &shot.display().to_string(), "--to", "gone/1"]);
    assert!(!ok && err.contains("gone/1 has ended: files are put only to a running terminal"), "{err}");
    assert!(!m.home.join(format!("yori-{uid}/put/{:016x}", gone.id)).exists(), "a folder was made for gone/1");

    bob.end("work").await;
    let (ok, out, err) = m.yori(&bin, &["rm", "work/1"]);
    assert!(ok, "{out}{err}");
    let (ok, out, err) = m.yori(&bin, &["rm", "gone/1"]);
    assert!(ok, "{out}{err}");
    assert!(
        eventually(WAIT, async || holds(!expected.exists())).await.is_ok(),
        "work/1's put folder outlived its removal"
    );
}

// Restarting in place: a daemon its
// service manager started (`yori daemon --service`) replaces itself with
// the new build in the same process, so the manager keeps tracking it. It
// copies the new build from the binary it was started from, as a server's
// unit runs `~/.local/bin/yori`, so each test installs there.

/// What a daemon a test holds says once it holds before it says it
/// listens ([`Machine::start_daemon_held`]).
pub(crate) const HELD_BEFORE_LISTENING: &str = "held before it says it listens";

/// What a daemon a test holds says once it holds before it restarts in
/// place.
pub(crate) const HELD_BEFORE_RESTARTING: &str = "held before it restarts in place";

/// Send SIGINT, as `yori stop` does, to `pid`, a daemon this test started.
pub(crate) fn interrupt(pid: u32) {
    // SAFETY: a signal to a daemon this test started and hasn't waited for.
    let sent = unsafe { libc::kill(pid as libc::pid_t, libc::SIGINT) };
    assert_eq!(sent, 0, "{}", std::io::Error::last_os_error());
}

/// The lines the daemons of `m` wrote that contain `what`.
fn said_with(m: &Machine, what: &str) -> Vec<String> {
    m.said.lock().unwrap().iter().filter(|l| l.contains(what)).cloned().collect()
}

impl Machine {
    /// Where its service daemon is installed, as `~/.local/bin/yori` is.
    fn installed(&self) -> PathBuf {
        self.bins.join("bin").join("yori")
    }

    /// Start a daemon of build `n` from [`Machine::installed`], as its
    /// service manager would (`--service`): its pid.
    fn start_service_daemon(&self, n: u32) -> u32 {
        let installed = self.build_at(&self.installed(), n);
        self.start_daemon_with(&installed, &["--service"], &[]);
        self.children.lock().unwrap()[0].id()
    }

    /// Install build `n` over [`Machine::installed`] (renamed into place,
    /// as `yori connect` and `just install` do): its path. With `copy`, its
    /// build's copy is put in the home too, so the daemon copies nothing.
    fn install(&self, n: u32, copy: bool) -> PathBuf {
        let at = self.installed();
        let next = self.build_at(&at.with_extension(format!("next-{n}")), n);
        if copy {
            self.place_copy_of(&next);
        }
        std::fs::rename(&next, &at).unwrap();
        at
    }

    /// Put a copy of `bin`'s build in the home that checks out (its bytes
    /// are that build, so a daemon keeps it and copies nothing) but can't
    /// be run, so a daemon's exec of it fails. It is a file of its own,
    /// not a link to the shared build, which stays runnable. It is
    /// unrunnable before the daemon is asked to restart in place: once
    /// it has answered, a daemon execs within `in_place_wait` whatever the
    /// asker does, and a test can't count on being quicker.
    fn place_unrunnable_copy_of(&self, bin: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        let copy = self.copy_of(&build_id(bin));
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::set_permissions(copy.parent().unwrap(), std::fs::Permissions::from_mode(0o700)).unwrap();
        write_binary(&copy, &std::fs::read(bin).unwrap());
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn restarting_in_place_keeps_the_pid_every_terminal_and_its_exact_screen_and_no_key() {
    let m = Machine::new();
    let pid = m.start_service_daemon(1);
    let old = build_id(&m.installed());
    let mut alice = m.connect().await;
    alice.create("work", m.shell()).await;
    alice.attach("work").await;
    alice.types("seq 1 40; echo before-$((40+2)) pid-$$; echo done-$((1+1))\r").await;
    alice.until_screen_shows("done-2\n$").await;
    let shell = number_after(&alice.screen.text(), "before-42 pid-");
    let screen = alice.screen.text();
    let old_holder = alice.status().await.holders[0].pid.unwrap();

    let installed = m.install(2, true);
    let new = build_id(&installed);
    let out = m.cmd(&installed).arg("restart").output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
    let handing = format!("handing 1 terminal over to {V} (build {new}) in place");
    let expected =
        format!("restarted onto {V} (build {new}) in place (pid {pid}); 1 terminal kept; 1 old holder draining");
    let lines: Vec<&str> = said.trim().lines().collect();
    assert_eq!(lines, [handing.as_str(), expected.as_str()], "{said}");
    alice.until_hung_up().await;

    // The same process: this test's own child, still running, as the new build.
    assert!(m.children.lock().unwrap()[0].try_wait().unwrap().is_none(), "the daemon exited");
    let mut bob = m.connect().await;
    let status = bob.status().await;
    assert_eq!((status.pid, status.build.build.as_str()), (pid, new.as_str()));
    let line = platform::command_line(pid).unwrap();
    assert!(line.contains(" daemon --service ") && line.contains(&format!("--installed {}", installed.display())));
    bob.attach("work").await;
    assert!(!bob.approximate, "a restart in place restores the screen exactly");
    assert_eq!(bob.screen.text(), screen);
    bob.types("echo after-$((5*5)) pid-$$\r").await;
    bob.until_screen_shows(&format!("after-25 pid-{shell}")).await;

    // Across the exec it kept this home's lock and its socket, and nothing
    // else: never the device key.
    // Its stderr is read on another thread: the line may come a moment
    // after the socket's answer.
    assert!(
        eventually(WAIT, async || holds(!said_with(&m, "restarted in place").is_empty())).await.is_ok(),
        "{:?}",
        m.said.lock().unwrap()
    );
    let kept = said_with(&m, "restarted in place");
    assert_eq!(kept.len(), 1, "{:?}", m.said.lock().unwrap());
    let kept = &kept[0];
    assert!(kept.contains("daemon.lock") && kept.contains("daemon.sock"), "{kept}");
    assert!(!kept.contains("device.key"), "{kept}");
    assert!(said_with(&m, "left open").is_empty(), "{:?}", m.said.lock().unwrap());
    // Holders as after any restart: the old one drains, new terminals go
    // to the new build's, which runs from its copy.
    bob.create("fresh", vec!["/bin/cat".into()]).await;
    let status = bob.status().await;
    let current: Vec<_> = status.holders.iter().filter(|h| h.current).map(|h| h.build.as_str()).collect();
    assert_eq!(current, [new.as_str()]);
    let new_holder = status.holders.iter().find(|h| h.current).unwrap().pid.unwrap();
    assert!(runs_from(new_holder, &m.copy_of(&new)), "{:?}", platform::command_line(new_holder));

    // Nor in the environment it passes on (a holder's, a program's).
    bob.create("env", vec!["/usr/bin/env".into()]).await;
    bob.attach("env").await;
    bob.until_screen_shows("YORI_HOME=").await;
    let key = std::fs::read_to_string(m.home.join("device.key")).unwrap();
    let body: String = key.lines().filter(|l| !l.starts_with("-----")).collect();
    let env = bob.screen.text();
    assert!(!body.is_empty() && !env.contains(&body[..16]) && !env.contains("in-place"), "{env}");

    // The old holder drains and is reaped: the daemon restarted in place
    // is its parent, so it would be left a zombie otherwise.
    bob.end("work").await;
    assert!(platform::exits_within(old_holder, WAIT), "the old holder exits once drained, and is reaped");
    let old_copy = m.home.join("builds").join(&old);
    assert!(eventually(WAIT, async || holds(!old_copy.exists())).await.is_ok(), "the drained build's copy is removed");
    assert!(m.copy_of(&new).exists(), "the running daemon's build's copy is kept");

    // And again: a daemon restarted in place restarts in place, copying
    // from the binary it was first started from.
    let installed = m.install(3, true);
    let out = m.cmd(&installed).arg("restart").output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains(&format!("in place (pid {pid})")), "{said}");
    bob.until_hung_up().await;
    let mut carol = m.connect().await;
    let status = carol.status().await;
    assert_eq!((status.pid, status.build.build), (pid, build_id(&installed)));
    carol.end("fresh").await;
}

/// Restart `m`'s service daemon `pid` in place onto build `n`, as `yori
/// restart` run with that build installed does.
fn restart_in_place(m: &Machine, n: u32, pid: u32) {
    let installed = m.install(n, true);
    let out = m.cmd(&installed).arg("restart").output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains(&format!("in place (pid {pid})")), "{said}");
}

/// Wait until `pid` has no zombie child: one only on its way to being
/// waited for is gone at once, one nobody waits for stays.
async fn no_zombie_child_of(pid: u32) {
    let none = eventually(WAIT, async || match platform::zombie_children(pid) {
        zombies if zombies.is_empty() => Ok(()),
        zombies => Err(zombies),
    });
    if let Err(zombies) = none.await {
        panic!("the daemon {pid} left zombie children: {zombies:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_restarted_in_place_reaps_the_holders_every_image_before_it_started() {
    let m = Machine::new();
    let pid = m.start_service_daemon(1);
    m.connect().await.create("first", vec!["/bin/cat".into()]).await;
    restart_in_place(&m, 2, pid);
    let mut alice = m.connect().await;
    alice.create("second", vec!["/bin/cat".into()]).await;
    let holders: Vec<u32> = alice.status().await.holders.iter().filter_map(|h| h.pid).collect();
    assert_eq!(holders.len(), 2, "one holder of each build");
    drop(alice);

    // The third image is the parent of both: the first image's holder and
    // the second's, started before the exec that made it.
    restart_in_place(&m, 3, pid);
    let mut bob = m.connect().await;
    bob.end("first").await;
    bob.end("second").await;
    for holder in holders {
        assert!(platform::exits_within(holder, WAIT), "the holder {holder} exits once drained, and is reaped");
    }
    no_zombie_child_of(pid).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_that_restarts_the_daemon_in_place_is_reaped_by_the_image_it_restarted_onto() {
    use std::os::unix::fs::PermissionsExt as _;
    let m = Machine::new();
    let pid = m.start_service_daemon(1);
    // `yori update` ends by putting the release's build in place and
    // running its `yori restart`, then exits, a child of the image it
    // restarted onto. This stand-in does just that, without fetching a
    // release; the daemon runs it as its updater, from where its own
    // binary is installed.
    let installed = m.installed();
    let next = m.build_at(&installed.with_extension("next-2"), 2);
    m.place_copy_of(&next);
    let restarted = m.root.join("restarted");
    let updater = installed.with_extension("updater");
    let script = format!(
        "#!/bin/sh\nmv '{next}' '{at}' && '{at}' restart > '{said}' 2>&1\n",
        next = next.display(),
        at = installed.display(),
        said = restarted.display()
    );
    std::fs::write(&updater, script).unwrap();
    std::fs::set_permissions(&updater, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&updater, &installed).unwrap();

    let mut alice = m.connect().await;
    alice.send(ClientMsg::Update { id: 0, version: None }).await;
    assert!(matches!(alice.answer().await, ServerMsg::Done { .. }));
    let updater = yori_daemon::update::read(&m.home).expect("the update is recorded").pid;
    let reaped = platform::exits_within(updater, WAIT);
    let said = std::fs::read_to_string(&restarted).unwrap_or_default();
    assert!(said.contains(&format!("in place (pid {pid})")), "the updater restarted the daemon in place: {said}");
    assert!(reaped, "the updater exits after the restart, and is reaped");
    let status = m.connect().await.status().await;
    assert_eq!((status.pid, status.build.build), (pid, build_id(&installed)));
    no_zombie_child_of(pid).await;
}

/// A SIGINT sent while a daemon's next image, restarted in place, holds
/// before it says it listens stops that image cleanly: the next image
/// blocks it as the first did (the mask crosses the exec), so it waits
/// pending until the image takes it and never takes the default action.
#[test]
fn a_sigint_before_the_next_image_listens_stops_a_daemon_restarted_in_place() {
    let m = Machine::new();
    let (pid, mut holds, restarting) = restarting_held(&m);
    m.until_said(HELD_BEFORE_RESTARTING, 1);
    writeln!(holds).unwrap();
    m.until_said(HELD_BEFORE_LISTENING, 2);
    interrupt(pid);
    drop(holds);
    stopped_cleanly(&m, restarting);
}

/// A SIGINT that comes once a daemon has stopped serving to restart in
/// place, before it execs, stops the next image before it ever serves:
/// the first image took it and hands it over in what the exec carries.
#[test]
fn a_sigint_as_a_daemon_restarts_in_place_stops_the_next_image() {
    let m = Machine::new();
    let (pid, holds, restarting) = restarting_held(&m);
    m.until_said(HELD_BEFORE_RESTARTING, 1);
    interrupt(pid);
    // Every hold goes: the first image execs, and the next stops.
    drop(holds);
    stopped_cleanly(&m, restarting);
    // Only the first image said it listens.
    assert_eq!(said_with(&m, "daemon listening on").len(), 1, "{:?}", m.said.lock().unwrap());
}

/// A service daemon of build 1, started from [`Machine::installed`] and
/// held where a test may hold it, let go on to serve, then asked to
/// restart in place onto build 2 by `yori restart`, left running: its
/// pid, its stdin (a line lets the next hold go) and the restart.
fn restarting_held(m: &Machine) -> (u32, std::process::ChildStdin, Child) {
    let first = m.build_at(&m.installed(), 1);
    let mut holds = m.start_daemon_held(&first, &["--service"]);
    let pid = m.children.lock().unwrap()[0].id();
    writeln!(holds).unwrap();
    m.until_said("daemon listening on", 1);
    let next = m.install(2, true);
    let restarting = m.cmd(&next).arg("restart").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    (pid, holds, restarting)
}

/// `m`'s first daemon exited 0 by itself, its socket removed and its lock
/// free; `restarting`, the `yori restart` that asked it to restart in
/// place, is ended.
fn stopped_cleanly(m: &Machine, mut restarting: Child) {
    let ended = m.ended(0);
    let _ = restarting.kill();
    let _ = restarting.wait();
    assert_eq!(ended.code(), Some(0), "{ended:?}: {:?}", m.said.lock().unwrap());
    assert!(!m.home.join("daemon.sock").exists(), "its socket stayed");
    assert_eq!(yori_daemon::lock::holder(&m.home), None, "its lock is held");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_in_place_whose_exec_fails_carries_on_in_the_old_image_unsealed() {
    let m = Machine::new();
    let pid = m.start_service_daemon(1);
    let old = build_id(&m.installed());
    let mut alice = m.connect().await;
    alice.create("work", m.shell()).await;
    alice.attach("work").await;
    alice.types("echo before-$((40+2)) pid-$$\r").await;
    alice.until_screen_shows("before-42 pid-").await;
    let shell = number_after(&alice.screen.text(), "before-42 pid-");
    let mut carol = m.connect().await;
    carol.send(ClientMsg::Subscribe { id: 0, session: None, after: None }).await;
    let ServerMsg::Snapshot { epoch, .. } = carol.reply().await else { panic!("no snapshot") };

    // The new build's copy is there and unrunnable before the daemon is
    // asked: it keeps that copy, and its exec of it fails.
    let installed = m.install(2, false);
    let new = build_id(&installed);
    m.place_unrunnable_copy_of(&installed);
    let mut asking = m.connect_in_major_one().await;
    assert_eq!(asking.hand_over_in_place_to(&installed).await, ServerMsg::HandingOverInPlace { id: 1, terminals: 1 });
    // It handed over, its screens saved in `restart.state`: it says so,
    // as that file goes again once it carries on (perhaps already: it
    // execs within `in_place_wait` of its answer).
    let successor = yori_daemon::version::build_of(&installed).unwrap();
    let handed = format!("handed 1 terminal(s) over to {successor} in place");
    assert!(
        eventually(WAIT, async || holds(!said_with(&m, &handed).is_empty())).await.is_ok(),
        "{:?}",
        m.said.lock().unwrap()
    );
    drop(asking);

    // The old image carries on, the same process and build, unsealed.
    let mut bob = m.connect().await;
    let status = bob.status().await;
    assert_eq!((status.pid, status.build.build.as_str()), (pid, old.as_str()));
    assert!(
        eventually(WAIT, async || holds(!said_with(&m, "couldn't restart in place").is_empty())).await.is_ok(),
        "{:?}",
        m.said.lock().unwrap()
    );
    assert_eq!(said_with(&m, "couldn't restart in place").len(), 1, "{:?}", m.said.lock().unwrap());
    assert!(m.children.lock().unwrap()[0].try_wait().unwrap().is_none(), "the daemon exited");
    assert!(!m.home.join("state/restart.state").exists(), "its saved screens are no next daemon's");
    // Its subscribers missed the events since the seal: a fresh snapshot,
    // in a new epoch.
    loop {
        if let ServerMsg::Snapshot { epoch: now, .. } = carol.next().await.expect("the daemon hung up on a subscriber")
        {
            assert_ne!(now, epoch);
            break;
        }
    }
    // Its terminal carries on, its screen exact, once its holder is reached again.
    let reached = eventually(WAIT, async || {
        let s = m.connect().await.status().await;
        holds(s.holders.len() == 1 && s.holders[0].problem.is_none() && s.holders[0].terminals == 1)
    })
    .await
    .is_ok();
    assert!(reached, "the holder wasn't reached again");
    alice.types("echo after-$((5*5)) pid-$$\r").await;
    alice.until_screen_shows(&format!("after-25 pid-{shell}")).await;
    assert!(!alice.approximate);
    // New terminals start again, and the sessions are written again.
    bob.create("fresh", vec!["/bin/cat".into()]).await;
    let sessions = m.home.join("state/sessions.state");
    assert!(
        eventually(WAIT, async || holds(std::fs::read(&sessions).is_ok_and(|b| b.windows(5).any(|w| w == b"fresh"))))
            .await
            .is_ok()
    );

    // The unrunnable copy is no build's now, and pruned; asked again, the
    // daemon makes it again and restarts in place.
    let copy = m.copy_of(&new);
    assert!(eventually(WAIT, async || holds(!copy.exists())).await.is_ok(), "the unrunnable copy is pruned");
    let out = m.cmd(&installed).arg("restart").output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && said.contains("in place") && said.contains("2 terminals kept"), "{said}{err}");
    alice.until_hung_up().await;
    let mut dan = m.connect().await;
    let status = dan.status().await;
    assert_eq!((status.pid, status.build.build.as_str()), (pid, new.as_str()));
    dan.attach("work").await;
    dan.until_screen_shows("after-25").await;
    assert!(!dan.approximate);
    dan.end("work").await;
    dan.end("fresh").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_in_place_copies_only_the_binary_the_daemon_started_from() {
    let m = Machine::new();
    m.start_service_daemon(1);
    m.connect().await.create("work", vec!["/bin/cat".into()]).await;
    // A build elsewhere, named by its build: the daemon looks only at the
    // binary it was started from, which is still build 1.
    let elsewhere = m.build(2);
    let mut asking = m.connect_in_major_one().await;
    let successor = successor_at(&elsewhere);
    let why = asking.refused(ClientMsg::HandoverInPlace { id: 1, successor, force: false }).await;
    let (installed, one) = (m.installed(), build_id(&m.installed()));
    assert!(why.contains(&format!("{} (the binary this daemon starts from) is build {one}", installed.display())));
    assert!(why.contains("nothing changed"), "{why}");
    // `yori restart` from that other binary says so too, and changes nothing.
    let out = m.cmd(&elsewhere).arg("restart").output().unwrap();
    assert!(!out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    // Nothing was handed over: the daemon still serves, and starts terminals.
    drop(asking);
    let mut bob = m.connect().await;
    bob.create("fresh", vec!["/bin/cat".into()]).await;
    let status = bob.status().await;
    assert_eq!((status.terminals.len(), status.build.build), (2, one));
    bob.end("work").await;
    bob.end("fresh").await;
}

/// A restart in place checks its successor as a hand-over does, before
/// anything is copied: refused, with `--force` too, it changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_in_place_onto_a_successor_that_cant_take_over_is_refused_copying_nothing() {
    let m = Machine::new();
    m.start_service_daemon(1);
    m.connect().await.create("work", vec!["/bin/cat".into()]).await;
    let one = build_id(&m.installed());
    let installed = m.install(2, false);
    let mut asking = m.connect_in_major_one().await;
    let mut successor = successor_at(&installed);
    successor.holder_majors.retain(|&major| major != 1);
    let why = asking.refused(ClientMsg::HandoverInPlace { id: 1, successor, force: true }).await;
    assert!(why.contains("a holder of protocol major 1, which it doesn't speak, runs"), "{why}");
    assert!(!m.copy_of(&build_id(&installed)).exists(), "nothing was copied");
    drop(asking);
    // Nothing was handed over: the daemon still serves, and starts terminals.
    let mut bob = m.connect().await;
    bob.create("fresh", vec!["/bin/cat".into()]).await;
    let status = bob.status().await;
    assert_eq!((status.terminals.len(), status.build.build), (2, one));
    bob.end("work").await;
    bob.end("fresh").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_restarts_in_place_at_once_one_is_refused_and_the_other_restarts_in_place() {
    let m = Machine::new();
    let pid = m.start_service_daemon(1);
    m.connect().await.create("work", vec!["/bin/cat".into()]).await;
    // No copy in the home: whichever comes first claims the handover and
    // takes a while copying, and the other arrives meanwhile (the claim
    // comes before the copy, so either order is that).
    let installed = m.install(2, false);
    let new = build_id(&installed);
    let (mut a, mut b) = (m.connect_in_major_one().await, m.connect_in_major_one().await);
    let build = successor_at(&installed);
    a.send(ClientMsg::HandoverInPlace { id: 1, successor: build.clone(), force: false }).await;
    b.send(ClientMsg::HandoverInPlace { id: 1, successor: build, force: false }).await;
    let (ra, rb) = (a.reply().await, b.reply().await);
    let refused =
        |r: &ServerMsg| matches!(r, ServerMsg::Error { message, .. } if message.contains("already handing over"));
    let in_place = |r: &ServerMsg| *r == ServerMsg::HandingOverInPlace { id: 1, terminals: 1 };
    assert!((in_place(&ra) && refused(&rb)) || (in_place(&rb) && refused(&ra)), "{ra:?}\n{rb:?}");
    drop(a);
    drop(b);
    // The service daemon never exits: it is the same process, as the new build.
    let s = m.connect().await.status().await;
    assert!(m.children.lock().unwrap()[0].try_wait().unwrap().is_none(), "{:?}", m.said.lock().unwrap());
    assert_eq!((s.pid, s.build.build.as_str()), (pid, new.as_str()));
    let left: Vec<_> = std::fs::read_dir(m.home.join("builds")).unwrap().filter_map(|e| e.ok()).collect();
    let temps = left.iter().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).count();
    assert_eq!(temps, 0, "a copy's temp file is left");
    m.connect().await.end("work").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_in_place_whose_asker_never_hangs_up_still_restarts() {
    let m = Machine::new();
    let pid = m.start_service_daemon(1);
    m.connect().await.create("work", vec!["/bin/cat".into()]).await;
    let installed = m.install(2, true);
    let mut asking = m.connect_in_major_one().await;
    assert_eq!(asking.hand_over_in_place_to(&installed).await, ServerMsg::HandingOverInPlace { id: 1, terminals: 1 });
    // The asker stays connected: within the wait, the daemon execs anyway,
    // which ends the asker's connection, and whoever connected meanwhile
    // is answered by the new build.
    let started = Instant::now();
    let mut bob = m.connect().await;
    let status = bob.status().await;
    assert_eq!((status.pid, status.build.build), (pid, build_id(&installed)));
    assert!(started.elapsed() < yori_daemon::in_place_wait() + WAIT);
    asking.until_hung_up().await;
    assert!(
        eventually(WAIT, async || holds(!said_with(&m, "didn't hear its asker hang up").is_empty())).await.is_ok(),
        "{:?}",
        m.said.lock().unwrap()
    );
    assert_eq!(said_with(&m, "didn't hear its asker hang up").len(), 1, "{:?}", m.said.lock().unwrap());
    bob.end("work").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_asker_hanging_up_after_a_timed_exec_failed_never_stops_the_daemon() {
    let m = Machine::new();
    let pid = m.start_service_daemon(1);
    m.connect().await.create("work", vec!["/bin/cat".into()]).await;
    let old = build_id(&m.installed());
    let installed = m.install(2, false);
    m.place_unrunnable_copy_of(&installed);
    let mut asking = m.connect_in_major_one().await;
    assert_eq!(asking.hand_over_in_place_to(&installed).await, ServerMsg::HandingOverInPlace { id: 1, terminals: 1 });
    // The copy is unrunnable, and the asker stays connected past the wait:
    // the daemon tries the exec anyway, which fails, and it carries on.
    let mut bob = m.connect().await;
    let status = bob.status().await;
    assert_eq!((status.pid, status.build.build), (pid, old));
    assert!(
        eventually(WAIT, async || holds(!said_with(&m, "couldn't restart in place").is_empty())).await.is_ok(),
        "{:?}",
        m.said.lock().unwrap()
    );
    assert_eq!(said_with(&m, "couldn't restart in place").len(), 1, "{:?}", m.said.lock().unwrap());
    // Now the asker of that failed restart hangs up: nothing happens. (A
    // daemon that took it for the end of its handover would exit at once;
    // the daemon says it carries on once it has heard the hang-up.)
    drop(asking);
    let carrying_on = "the asker of a restart in place no longer under way hung up; carrying on";
    assert!(
        eventually(WAIT, async || holds(!said_with(&m, carrying_on).is_empty())).await.is_ok(),
        "{:?}",
        m.said.lock().unwrap()
    );
    assert!(m.children.lock().unwrap()[0].try_wait().unwrap().is_none(), "{:?}", m.said.lock().unwrap());
    let mut carol = m.connect().await;
    assert_eq!(carol.status().await.pid, pid);
    // Its terminal carries on once its holder is reached again; until then
    // ending it is refused (it can't be told), so the test waits for that.
    let reached = eventually(WAIT, async || {
        let s = m.connect().await.status().await;
        holds(s.holders.len() == 1 && s.holders[0].problem.is_none() && s.holders[0].terminals == 1)
    });
    assert!(reached.await.is_ok(), "the holder wasn't reached again");
    carol.end("work").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_daemon_whose_home_is_taken_exits_cleanly_saying_why() {
    let m = Machine::new();
    let first = m.build(1);
    m.start_daemon(&first);
    // Its service manager starts another (at login, after a failure): it
    // exits 0, so the manager doesn't start it again and again.
    let out = m.cmd(&first).args(["daemon", "--service"]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("a daemon is already running for this home") && said.contains("isn't needed"), "{said}");
    // Without `--service` it is still a failure.
    let out = m.cmd(&first).arg("daemon").output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("a daemon is already running for this home"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stale_daemon_lock_file_never_makes_a_service_daemon_exit() {
    let m = Machine::new();
    // A lock file a daemon left behind (it crashed), naming a pid that
    // runs (this test's) but holding no flock: the home isn't taken.
    std::fs::write(m.home.join("daemon.lock"), format!("{}\n", std::process::id())).unwrap();
    std::fs::write(m.home.join("daemon.sock"), b"").unwrap();
    let pid = m.start_service_daemon(1);
    assert!(said_with(&m, "isn't needed").is_empty(), "{:?}", m.said.lock().unwrap());
    let status = m.connect().await.status().await;
    assert_eq!(status.pid, pid);
    assert_eq!(yori_daemon::lock::holder(&m.home), Some(pid));
}

/// A home removed and made again while the next daemon waited for the one
/// handing over, with a daemon started in the new home meanwhile: once the
/// one handing over lets go of the old home's lock, the waiting daemon
/// finds that lock is no longer the home's and refuses to start, and the
/// new home's daemon is never cut off.
#[tokio::test(flavor = "multi_thread")]
async fn a_successor_whose_home_was_made_again_while_it_waited_refuses_and_the_new_daemon_stays_reachable() {
    let m = Machine::new();
    let (old, new) = (m.build(1), m.build(2));
    m.start_daemon(&old);
    let mut asking = m.connect_in_major_one().await;
    assert_eq!(asking.hand_over_to(&new).await, ServerMsg::HandoverOk { id: 1, terminals: 0 });
    let (lines, said) = std::sync::mpsc::channel();
    let next = m.spawn_daemon(&new, &["--after-handover"], 0, lines);
    m.children.lock().unwrap().push(next);
    let waiting = lines_until(&said, "waiting up to");
    assert!(waiting.last().is_some_and(|l| l.contains("for the daemon handing over to let go of")), "{waiting:?}");

    m.make_home_again();
    m.start_daemon(&old);
    let fresh = m.children.lock().unwrap()[2].id();
    drop(asking); // the daemon handing over exits, letting go of the old home's lock
    let ended = lines_until(&said, "<closed>");
    let replaced = format!(
        "the home {} was removed, or removed and made again, while this daemon waited for it",
        m.home.display()
    );
    assert!(ended.iter().any(|l| l.contains(&replaced)), "{ended:?}");
    assert!(!m.children.lock().unwrap()[1].wait().unwrap().success());
    let status = m.connect().await.status().await;
    assert_eq!(status.pid, fresh, "the new home's daemon answers");
    assert_eq!(yori_daemon::lock::holder(&m.home), Some(fresh));
}

/// A socket file something answers on is never taken for a dead daemon's,
/// even with the home's lock free: it is left as it is, and the daemon
/// refuses to start.
#[tokio::test(flavor = "multi_thread")]
async fn a_socket_something_answers_on_is_never_removed_and_the_daemon_refuses_to_start() {
    let m = Machine::new();
    let bin = m.build(1);
    let socket = m.home.join("daemon.sock");
    let answering = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let (lines, said) = std::sync::mpsc::channel();
    let daemon = m.spawn_daemon(&bin, &[], 0, lines);
    m.children.lock().unwrap().push(daemon);
    let ended = lines_until(&said, "<closed>");
    let refused = format!("another daemon answers on {}: not starting", socket.display());
    assert!(ended.iter().any(|l| l.contains(&refused)), "{ended:?}");
    assert!(!m.children.lock().unwrap()[0].wait().unwrap().success());
    // Still this test's socket: a connection reaches its listener.
    answering.set_nonblocking(true).unwrap();
    let _reaching = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    let reached = eventually_blocking(WAIT, || answering.accept().map(drop).map_err(drop));
    assert!(reached.is_ok(), "the socket was replaced");
}

/// The lines a daemon spawned by [`Machine::spawn_daemon`] says, up to the
/// first that contains `until` (`<closed>`: until its stderr closes), or
/// until it says it listens or its stderr closes, that one last.
fn lines_until(said: &std::sync::mpsc::Receiver<(usize, String)>, until: &str) -> Vec<String> {
    let mut seen = Vec::new();
    loop {
        let (_, line) = said.recv_timeout(WAIT).unwrap_or_else(|_| panic!("waited for {until:?}: {seen:?}"));
        let last = line.contains(until) || line.contains("listening on") || line == "<closed>";
        seen.push(line);
        if last {
            return seen;
        }
    }
}
