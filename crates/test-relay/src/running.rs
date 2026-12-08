//! The relay program running for a test: a child process in a process
//! group of its own, its stderr read line by line on a `std` thread from
//! start to end, so its pipe never fills, whatever becomes of the test's
//! runtime, and every line is kept. Nothing here runs on a runtime.

use crate::waiting::{POLL, PROCESS_WAIT};
use anyhow::{Context as _, Result, bail};
use std::io::{BufRead as _, BufReader};
use std::net::SocketAddr;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use yori_relay_protocol::pin::Pin;

/// The marker a relay takes the settings for tests under, and the start
/// of the line it says them in.
pub(crate) const STARTED_VAR: &str = "YORI_RELAY_TEST_STARTED";

/// What the relay says before it is listening: its settings for tests,
/// then where it listens.
const SETTINGS_LINE: &str = "yori-relay: YORI_RELAY_TEST_STARTED is set";
const LISTENING_LINE: &str = "yori-relay: listening on ";
/// What comes before the pin, in the listening line.
const PIN_SAID: &str = "; its pin is ";

/// What a start that found its port taken says: the system's own number
/// for it, which ends the error as Rust words any (`(os error 98)` on
/// Linux), whichever C library the relay was built with words the rest
/// (glibc's and macOS's "Address already in use", musl's "Address in
/// use", as a released relay's static build says).
fn port_taken() -> String {
    format!("(os error {})", libc::EADDRINUSE)
}

/// A relay program running and listening, until it is stopped or
/// dropped.
pub(crate) struct Running {
    process: Process,
    pub udp: SocketAddr,
    pub tcp: SocketAddr,
    pub pin: Pin,
}

/// How a start ended, short of listening.
pub(crate) enum NotStarted {
    /// Its port was taken: another start may find it free.
    PortTaken(String),
    Failed(anyhow::Error),
}

/// The relay's process, and what it has said: its process group is killed
/// when this is dropped.
struct Process {
    child: Child,
    lines: Arc<Mutex<Vec<String>>>,
    /// The thread reading its stderr, until [`Process::finished_log`] has
    /// waited for it to reach the end.
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Running {
    /// Start `command`, the relay with its arguments and environment, and
    /// wait until it says where it listens.
    pub fn start(mut command: Command) -> Result<Running, NotStarted> {
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).process_group(0);
        let mut child = command.spawn().context("starting the relay").map_err(NotStarted::Failed)?;
        let lines = Arc::new(Mutex::new(Vec::new()));
        let (stderr, kept) = (child.stderr.take().expect("stderr is piped"), lines.clone());
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                kept.lock().unwrap().push(line);
            }
        });
        let program = PathBuf::from(command.get_program());
        let mut process = Process { child, lines, reader: Some(reader) };
        let (udp, tcp, pin) = process.listening(&program)?;
        Ok(Running { process, udp, tcp, pin })
    }

    /// Its process id: its process group's too.
    pub fn pid(&self) -> u32 {
        self.process.child.id()
    }

    /// Everything it has said so far.
    pub fn logged(&self) -> Vec<String> {
        self.process.logged()
    }

    /// Stop it as a person's service manager would, with SIGTERM, and wait
    /// for it to exit, at most [`PROCESS_WAIT`]: everything it said. Past that it is
    /// killed, and the stop fails with its log.
    pub fn stop(mut self) -> Result<Vec<String>> {
        self.process.signal(libc::SIGTERM);
        let deadline = Instant::now() + PROCESS_WAIT;
        loop {
            if let Some(status) = self.process.child.try_wait()? {
                if status.success() {
                    return Ok(self.process.finished_log());
                }
                bail!("the relay exited {status} when stopped: {:#?}", self.logged());
            }
            if Instant::now() >= deadline {
                bail!("the relay ran on {} s after SIGTERM: {:#?}", PROCESS_WAIT.as_secs(), self.logged());
            }
            std::thread::sleep(POLL);
        }
    }
}

