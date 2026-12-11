//! A scratch home with a daemon of its own, for the command line's tests
//! to run `yori` against, and terminals started in it over the protocol.

use super::{eventually_blocking, holds};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;
use yori_daemon::holder::builds::Shared;
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, ServerMsg};

/// How long a condition may take: a daemon or a process start on a loaded
/// machine is given a minute (testing.md, Sharing the machine).
pub const WAIT: Duration = Duration::from_secs(60);

/// A scratch home `/tmp/yori-XXXXXX` with a daemon of its own.
pub struct Machine {
    pub home: PathBuf,
    builds: PathBuf,
    daemon: Option<Child>,
}

impl Machine {
    pub fn start() -> Machine {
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
    pub fn cmd(&self) -> Command {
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

    pub fn yori(&self, args: &[&str]) -> Output {
        self.cmd().args(args).output().unwrap()
    }

    /// `yori args…` with `input` on its stdin.
    pub fn yori_with(&self, args: &[&str], input: &[u8]) -> Output {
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

/// A program's output, as text.
pub fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Start a session in the scratch home running `script` under `/bin/sh`,
/// over the protocol, as the machine's owner: its address.
pub fn start(m: &Machine, script: &str) -> String {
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
