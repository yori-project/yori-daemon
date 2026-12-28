//! `yori connect --events <file>`: the JSON lines it
//! appends as it goes, for a fresh install answered at a terminal, a
//! refusal, an ssh that can't log in, a question with nobody to answer it,
//! and a step that fails and is taken back. Exactly one `done` or `failed`
//! ends each run.
//!
//! The server is a stand-in for ssh (`YORI_SSH`): a shell script that
//! answers each step as a fresh Linux server would, from files beside it,
//! and runs nothing it is sent; nothing leaves this machine. This machine
//! is a real daemon in a scratch home `/tmp/yori-*`, listening on 127.0.0.1
//! only, stopped on drop. (S-036 runs `yori connect` against a real sshd.)

use serde_json::{Value, json};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use support::{eventually_blocking, holds};
use yori_daemon::holder::builds::Shared;

use crate::support;

const WAIT: Duration = Duration::from_secs(60);

/// The stand-in ssh. `ssh -G` says where it goes; logging in (`-M`) works
/// unless `refuse-login` is there; a command is answered by what it is: the
/// look (`probe`'s contents), the copy (read and dropped), `yori trust add`
/// (`trust`'s contents), and every other step's script (nothing). Logging
/// in takes 30 s if `slow-login` is there (ssh waiting for a password). A step
/// whose `fail-<kind>` file is there fails, saying what is in it. Each
/// step's kind is appended to `calls`.
const FAKE_SSH: &str = r#"#!/bin/sh
root=$(dirname "$0")
for a in "$@"; do
  case "$a" in
    -G) printf 'hostname 127.0.0.1\nuser alice\nport 22\n'; exit 0 ;;
    -O) exit 0 ;;
    -M) if [ -f "$root/slow-login" ]; then sleep 30; fi
        if [ -f "$root/refuse-login" ]; then echo 'alice@127.0.0.1: Permission denied (publickey).' >&2; exit 255; fi; exit 0 ;;
  esac
done
for last in "$@"; do :; done
case "$last" in
  cat) exec cat >/dev/null ;;
  *"trust add"*) cat >/dev/null; kind=trust ;;
  *"browser tools --get"*) cat >/dev/null; kind=browser-tools ;;
  *"setup-agents"*) cat >/dev/null; kind=setup-agents ;;
  *"umask 077"*) cat >/dev/null; kind=upload ;;
  "sh -s"*)
    script=$(cat)
    case "$script" in
      *'os=$(uname -s)'*) kind=probe ;;
      *'--max-time 300 --output'*) kind=fetch ;;
      *'yori-connect-$1.part'*) kind=install ;;
      *'daemon.sock'*) kind=start ;;
      *'>> "$HOME/.yori/connect-made"'*) kind=remember ;;
      *'what="$1"'*) kind=remove ;;
      *'trust rm'*) kind=untrust ;;
      *) kind=other ;;
    esac ;;
  *) kind=unknown ;;
esac
echo "$kind" >> "$root/calls"
if [ -f "$root/fail-$kind" ]; then cat "$root/fail-$kind" >&2; exit 1; fi
case "$kind" in
  probe) cat "$root/probe" ;;
  trust) cat "$root/trust" ;;
esac
exit 0
"#;

/// A fresh Linux server, as the look reports it: no yori, no user manager.
const FRESH: &str = "os=Linux\narch=x86_64\nhome=/home/alice\nuser=alice\ncan_hash=1\nmissing=.local\n\
                     missing=.local/bin\nhostname=studio\n";

/// A scratch home with a daemon of its own, the stand-in ssh beside it, and
/// a "static Linux build" for it to send (any bytes do: nothing runs them).
struct Machine {
    root: PathBuf,
    home: PathBuf,
    builds: PathBuf,
    daemon: Option<Child>,
    /// A UDP port on loopback that nothing answers at (as a server whose
    /// firewall drops it), held for the machine's life so nothing else can
    /// take it: the last step can't reach it.
    quiet: std::net::UdpSocket,
}

