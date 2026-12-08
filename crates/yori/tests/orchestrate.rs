//! `yori run`, `send`, `keys`, `read`, `wait` and `agents`, against a real
//! daemon in a scratch home: each exit code and `--json` object a script relies
//! on, from outside every terminal (a person's own script), and `--on` refused
//! from inside one. Terminals are started over the protocol, as the owner;
//! their programs are `/bin/sh` scripts that report their status as agents do.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;
use support::{eventually_blocking, holds};
use yori_daemon::holder::builds::Shared;
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, ServerMsg};

use crate::support;

/// How long a condition may take: a daemon or a process start on a loaded
/// machine is given a minute (testing.md, Sharing the machine).
const WAIT: Duration = Duration::from_secs(60);

/// A scratch home `/tmp/yori-XXXXXX` with a daemon of its own.
struct Machine {
    home: PathBuf,
    builds: PathBuf,
    daemon: Option<Child>,
}

impl Machine {
    fn start() -> Machine {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        // The copies a daemon keeps for its holders go on disk, not in /tmp.
        let builds = Path::new(env!("CARGO_TARGET_TMPDIR")).join(home.file_name().unwrap());
        std::fs::create_dir_all(&builds).unwrap();
        std::os::unix::fs::symlink(&builds, home.join("builds")).unwrap();
        // Its build's copy, a link to one made once for this process: the
        // daemon finds it checks out, and listens without copying itself.
        let exe = Path::new(env!("CARGO_BIN_EXE_yori"));
        let shared = Shared::for_this_process(Path::new(env!("CARGO_TARGET_TMPDIR")), exe).unwrap();
        shared.place(&home).unwrap();
        std::fs::create_dir(home.join("tmp")).unwrap();
        // Private, as a put base must be (one others may write to is refused).
        std::fs::set_permissions(home.join("tmp"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        // Loopback only, never a real network.
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
        let mut m = Machine { home, builds, daemon: None };
        let mut child = m.cmd().arg("daemon").stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let (said, listening) = std::sync::mpsc::channel();
        let stderr = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if line.contains("listening on") {
                    let _ = said.send(());
                }
            }
        });
        m.daemon = Some(child);
        listening.recv_timeout(WAIT).expect("the daemon didn't start listening");
        m
    }

    /// `yori` with only the scratch home in its environment, in the home.
    fn cmd(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yori"));
        cmd.env_clear()
            .envs([yori_proto::timers::short_env()])
            .env("YORI_HOME", &self.home)
            .env("HOME", &self.home)
            .env("TMPDIR", self.home.join("tmp"))
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", "/bin/sh")
            .env("USER", "test")
            // A port the OS picks, said in `yori net`.
            .env("YORI_TEST_ANY_PORT", "1")
            .env(yori_daemon::TEST_STARTED_VAR, "1")
            .current_dir(&self.home)
            .stdin(Stdio::null());
        cmd
    }

    fn yori(&self, args: &[&str]) -> Output {
        self.cmd().args(args).output().unwrap()
    }

    /// `yori args…` with `input` on its stdin.
    fn yori_with(&self, args: &[&str], input: &[u8]) -> Output {
        let mut child =
            self.cmd().args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    /// The pids of this home's holders, by their sockets.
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
        // Each `yori holder --home <this home>` left is killed, and its
        // program with it, as `limits.rs`'s machines do (one running a
        // test's `cat` never exits by itself, so none is waited for
        // first). Only this home's: never any other holder.
        let want = format!(" holder --home {} ", self.home.display());
        for pid in self.holders() {
            let args = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let args = String::from_utf8_lossy(&args).replace('\0', " ");
            if args.contains(&want) {
                // SAFETY: kill has no memory effects; the pid is this test's holder.
                unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            }
        }
        // SAFETY: kill with signal 0 only asks whether the process exists.
        let gone = || holds(!holders.iter().any(|&p| unsafe { libc::kill(p as i32, 0) } == 0));
        let _ = eventually_blocking(WAIT, gone);
        let _ = std::fs::remove_dir_all(&self.home);
        let _ = std::fs::remove_dir_all(&self.builds);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// The one JSON object `--json` printed.
fn json(out: &Output) -> serde_json::Value {
    serde_json::from_str(text(&out.stdout).trim())
        .unwrap_or_else(|e| panic!("not one JSON object ({e}): {}\nstderr: {}", text(&out.stdout), text(&out.stderr)))
}

/// Start a session in the scratch home running `script` under `/bin/sh`,
/// over the protocol, as the machine's owner: its address.
fn start(m: &Machine, script: &str) -> String {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let stream = tokio::net::UnixStream::connect(m.home.join("daemon.sock")).await.unwrap();
        let (r, w) = stream.into_split();
        let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
        proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "test".into() }).await.unwrap();
        assert!(matches!(proto::recv_greeting(&mut rd).await.unwrap(), Some(Greeting::Welcome(_))));
        let command = Some(vec!["/bin/sh".to_string(), "-c".into(), script.into()]);
        let cwd = Some(m.home.display().to_string());
        let create = ClientMsg::Create {
            id: 1,
            name: None,
            command,
            cwd,
            cols: 80,
            rows: 24,
            keep: Some(false),
            conversation: None,
        };
        proto::send_on(&mut wr, 0, &create).await.unwrap();
        loop {
            let (_, msg): (u16, ServerMsg) = proto::recv_on(&mut rd).await.unwrap().unwrap();
            match msg {
                ServerMsg::Created { terminal, .. } => return terminal,
                ServerMsg::Error { message, .. } => panic!("{message}"),
                _ => {}
            }
        }
    })
}