impl Process {
    fn logged(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    /// Wait for the settings line, then the listening line, passing over
    /// any other: where `program` listens over UDP and TCP, and its pin.
    fn listening(&mut self, program: &Path) -> Result<(SocketAddr, SocketAddr, Pin), NotStarted> {
        let deadline = Instant::now() + PROCESS_WAIT;
        loop {
            let logged = self.logged();
            if let Some(line) = logged.iter().find(|line| is_the_listening_line(line)) {
                if !logged.iter().any(|line| line.starts_with(SETTINGS_LINE)) {
                    return Err(NotStarted::Failed(predates_the_interface(program, &logged)));
                }
                return where_it_listens(line).map_err(NotStarted::Failed);
            }
            if let Some(status) = self.child.try_wait().map_err(|e| NotStarted::Failed(e.into()))? {
                return Err(ended(status, &self.finished_log()));
            }
            if Instant::now() >= deadline {
                let why =
                    anyhow::anyhow!("it never said where it listens within {} s: {logged:#?}", PROCESS_WAIT.as_secs());
                return Err(NotStarted::Failed(why));
            }
            std::thread::sleep(POLL);
        }
    }

    /// Its log once it has exited: everything its reader read, to the end
    /// of the pipe. What is left of its process group is killed first, so
    /// nothing it started holds the pipe open; then the reader is waited
    /// for, however long a loaded machine takes it.
    fn finished_log(&mut self) -> Vec<String> {
        self.signal(libc::SIGKILL);
        if let Some(reader) = self.reader.take() {
            reader.join().expect("the relay's log reader panicked");
        }
        self.logged()
    }

    fn signal(&self, signal: libc::c_int) {
        let group = libc::pid_t::try_from(self.child.id()).expect("a pid");
        // SAFETY: a signal to the process group this test started, which
        // only the relay is in; once it is gone, the call fails, harmlessly.
        unsafe { libc::kill(-group, signal) };
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.signal(libc::SIGKILL);
        let _ = self.child.wait();
    }
}

/// Whether `line` says where the relay listens: not an error that names
/// what it was listening on when it failed (`listening on UDP …: Address
/// already in use`), which starts the same way.
fn is_the_listening_line(line: &str) -> bool {
    line.starts_with(LISTENING_LINE) && line.contains(PIN_SAID)
}

/// Where the listening line says the relay listens, in either shape:
/// `<address> (UDP and TCP); its pin is <pin>`, or `<udp> (UDP) and <tcp>
/// (TCP); its pin is <pin>`.
fn where_it_listens(line: &str) -> Result<(SocketAddr, SocketAddr, Pin)> {
    let rest = line.strip_prefix(LISTENING_LINE).expect("a listening line");
    let (addresses, pin) = rest.split_once(PIN_SAID).with_context(|| format!("no pin in {line:?}"))?;
    let pin = Pin::parse(pin)?;
    if let Some(both) = addresses.strip_suffix(" (UDP and TCP)") {
        let address: SocketAddr = both.parse()?;
        return Ok((address, address, pin));
    }
    let (udp, tcp) = addresses.split_once(" (UDP) and ").with_context(|| format!("no addresses in {line:?}"))?;
    let tcp = tcp.strip_suffix(" (TCP)").with_context(|| format!("no TCP address in {line:?}"))?;
    Ok((udp.parse()?, tcp.parse()?, pin))
}

/// A relay that exited `status` before it listened, having said `logged`.
fn ended(status: std::process::ExitStatus, logged: &[String]) -> NotStarted {
    let said = logged.join("\n");
    if said.contains(&port_taken()) {
        return NotStarted::PortTaken(said);
    }
    NotStarted::Failed(anyhow::anyhow!("the relay exited {status} before it listened: {logged:#?}"))
}

/// `program`, which listened without saying it took the settings for
/// tests: one from before the relay's interface for tests, named by its
/// version.
fn predates_the_interface(program: &Path, logged: &[String]) -> anyhow::Error {
    let version = Command::new(program)
        .arg("--version")
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or_else(|e| format!("a relay whose version can't be read ({e})"));
    anyhow::anyhow!("{version} predates the relay's interface for tests: it took no settings for tests: {logged:#?}")
}

#[cfg(test)]
mod tests {
    use super::{NotStarted, Running, where_it_listens};
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Command;

    #[test]
    fn a_relay_that_listens_without_taking_the_settings_for_tests_is_refused_naming_its_version() {
        let folder = crate::scratch::Scratch::new().unwrap();
        let program = folder.path().join("yori-relay");
        let pin = "sha256:".to_string() + &"ab".repeat(32);
        let script = format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'yori-relay 0.4.30'; exit 0; }}\necho 'yori-relay: listening on \
             127.0.0.1:4433 (UDP and TCP); its pin is {pin}' >&2\nexec sleep 30\n"
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let Err(NotStarted::Failed(why)) = Running::start(Command::new(&program)) else { panic!("it was taken") };
        let why = format!("{why:#}");
        assert!(why.starts_with("yori-relay 0.4.30 predates the relay's interface for tests"), "{why}");
    }

    #[test]
    fn a_relay_whose_port_is_taken_is_told_apart_from_one_that_failed() {
        let folder = crate::scratch::Scratch::new().unwrap();
        let program = folder.path().join("yori-relay");
        let failing = |said: &str| {
            std::fs::write(&program, format!("#!/bin/sh\necho '{said}' >&2\nexit 1\n")).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
            Running::start(Command::new(&program)).err().expect("it listened")
        };
        let taken = |words: &str| {
            format!("yori-relay: listening on TCP 127.0.0.1:4433: {words} (os error {})", libc::EADDRINUSE)
        };
        assert!(
            matches!(failing(&taken("Address already in use")), NotStarted::PortTaken(_)),
            "glibc's and macOS's words"
        );
        assert!(matches!(failing(&taken("Address in use")), NotStarted::PortTaken(_)), "musl's words");
        let other =
            format!("yori-relay: listening on TCP 127.0.0.1:4433: Permission denied (os error {})", libc::EACCES);
        assert!(matches!(failing(&other), NotStarted::Failed(_)));
        assert!(matches!(failing("yori-relay: something else"), NotStarted::Failed(_)));
    }

    #[test]
    fn the_listening_line_is_read_in_both_its_shapes() {
        let pin = "sha256:".to_string() + &"ab".repeat(32);
        let together = format!("yori-relay: listening on 127.0.0.1:4433 (UDP and TCP); its pin is {pin}");
        let (udp, tcp, read) = where_it_listens(&together).unwrap();
        assert_eq!((udp, tcp), ("127.0.0.1:4433".parse().unwrap(), "127.0.0.1:4433".parse().unwrap()));
        assert_eq!(read.to_string(), pin);
        let apart = format!("yori-relay: listening on 127.0.0.1:4433 (UDP) and 127.0.0.1:5544 (TCP); its pin is {pin}");
        let (udp, tcp, _) = where_it_listens(&apart).unwrap();
        assert_eq!((udp, tcp), ("127.0.0.1:4433".parse().unwrap(), "127.0.0.1:5544".parse().unwrap()));
    }
}