/// The version `bin` holds (`0.4.11+0ae30c8.local`), from what its
/// `--version` shows (`yori 0.4.11 (0ae30c8, local build)`).
fn version_of(bin: &Path) -> String {
    // A home that can't be: it asks no daemon whether a release is out.
    let out = Command::new(bin).arg("--version").env("YORI_HOME", "/dev/null").stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{} --version failed", bin.display());
    let said = String::from_utf8(out.stdout).unwrap();
    // Its first line: its build's line follows it.
    let first = said.lines().next().unwrap_or_default().trim();
    let shown = first.strip_prefix("yori ").unwrap_or_else(|| panic!("{said:?} isn't yori's version"));
    match shown.split_once(" (") {
        None => format!("{shown}+unknown.local"),
        Some((release, rest)) => {
            let inner = rest.strip_suffix(')').unwrap_or_else(|| panic!("{said:?} isn't yori's version"));
            match inner.strip_suffix(", local build") {
                Some(commit) => format!("{release}+{commit}.local"),
                None => format!("{release}+{inner}"),
            }
        }
    }
}

impl Machine {
    fn start() -> Machine {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let root = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        let home = root.join("h");
        std::fs::create_dir(&home).unwrap();
        // The copies a daemon keeps for its holders go on disk, not in /tmp.
        let builds = Path::new(env!("CARGO_TARGET_TMPDIR")).join(root.file_name().unwrap());
        std::fs::create_dir_all(&builds).unwrap();
        std::os::unix::fs::symlink(&builds, home.join("builds")).unwrap();
        let exe = Path::new(env!("CARGO_BIN_EXE_yori"));
        let shared = Shared::for_this_process(Path::new(env!("CARGO_TARGET_TMPDIR")), exe).unwrap();
        shared.place(&home).unwrap();
        std::fs::create_dir(home.join("tmp")).unwrap();
        // Loopback only, never a real network.
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
        let servers = root.join("data/yori/servers/linux-x86_64");
        std::fs::create_dir_all(&servers).unwrap();
        // It says the version of the yori this test runs, as every build
        // does: read from that binary, never this test's
        // own, as the checkout may have moved to another commit since.
        let build = format!("a static Linux build of {}, as far as this test goes\n", version_of(exe));
        std::fs::write(servers.join("yori"), build).unwrap();
        let ssh = root.join("ssh");
        std::fs::write(&ssh, FAKE_SSH).unwrap();
        std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let quiet = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut m = Machine { root, home, builds, daemon: None, quiet };
        let mut child = m.cmd().arg("daemon").stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let (said, listening) = std::sync::mpsc::channel();
        let stderr = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            use std::io::BufRead as _;
            for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
                if line.contains("listening on") {
                    let _ = said.send(());
                }
            }
        });
        m.daemon = Some(child);
        listening.recv_timeout(WAIT).expect("the daemon didn't start listening");
        m
    }

    fn env(&self) -> Vec<(&'static str, std::ffi::OsString)> {
        vec![
            ("YORI_HOME", self.home.clone().into()),
            ("HOME", self.home.clone().into()),
            ("TMPDIR", self.home.join("tmp").into()),
            ("XDG_DATA_HOME", self.root.join("data").into()),
            ("YORI_SSH", self.root.join("ssh").into()),
            ("PATH", "/usr/bin:/bin".into()),
            ("SHELL", "/bin/sh".into()),
            ("USER", "test".into()),
            ("TERM", "xterm-256color".into()),
            ("YORI_TEST_ANY_PORT", "1".into()),
            (yori_daemon::TEST_STARTED_VAR, "1".into()),
        ]
    }

    /// `yori` with only the scratch home in its environment.
    fn cmd(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yori"));
        cmd.env_clear()
            .envs([yori_proto::timers::short_env()])
            .envs(self.env())
            .current_dir(&self.home)
            .stdin(Stdio::null());
        cmd
    }

    /// The stand-in server's answers and failures for the next run.
    fn server(&self, probe: &str, fail: &[(&str, &str)]) {
        let server_key = yori_net::DeviceKey::generate().unwrap().public().to_string();
        std::fs::write(self.root.join("probe"), probe).unwrap();
        let trust = json!({ "key": server_key, "name": "studio", "port": self.quiet.local_addr().unwrap().port() });
        std::fs::write(self.root.join("trust"), trust.to_string()).unwrap();
        for entry in std::fs::read_dir(&self.root).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("fail-") || ["calls", "refuse-login", "slow-login"].contains(&name.as_str()) {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        for (kind, why) in fail {
            std::fs::write(self.root.join(format!("fail-{kind}")), why).unwrap();
        }
    }

    /// What the stand-in server was asked to do, in order.
    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.join("calls")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    fn holders(&self) -> Vec<u32> {
        let Ok(entries) = std::fs::read_dir(self.home.join("holders")) else { return Vec::new() };
        entries.filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".sock")?.parse().ok()).collect()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let holders = self.holders();
        if let Some(mut d) = self.daemon.take() {
            let _ = d.kill();
            let _ = d.wait();
        }
        // SAFETY: kill with signal 0 only asks whether the process exists.
        let gone = || holds(!holders.iter().any(|&p| unsafe { libc::kill(p as i32, 0) } == 0));
        let _ = eventually_blocking(WAIT, gone);
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.builds);
    }
}