/// An agent in `sh`: says its token, reports itself idle, and makes a
/// turn of each line it reads, a third of a second long.
const AGENT: &str = r#"echo "token=$YORI_TERMINAL_TOKEN."; r() { printf '\033]7501;state=%s\033\\' "$1"; }; r idle
while read -r l; do r working; echo "heard $l"; sleep 0.3; r done; done"#;

/// From a person's own script (no terminal), each
/// command's exit code and `--json`: done is 0 with its object; refused
/// is 1 with `why`; bad usage is 2 with none; `wait` 0 once the turn its
/// `send` owes has ended; `run` outside a terminal is bad usage.
#[test]
fn each_command_says_how_it_went_in_its_exit_code_and_json() {
    let m = Machine::start();
    let api = start(&m, AGENT);
    eventually_blocking(WAIT, || {
        let read = text(&m.yori(&["read", &api]).stdout);
        if read.contains("token=") { Ok(()) } else { Err(read) }
    })
    .unwrap_or_else(|read| panic!("the agent never started: {read}"));

    let sent = m.yori(&["send", &api, "hello", "--json"]);
    assert_eq!(sent.status.code(), Some(0), "{}", text(&sent.stderr));
    let j = json(&sent);
    assert_eq!((j["outcome"].as_str(), j["address"].as_str()), (Some("ok"), Some(api.as_str())), "{j}");
    assert!(j["id"].as_str().is_some_and(|i| i.starts_with('#')), "{j}");

    let waited = m.yori(&["wait", &api, "--json"]);
    assert_eq!(waited.status.code(), Some(0), "{}", text(&waited.stderr));
    let j = json(&waited);
    assert_eq!(
        (j["outcome"].as_str(), j["state"].as_str(), j["turn"].as_u64()),
        (Some("finished"), Some("done"), Some(1))
    );
    assert!(j["waited_secs"].is_number(), "{j}");

    let read = m.yori(&["read", &api, "--json"]);
    assert_eq!(read.status.code(), Some(0));
    let j = json(&read);
    assert!(j["lines"].as_array().unwrap().iter().any(|l| l.as_str() == Some("heard hello")), "{j}");
    assert_eq!(j["agent"]["state"].as_str(), Some("done"));
    assert_eq!(j["agent"]["asked_at"].as_u64(), Some(0));

    let pressed = m.yori(&["keys", &api, "h", "i", "enter", "--json"]);
    assert_eq!(pressed.status.code(), Some(0), "{}", text(&pressed.stderr));
    assert_eq!(m.yori(&["wait", &api]).status.code(), Some(0));
    assert!(text(&m.yori(&["read", &api]).stdout).contains("heard hi"));

    // The text from stdin (`-`).
    let piped = m.yori_with(&["send", &api, "-"], b"from stdin");
    assert_eq!(piped.status.code(), Some(0), "{}", text(&piped.stderr));
    assert_eq!(m.yori(&["wait", &api]).status.code(), Some(0));
    assert!(text(&m.yori(&["read", &api]).stdout).contains("heard from stdin"));

    // Refused: exit 1, why and the words.
    let missing = m.yori(&["send", "nosuch", "x", "--json"]);
    assert_eq!(missing.status.code(), Some(1));
    let j = json(&missing);
    assert_eq!((j["outcome"].as_str(), j["why"].as_str()), (Some("refused"), Some("not_found")), "{j}");
    assert!(j["message"].as_str().is_some_and(|w| w.contains("nosuch")), "{j}");

    // Bad usage: exit 2, no JSON.
    for args in [
        vec!["keys", api.as_str(), "nosuchkey", "--json"],
        vec!["run", "--json", "--", "true"],
        vec!["wait", "--helpers", "--json"],
        vec!["wait", api.as_str(), "--timeout", "0", "--json"],
    ] {
        let out = m.yori(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out.stderr));
        assert!(text(&out.stdout).trim().is_empty(), "{args:?}: {}", text(&out.stdout));
    }

    // A wait that times out: 124, a check-in.
    let _ = m.yori(&["send", &api, "slowly"]);
    let slow = start(&m, "printf '\\033]7501;state=working\\033\\\\'; exec cat");
    let timed = m.yori(&["wait", &slow, "--timeout", "1", "--json"]);
    assert_eq!(timed.status.code(), Some(124), "{}", text(&timed.stderr));
    assert_eq!(json(&timed)["outcome"].as_str(), Some("timed_out"));

    assert_eq!(m.yori(&["wait", &api]).status.code(), Some(0));
    // `yori agents` lists them, most urgent first; `yori ls` says each one's state.
    let agents = m.yori(&["agents", "--json"]);
    assert_eq!(agents.status.code(), Some(0));
    let j = json(&agents);
    let listed: Vec<&str> = j["agents"].as_array().unwrap().iter().filter_map(|a| a["address"].as_str()).collect();
    assert!(listed.contains(&slow.as_str()) && listed.len() == 2, "{j}");
    assert_eq!(j["agents"][0]["state"].as_str(), Some("finished"), "most urgent first: {j}");
    assert!(text(&m.yori(&["ls"]).stdout).contains("agent Working (working, turn 0)"));

    // From inside a terminal (its token), `--on` is refused.
    let screen = text(&m.yori(&["read", &api]).stdout);
    let token = screen.split("token=").nth(1).and_then(|r| r.split('.').next()).unwrap().to_string();
    let inside =
        m.cmd().env("YORI_TERMINAL_TOKEN", &token).args(["send", "--on", "studio", &api, "x"]).output().unwrap();
    assert_eq!(inside.status.code(), Some(2), "{}", text(&inside.stderr));
    assert!(text(&inside.stderr).contains("an agent orchestrates its own machine"), "{}", text(&inside.stderr));
    // Their programs end, so their holder does with the daemon.
    for t in [&api, &slow] {
        assert!(m.yori(&["kill", t]).status.success());
    }
}
