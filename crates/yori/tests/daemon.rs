//! `yori daemon` as a process: what it says about itself.

use std::io::{BufRead as _, BufReader};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A private scratch directory `/tmp/yori-XXXXXX`, deleted on drop. Its
/// `builds/` (where a daemon copies its binary) is on disk under Cargo's
/// test temp dir, not in `/tmp` (often a small RAM disk).
struct Scratch(PathBuf, PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        let builds = Path::new(env!("CARGO_TARGET_TMPDIR")).join(home.file_name().unwrap());
        std::fs::create_dir_all(&builds).unwrap();
        std::os::unix::fs::symlink(&builds, home.join("builds")).unwrap();
        // Never on a LAN: no announcing, no looking; and,
        // should it ever trust someone, on loopback only, on a port the OS
        // picks ([`yori_daemon::ANY_PORT_VAR`]), never the real 4710.
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
        Scratch(home, builds)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

/// `yori daemon` with only a scratch home in its environment.
fn daemon(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yori"));
    cmd.arg("daemon")
        .env_clear()
        .envs([yori_proto::timers::short_env()])
        .env("YORI_HOME", home)
        .env("HOME", home)
        .env(yori_daemon::PUT_BASE_VAR, home)
        .env(yori_daemon::ANY_PORT_VAR, "1")
        .env(yori_daemon::TEST_STARTED_VAR, "1")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    cmd
}

#[test]
fn a_daemon_that_cant_listen_doesnt_say_it_is_listening() {
    // A home so deep that its socket path is longer than Unix allows.
    let scratch = Scratch::new();
    let home = scratch.0.join("a".repeat(120));
    let out = daemon(&home).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(!said.contains("listening on"), "it claimed to listen: {said}");
}

/// A daemon this test started, killed and reaped when dropped, so a
/// failing assertion can't leave it running.
struct Running(std::process::Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The daemon holds the private key: its soft core limit is 0, so a crash
/// never dumps it. Read from /proc where there is one.
#[test]
fn the_daemon_never_writes_a_core_file() {
    let scratch = Scratch::new();
    let mut child = Running(daemon(&scratch.0).spawn().unwrap());
    let mut said = BufReader::new(child.0.stderr.take().unwrap());
    let mut line = String::new();
    said.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "{line:?}");
    let pid = child.0.id();
    let Ok(limits) = std::fs::read_to_string(format!("/proc/{pid}/limits")) else { return };
    let core = limits.lines().find(|l| l.starts_with("Max core file size")).expect("a core limit");
    let soft = core.split_whitespace().nth(4).unwrap();
    assert_eq!(soft, "0", "{core}");
    // Not dumpable either (a piped core_pattern ignores the limit): its
    // environment is root's now, and can't be read by its own user.
    let env = std::fs::read(format!("/proc/{pid}/environ"));
    assert!(matches!(&env, Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied), "{env:?}");
}

#[test]
fn the_daemon_accepts_connections_as_soon_as_it_says_it_is_listening() {
    let scratch = Scratch::new();
    let mut child = Running(daemon(&scratch.0).spawn().unwrap());
    let mut said = BufReader::new(child.0.stderr.take().unwrap());
    let mut line = String::new();
    said.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "{line:?}");
    UnixStream::connect(scratch.0.join("daemon.sock")).unwrap();
}

/// Only a daemon a test started takes the settings for tests: one a
/// person started with them all in its environment says it ignored each,
/// and runs on none (testing.md, "Settings for tests").
#[test]
fn a_daemon_a_person_started_takes_no_setting_for_tests() {
    let scratch = Scratch::new();
    let mut person = daemon(&scratch.0);
    person
        .env_remove(yori_daemon::TEST_STARTED_VAR)
        .env(yori_daemon::CHAT_BOUNDS_VAR, "small")
        .env(yori_net::nearby::TEST_LAN_VAR, "127.0.0.1:9")
        .env(yori_net::relay::TEST_ADDRESSES_VAR, scratch.0.join("tells"))
        .env(yori_daemon::HOLDS_VAR, "1");
    let mut child = Running(person.spawn().unwrap());
    let mut said = BufReader::new(child.0.stderr.take().unwrap());
    let mut before = String::new();
    while !before.contains("listening on") {
        assert_ne!(said.read_line(&mut before).unwrap(), 0, "it ended: {before}");
    }
    UnixStream::connect(scratch.0.join("daemon.sock")).unwrap();
    let _ = child.0.kill();
    let mut after = String::new();
    std::io::Read::read_to_string(&mut said, &mut after).unwrap();
    let vars = [
        "YORI_TEST_TIMERS",
        "YORI_TEST_ANY_PORT",
        "YORI_TEST_CHAT_BOUNDS",
        "YORI_TEST_LAN",
        "YORI_TEST_ADDRESSES",
        "YORI_TEST_HOLDS",
    ];
    for var in vars {
        assert!(before.contains(&format!("{var} is for daemons tests start only: ignored")), "{var}: {before}");
    }
    let all = before + &after;
    assert!(!all.contains("for tests only"), "it runs on a setting for tests: {all}");
}