/// The events file's lines.
fn events(path: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l:?} isn't JSON: {e}"))).collect()
}

/// Each event's name, and a step's name and state: `step copy begin`.
fn names(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| match e["event"].as_str().unwrap() {
            "step" => format!("step {} {}", e["step"].as_str().unwrap(), e["state"].as_str().unwrap()),
            "question" | "answer" => format!("{} {}", e["event"].as_str().unwrap(), e["id"].as_str().unwrap()),
            other => other.to_string(),
        })
        .collect()
}

/// `yori connect` in a terminal: what it printed, read on a thread.
struct Pty {
    seen: Arc<(Mutex<Vec<u8>>, Condvar)>,
    writer: Box<dyn std::io::Write + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

impl Pty {
    fn spawn(m: &Machine, args: &[&str]) -> Pty {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        let pair =
            native_pty_system().openpty(PtySize { rows: 50, cols: 200, pixel_width: 0, pixel_height: 0 }).unwrap();
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_yori"));
        cmd.args(args);
        cmd.cwd(&m.home);
        cmd.env_clear();
        let (k, v) = yori_proto::timers::short_env();
        cmd.env(k, v);
        for (k, v) in m.env() {
            cmd.env(k, v);
        }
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

    fn printed(&self) -> String {
        String::from_utf8_lossy(&self.seen.0.lock().unwrap()).into_owned()
    }

    /// Wait until `text` was printed.
    fn until(&self, text: &str) {
        let deadline = Instant::now() + WAIT;
        let mut seen = self.seen.0.lock().unwrap();
        while !String::from_utf8_lossy(&seen).contains(text) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "{text:?} never came; saw {:?}", String::from_utf8_lossy(&seen));
            seen = self.seen.1.wait_timeout(seen, left).unwrap().0;
        }
    }

    fn types(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).unwrap();
        self.writer.flush().unwrap();
    }

    /// Wait for it to end: whether it succeeded.
    fn ended(&mut self) -> bool {
        let ended = eventually_blocking(WAIT, || self.child.try_wait().unwrap().ok_or(()));
        ended.unwrap_or_else(|()| panic!("it didn't end; it printed:\n{}", self.printed())).success()
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn connect_writes_its_events_as_it_goes_and_ends_each_run_with_done_or_failed() {
    let m = Machine::start();

    // ssh can't log in: where it went, then why not.
    m.server(FRESH, &[]);
    std::fs::write(m.root.join("refuse-login"), "").unwrap();
    let file = m.root.join("refused-login.jsonl");
    let out = m.cmd().args(["connect", "alice@studio", "--events"]).arg(&file).output().unwrap();
    assert!(!out.status.success());
    let said = events(&file);
    assert_eq!(names(&said), ["reaching", "failed"]);
    assert_eq!(said[0], json!({"event": "reaching", "dest": "alice@studio", "host": "127.0.0.1", "port": 22}));
    assert!(said[1]["why"].as_str().unwrap().contains("Permission denied"), "{}", said[1]);
    assert_eq!(said[1]["undone"], Value::Null);
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600, "made private");

    // A server it won't touch: refused once it has looked, nothing changed.
    m.server(&format!("{FRESH}odd_binary=a symbolic link\n"), &[]);
    let file = m.root.join("refused.jsonl");
    let out = m.cmd().args(["connect", "alice@studio", "--events"]).arg(&file).output().unwrap();
    assert!(!out.status.success());
    let said = events(&file);
    assert_eq!(names(&said), ["reaching", "looked", "failed"]);
    assert_eq!(
        said[1],
        json!({"event": "looked", "summary": "Linux x86_64, home /home/alice; no yori there yet",
               "system": "Linux x86_64", "yori": null, "running": false, "terminals": 0})
    );
    let why = said[2]["why"].as_str().unwrap();
    assert!(
        why.starts_with("nothing was changed on alice@studio: ~/.local/bin/yori there is a symbolic link"),
        "{why}"
    );
    // What it prints is what `failed` says.
    assert!(String::from_utf8_lossy(&out.stderr).contains(why));
    assert_eq!(m.calls(), ["probe"]);

    // No terminal to answer: asked, and the answer is no.
    m.server(FRESH, &[]);
    let file = m.root.join("no-terminal.jsonl");
    let out = m.cmd().args(["connect", "alice@studio", "--events"]).arg(&file).output().unwrap();
    assert!(!out.status.success());
    let said = events(&file);
    assert_eq!(names(&said), ["reaching", "looked", "plan", "question go-on", "answer go-on", "failed"]);
    assert_eq!(said[2]["kind"], "install");
    let items: Vec<&str> = said[2]["items"].as_array().unwrap().iter().map(|i| i.as_str().unwrap()).collect();
    assert_eq!(items.len(), 6, "{items:?}");
    assert!(items[0].starts_with("copy yori "), "as printed, without its number: {items:?}");
    assert!(items[1].starts_with("prepare Yori's pinned browser tools"), "{items:?}");
    assert!(items[2].starts_with("start its daemon detached"), "{items:?}");
    assert!(items[3].starts_with("run `yori trust add` there: studio will let this machine"), "{items:?}");
    assert!(items[4].starts_with("set up any coding agents installed there"), "{items:?}");
    assert!(items[5].starts_with("record it here as studio, at 127.0.0.1"), "{items:?}");
    let printed = String::from_utf8_lossy(&out.stdout);
    for (n, item) in items.iter().enumerate() {
        assert!(printed.contains(&format!("  {}. {item}\n", n + 1)), "printed as numbered: {printed}");
    }
    assert_eq!(said[2]["note"], "Its daemon makes its own home, ~/.yori. Nothing outside alice's home is changed.");
    assert_eq!(said[3], json!({"event": "question", "id": "go-on", "text": "Go on?"}));
    assert_eq!(said[4], json!({"event": "answer", "id": "go-on", "yes": false}));
    assert_eq!(said[5], json!({"event": "failed", "why": "nothing was changed on alice@studio", "undone": null}));

    // Ctrl-C while ssh logs in, and at the question: failed, nothing changed.
    m.server(FRESH, &[]);
    std::fs::write(m.root.join("slow-login"), "").unwrap();
    let file = m.root.join("stopped-at-login.jsonl");
    let mut pty = Pty::spawn(&m, &["connect", "alice@studio", "--events", file.to_str().unwrap()]);
    pty.until("ssh asks you anything it needs");
    pty.types(b"\x03");
    assert!(!pty.ended());
    let said = events(&file);
    assert_eq!(names(&said), ["reaching", "failed"]);
    assert_eq!(said[1], json!({"event": "failed", "why": "stopped (Ctrl-C)", "undone": null}));
    m.server(FRESH, &[]);
    let file = m.root.join("stopped-at-question.jsonl");
    let mut pty = Pty::spawn(&m, &["connect", "alice@studio", "--events", file.to_str().unwrap()]);
    pty.until("Go on? [y/N] ");
    pty.types(b"\x03");
    assert!(!pty.ended());
    let said = events(&file);
    assert_eq!(names(&said), ["reaching", "looked", "plan", "question go-on", "failed"]);
    assert_eq!(said[4]["why"], "nothing was changed on alice@studio: stopped (Ctrl-C)");
    assert_eq!(m.calls(), ["probe"]);

    // A step that fails part way: what was done is taken back, and said.
    m.server(FRESH, &[("start", "its daemon didn't start within 10 s")]);
    let file = m.root.join("taken-back.jsonl");
    let mut pty = Pty::spawn(&m, &["connect", "alice@studio", "--events", file.to_str().unwrap()]);
    pty.until("Go on? [y/N] ");
    pty.types(b"y\r");
    assert!(!pty.ended());
    let said = events(&file);
    assert_eq!(
        names(&said),
        [
            "reaching",
            "looked",
            "plan",
            "question go-on",
            "answer go-on",
            "step copy begin",
            "step copy done",
            "step copy begin",
            "step copy done",
            "step start begin",
            "failed"
        ]
    );
    assert_eq!(said[4]["yes"], true);
    assert_eq!(said[5]["text"], "copying yori to alice@studio (0.0 MB)");
    assert_eq!(said[6]["text"], "installed ~/.local/bin/yori on alice@studio: its SHA-256 matches");
    assert_eq!(said[7]["text"], "preparing browser tools on alice@studio");
    assert_eq!(said[8]["text"], "browser tools ready on alice@studio");
    // A step that prints no line as it begins says its own label.
    assert_eq!(said[9]["text"], "starting its daemon");
    assert_eq!(
        said[10],
        json!({"event": "failed",
               "why": "starting its daemon on alice@studio failed: its daemon didn't start within 10 s",
               "undone": "nothing of Yori was left on alice@studio"})
    );
    assert_eq!(m.calls(), ["probe", "upload", "install", "browser-tools", "start", "remove"]);

    // A fresh install, answered at the terminal: every step, then done. Its
    // UDP port isn't reachable from here, so it says so.
    m.server(FRESH, &[]);
    let file = m.root.join("installed.jsonl");
    std::fs::write(&file, "{\"event\":\"earlier\"}\n").unwrap();
    let mut pty = Pty::spawn(&m, &["connect", "alice@studio", "--events", file.to_str().unwrap()]);
    pty.until("Go on? [y/N] ");
    pty.types(b"y\r");
    pty.until("isn't reachable from here");
    // `done` is written before it ends, and it ends by itself: no Enter
    // for a stdin reader left waiting.
    let deadline = Instant::now() + WAIT;
    while !events(&file).last().is_some_and(|e| e["event"] == "done") {
        assert!(Instant::now() < deadline, "no done; it printed:\n{}", pty.printed());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(pty.ended(), "it printed:\n{}", pty.printed());
    let said = events(&file);
    assert_eq!(said[0], json!({"event": "earlier"}), "appended, never truncated");
    let said = &said[1..];
    assert_eq!(
        names(said),
        [
            "reaching",
            "looked",
            "plan",
            "question go-on",
            "answer go-on",
            "step copy begin",
            "step copy done",
            "step copy begin",
            "step copy done",
            "step start begin",
            "step start done",
            "step trust begin",
            "step trust done",
            "step record begin",
            "step record done",
            "step dial begin",
            "step dial done",
            "done",
        ]
    );
    assert!(said[10]["text"].as_str().unwrap().starts_with("started its daemon detached"), "{}", said[10]);
    assert!(said[12]["text"].as_str().unwrap().contains("trusts this machine as its owner now"), "{}", said[12]);
    assert!(said[14]["text"].as_str().unwrap().starts_with("this home dials studio at 127.0.0.1:"), "{}", said[14]);
    let done = &said[17];
    assert_eq!(done["result"], "installed");
    assert_eq!(done["name"], "studio");
    assert!(done["fingerprint"].as_str().is_some_and(|f| f.contains('…')), "{done}");
    assert_eq!(done["rtt_ms"], Value::Null);
    let warning = done["warning"].as_str().unwrap();
    assert!(warning.starts_with("installed, but UDP port "), "{warning}");
    assert_eq!(said[16]["text"], warning, "the line it printed");
    // Each line it printed for a step is what its event says (a `begin`
    // but copy's is the step's label, not a printed line).
    let printed = pty.printed().replace("\r\n", "\n");
    let printed_line = |e: &&Value| e["state"] == "done" || e["step"] == "copy";
    for e in said.iter().filter(|e| e["event"] == "step" && e["text"].is_string()).filter(printed_line) {
        assert!(printed.contains(e["text"].as_str().unwrap()), "not printed: {e}\n{printed}");
    }
    assert_eq!(
        m.calls(),
        ["probe", "upload", "install", "browser-tools", "start", "remember", "trust", "setup-agents"]
    );

    // `--yes`: nobody types, it answers its own question
    // yes, saying so, and installs.
    m.server(FRESH, &[]);
    let file = m.root.join("yes.jsonl");
    let mut pty = Pty::spawn(
        &m,
        &["connect", "alice@studio", "--yes", "--accept-new-host-key", "--events", file.to_str().unwrap()],
    );
    pty.until("Go on? [y/N] yes (--yes)");
    pty.until("isn't reachable from here");
    assert!(pty.ended(), "it printed:\n{}", pty.printed());
    let said = events(&file);
    let answer = said.iter().find(|e| e["event"] == "answer").unwrap();
    assert_eq!((&answer["id"], &answer["yes"]), (&json!("go-on"), &json!(true)));
    assert_eq!(said.last().unwrap()["event"], "done", "{said:?}");

    // What this home keeps of the chats of studio's sessions, which go with
    // it at once.
    let listed = m.cmd().args(["machines", "--json", "--no-check"]).output().unwrap();
    let listed: Value = serde_json::from_slice(&listed.stdout).unwrap();
    let kept: Vec<(String, PathBuf)> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|machine| (machine["key"].as_str().unwrap().to_string(), kept_chat_of(&m, machine)))
        .collect();

    // `--uninstall`: what it looked at, its plan, the question, and done.
    m.server(&format!("{FRESH}yori=abc\nyori_home=1\nversion=yori 0.1.0\n"), &[]);
    let file = m.root.join("removed.jsonl");
    let mut pty = Pty::spawn(&m, &["connect", "alice@studio", "--uninstall", "--events", file.to_str().unwrap()]);
    pty.until("Go on? [y/N] ");
    pty.types(b"y\r");
    pty.until("removed Yori from studio");
    let deadline = Instant::now() + WAIT;
    while !events(&file).last().is_some_and(|e| e["event"] == "done") {
        assert!(Instant::now() < deadline, "no done; it printed:\n{}", pty.printed());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(pty.ended(), "it printed:\n{}", pty.printed());
    let said = events(&file);
    assert_eq!(names(&said), ["reaching", "looked", "plan", "question go-on", "answer go-on", "done"]);
    assert_eq!(said[1]["summary"], "Linux x86_64, home /home/alice; yori is there, its daemon not running");
    // Its daemon not running, its version is what its binary says.
    assert_eq!(said[1]["yori"], "0.1.0", "{}", said[1]);
    assert_eq!(said[2]["kind"], "uninstall");
    assert_eq!(said[2]["items"].as_array().unwrap().len(), 4);
    assert_eq!(
        said[2]["items"][0],
        "remove Yori's settings from any coding agents set up there (`yori setup-agents --remove`)"
    );
    assert_eq!(said[2]["items"][3], "stop dialing it here: this home's chats of its sessions are deleted at once");
    assert_eq!(said[2]["note"], Value::Null);
    assert_eq!(
        said[5],
        json!({"event": "done", "result": "removed", "name": "studio", "fingerprint": null, "rtt_ms": null,
               "warning": null})
    );
    assert_eq!(m.calls(), ["probe", "setup-agents", "remove"]);

    // Once more, where the server is one this home dials (it says its key):
    // it is forgotten, and this home's chats of its sessions with it.
    let [(_, other), (key, folder)] = kept.as_slice() else { panic!("not two machines: {kept:?}") };
    let says_key = format!("key={{\"key\":\"{key}\",\"name\":\"studio-2\"}}\n");
    m.server(&format!("{FRESH}yori=abc\nyori_home=1\nversion=yori 0.1.0\n{says_key}"), &[]);
    let out = m.cmd().args(["connect", "alice@studio", "--uninstall", "--yes"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("this machine no longer dials it"), "{out:?}");
    assert!(!folder.exists(), "the chats of the machine it forgot were kept");
    assert!(other.exists(), "another machine's chats went too");
}

/// A session's chat this home keeps of `machine` (as `yori machines
/// --json` lists it): its folder in the home's chat folder.
fn kept_chat_of(m: &Machine, machine: &Value) -> PathBuf {
    let key = yori_net::PublicKey::parse(machine["key"].as_str().unwrap()).unwrap();
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let folder = m.home.join("chat/machines").join(hex(key.as_bytes())).join(hex(b"#1"));
    std::fs::create_dir_all(folder.join("stillborn")).unwrap();
    std::fs::write(folder.join("stillborn/00000000000000000001-g01"), b"set aside").unwrap();
    folder
}

/// This machine runs release 9.9.9 (`YORI_RELEASE_AS`, debug builds
/// only), so the server gets that release: its signed list
/// is checked here, from a stand-in release (`YORI_RELEASES`, a `file://`
/// folder signed with a key made here), and the server fetches the build
/// itself with its curl; with neither curl nor wget there, this machine
/// fetches and checks it and copies it over as before.
#[test]
fn a_released_build_has_the_server_fetch_its_release() {
    let m = Machine::start();
    let StandInRelease { releases, key, sha } = stand_in_release(&m, &yori_release::JOINT);
    let run = |probe: &str, name: &str| {
        m.server(probe, &[]);
        let file = m.root.join(format!("{name}.jsonl"));
        let out = m
            .cmd()
            .args(["connect", "alice@studio", "--yes", "--events"])
            .arg(&file)
            .env("YORI_RELEASE_AS", "9.9.9")
            .env("YORI_RELEASES", &releases)
            .env("YORI_RELEASE_KEY", &key)
            .output()
            .unwrap();
        let said = events(&file);
        let plan = said.iter().find(|e| e["event"] == "plan").cloned().unwrap_or_else(|| {
            panic!("no plan: {said:?}\n{}", String::from_utf8_lossy(&out.stderr));
        });
        (plan, m.calls())
    };

    let (plan, calls) = run(&format!("{FRESH}fetcher=curl\n"), "fetch");
    assert_eq!(
        plan["items"][0],
        format!(
            "fetch yori 9.9.9 (abcdef1) there from its release (curl), SHA-256 {}… as the release's signed list \
             says to ~/.local/bin/yori, and check it there before it is used",
            &sha[..16]
        )
    );
    assert_eq!(calls[..3], ["probe", "fetch", "install"], "{calls:?}");
    assert!(!calls.contains(&"upload".to_string()), "{calls:?}");

    // No curl or wget there: fetched and checked here, and copied.
    let (plan, calls) = run(FRESH, "copy");
    let item = plan["items"][0].as_str().unwrap();
    assert!(item.starts_with("copy yori 9.9.9 (abcdef1) (0.0 MB, SHA-256 "), "{item}");
    assert_eq!(calls[..3], ["probe", "upload", "install"], "{calls:?}");
    let cached = m.root.join("data/yori/servers/release-9.9.9/yori-linux-x86_64");
    assert_eq!(std::fs::read(cached).unwrap(), RELEASED_BUILD);
}

/// A release lacking any of a joint release's files gives a server
/// nothing, as `yori update` installs nothing from one: refused before
/// anything is planned, saying what it lacks.
#[test]
fn a_release_lacking_any_of_its_files_gives_a_server_nothing() {
    let m = Machine::start();
    let StandInRelease { releases, key, .. } = stand_in_release(&m, &["yori-linux-x86_64"]);
    m.server(&format!("{FRESH}fetcher=curl\n"), &[]);
    let out = m
        .cmd()
        .args(["connect", "alice@studio", "--yes"])
        .env("YORI_RELEASE_AS", "9.9.9")
        .env("YORI_RELEASES", &releases)
        .env("YORI_RELEASE_KEY", &key)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    // What `yori update` says, after what `yori connect` says of every
    // refusal before it changes anything.
    let lacks = "release 9.9.9 lacks Yori-macos-aarch64.zip, yori-linux-aarch64 and yori-macos-aarch64: nothing was \
                 installed";
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(said, format!("yori: nothing was changed on alice@studio: {lacks}\n"));
    assert_eq!(m.calls(), ["probe"]);
}

/// The Linux x86_64 build of the stand-in release, as far as these tests go.
const RELEASED_BUILD: &[u8] = b"release 9.9.9 for x86_64 Linux, as far as this test goes\n";

/// A stand-in release 9.9.9 in the machine's root: where it is, the key it
/// is signed with, and its Linux x86_64 build's SHA-256.
struct StandInRelease {
    releases: String,
    key: String,
    sha: String,
}

/// A stand-in release whose signed list names `listed`, the Linux x86_64
/// build written among them, signed with a key made here.
fn stand_in_release(m: &Machine, listed: &[&str]) -> StandInRelease {
    use sha2::Digest as _;
    let release = m.root.join("releases/download/v9.9.9");
    std::fs::create_dir_all(&release).unwrap();
    std::fs::write(release.join("yori-linux-x86_64"), RELEASED_BUILD).unwrap();
    let sha: String = sha2::Sha256::digest(RELEASED_BUILD).iter().map(|b| format!("{b:02x}")).collect();
    let line = |name: &&str| match *name {
        "yori-linux-x86_64" => format!("{sha}  {name}\n"),
        other => format!("{}  {other}\n", "0".repeat(64)),
    };
    let sums: String = listed.iter().map(line).collect();
    std::fs::write(release.join("SHA256SUMS"), &sums).unwrap();
    let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let sig = minisign::sign(None, &kp.sk, sums.as_bytes(), Some("yori 9.9.9 abcdef1234"), None).unwrap();
    std::fs::write(release.join("SHA256SUMS.minisig"), sig.into_string()).unwrap();
    let key = kp.pk.to_box().unwrap().into_string().lines().nth(1).unwrap().to_string();
    StandInRelease { releases: format!("file://{}", m.root.join("releases").display()), key, sha }
}
