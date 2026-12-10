//! Running the system's `ssh` for `yori connect`: one
//! connection, opened in the person's terminal so ssh asks them whatever
//! it needs (host keys, passwords, security keys) and nothing is stored,
//! then reused for every step through connection sharing, in a private
//! folder under this machine's home that is removed at the end.
//!
//! ssh's own config and known hosts decide everything about reaching the
//! server, as they do for `ssh <host>`: host keys are checked as the
//! person's ssh checks them (never turned off here), and the first
//! contact is ssh's own question. Nothing is forwarded (no agent, no X11,
//! no ports), and nothing secret is ever on a command line: what a step
//! needs (the binary, this machine's key) goes over the connection's stdin.
//!
//! `YORI_SSH` names another ssh to run (as `GIT_SSH` does): the scenario
//! harness's, which reads only a scratch config.

use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;

/// Names the ssh to run instead of `ssh` on the PATH.
pub const SSH_VAR: &str = "YORI_SSH";

/// How long the shared connection outlives its last use if this process
/// dies without closing it. While a question waits for its answer, a
/// session is held open on it ([`Session::hold`]), so no answer is too slow.
const PERSIST: &str = "ControlPersist=30";

/// Where ssh reaches, as its config resolves the destination (`ssh -G`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub host: String,
    pub user: String,
    pub port: u16,
}

/// The ssh to run, and where to.
#[derive(Debug, Clone)]
pub struct Ssh {
    program: PathBuf,
    destination: String,
    port: Option<u16>,
    /// A host key seen the first time is trusted without asking (`yori
    /// connect --accept-new-host-key`); one that changed is
    /// still refused.
    accept_new: bool,
}

/// What one command on the server printed.
pub struct Ran {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Ssh {
    /// `destination` as ssh takes it (`user@host`, a host from your ssh
    /// config), with `port` instead of the one ssh would use.
    pub fn new(destination: &str, port: Option<u16>) -> Result<Ssh> {
        if destination.is_empty() || destination.starts_with('-') || destination.contains(char::is_whitespace) {
            bail!("{destination:?} isn't somewhere ssh can go: give `user@host`, or a host from your ssh config");
        }
        let program = std::env::var_os(SSH_VAR).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("ssh"));
        Ok(Ssh { program, destination: destination.to_string(), port, accept_new: false })
    }

    /// The same, trusting a host key it sees for the first time when
    /// `yes` (ssh's `StrictHostKeyChecking=accept-new`).
    pub fn accepting_new_host_keys(mut self, yes: bool) -> Ssh {
        self.accept_new = yes;
        self
    }

    /// The options every ssh this runs gets: nothing forwarded, nothing
    /// run locally, and the port if one was given.
    fn common(&self) -> Vec<String> {
        let mut args: Vec<String> = [
            "-a",
            "-x",
            "-o",
            "ForwardAgent=no",
            "-o",
            "ForwardX11=no",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "PermitLocalCommand=no",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if let Some(p) = self.port {
            args.extend(["-p".into(), p.to_string()]);
        }
        if self.accept_new {
            args.extend(["-o".into(), "StrictHostKeyChecking=accept-new".into()]);
        }
        args
    }

    /// Where ssh's config takes the destination, without connecting.
    pub async fn resolve(&self) -> Result<Resolved> {
        let out = Command::from(yori_daemon::platform::command::new(&self.program))
            .args(self.common())
            .arg("-G")
            .arg(&self.destination)
            .stdin(Stdio::null())
            .output()
            .await
            .with_context(|| format!("running {}", self.program.display()))?;
        if !out.status.success() {
            bail!("ssh can't go to {}: {}", self.destination, String::from_utf8_lossy(&out.stderr).trim());
        }
        parse_resolved(&String::from_utf8_lossy(&out.stdout))
            .with_context(|| format!("reading where ssh goes for {}", self.destination))
    }

    /// Open the one connection, in the person's terminal: ssh asks them
    /// whatever it must, and returns once it has logged in. Its messages
    /// are shown after it has.
    pub async fn open(&self, under: &Path) -> Result<Session> {
        let dir = private_dir(under)?;
        let socket = dir.join("c");
        let log = dir.join("ssh.log");
        let errors = std::fs::File::create(&log).context("making the ssh log")?;
        let status = Command::from(yori_daemon::platform::command::new(&self.program))
            .args(self.common())
            .args(["-M", "-N", "-f", "-o", "ControlMaster=yes", "-o", PERSIST, "-S"])
            .arg(&socket)
            .arg(&self.destination)
            // The person answers ssh on their terminal (/dev/tty), never
            // through what this reads or writes.
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(errors)
            .status()
            .await
            .with_context(|| format!("running {}", self.program.display()));
        let said = std::fs::read_to_string(&log).unwrap_or_default();
        let session = Session { ssh: self.clone(), dir, socket };
        match status {
            Ok(s) if s.success() => {
                for line in said.lines().filter(|l| !l.trim().is_empty()) {
                    println!("ssh: {line}");
                }
                Ok(session)
            }
            Ok(s) => {
                session.close().await;
                let said = said.trim();
                match said.is_empty() {
                    true => bail!("ssh couldn't log in to {} ({s})", self.destination),
                    false => bail!("ssh couldn't log in to {}: {said}", self.destination),
                }
            }
            Err(e) => {
                session.close().await;
                Err(e)
            }
        }
    }
}

/// The open connection, shared by every step. Close it when done.
pub struct Session {
    ssh: Ssh,
    dir: PathBuf,
    socket: PathBuf,
}

impl Session {
    /// Run `command` on the server (its login shell reads it) through the
    /// shared connection, giving it `stdin`. Never asks anything: if the
    /// connection has gone, this fails.
    pub async fn run(&self, command: &str, stdin: &[u8]) -> Result<Ran> {
        let mut child = Command::from(yori_daemon::platform::command::new(&self.ssh.program))
            .args(self.ssh.common())
            .args(["-T", "-o", "ControlMaster=no", "-o", "BatchMode=yes", "-S"])
            .arg(&self.socket)
            .arg(&self.ssh.destination)
            .arg("--")
            .arg(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("running {}", self.ssh.program.display()))?;
        let mut input = child.stdin.take().context("writing to ssh")?;
        let feeding = async move {
            // A server that stops reading early (a step that failed) is told
            // by its answer, not by this.
            let _ = input.write_all(stdin).await;
            let _ = input.shutdown().await;
        };
        let (_, out) = tokio::join!(feeding, child.wait_with_output());
        let out = out.context("waiting for ssh")?;
        Ok(Ran {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    /// Keep the shared connection open until the returned guard is dropped
    /// (a session that only waits), so it doesn't end while someone takes
    /// their time over a question.
    pub fn hold(&self) -> Option<tokio::process::Child> {
        Command::from(yori_daemon::platform::command::new(&self.ssh.program))
            .args(self.ssh.common())
            .args(["-T", "-o", "ControlMaster=no", "-o", "BatchMode=yes", "-S"])
            .arg(&self.socket)
            .arg(&self.ssh.destination)
            .args(["--", "cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()
    }

    /// Run `script` with `sh` there (fed on its stdin, so the login shell,
    /// whichever it is, only reads `sh -s`), with `args` (safe words only).
    pub async fn script(&self, script: &str, args: &[&str]) -> Result<Ran> {
        for a in args {
            if !is_safe_word(a) {
                bail!("{a:?} can't be passed to the server on a command line");
            }
        }
        let mut command = String::from("sh -s --");
        for a in args {
            command.push(' ');
            command.push_str(a);
        }
        self.run(&command, script.as_bytes()).await
    }

    /// Close the shared connection and remove its folder.
    pub async fn close(self) {
        let _ = Command::from(yori_daemon::platform::command::new(&self.ssh.program))
            .args(["-o", "BatchMode=yes", "-S"])
            .arg(&self.socket)
            .args(["-O", "exit"])
            .arg(&self.ssh.destination)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A word every shell reads as itself: letters, digits and `-_.,/=:@+`.
pub fn is_safe_word(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_.,/=:@+".contains(c))
}

/// A new private folder (0700) under `under` for the connection's socket.
fn private_dir(under: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt as _;
    let dir = under.join(format!("connect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // A `yori connect` that died left its folder: one whose process is gone.
    for entry in std::fs::read_dir(under).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix("connect-").and_then(|p| p.parse::<i32>().ok()) else { continue };
        // SAFETY: signal 0 only asks whether the process exists.
        let gone =
            unsafe { libc::kill(pid, 0) } != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if gone {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    std::fs::DirBuilder::new().mode(0o700).create(&dir).with_context(|| format!("making {}", dir.display()))?;
    Ok(dir)
}

/// `ssh -G`'s `hostname`, `user` and `port` lines.
fn parse_resolved(said: &str) -> Result<Resolved> {
    let get = |key: &str| said.lines().find_map(|l| l.strip_prefix(key).and_then(|v| v.strip_prefix(' ')));
    let host = get("hostname").context("no hostname")?.trim().to_string();
    let user = get("user").context("no user")?.trim().to_string();
    let port = get("port").context("no port")?.trim().parse().context("a port that isn't a number")?;
    Ok(Resolved { host, user, port })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_ssh_goes_is_read_from_its_config() {
        let said = "user alice\nhostname 127.0.0.1\nport 2222\nhostkeyalias none\n";
        let r = parse_resolved(said).unwrap();
        assert_eq!(r, Resolved { host: "127.0.0.1".into(), user: "alice".into(), port: 2222 });
        assert!(parse_resolved("user alice\n").is_err());
    }

    #[test]
    fn only_safe_words_go_on_a_command_line() {
        for ok in ["abc", "0123abcdef", "1", "x86_64"] {
            assert!(is_safe_word(ok), "{ok}");
        }
        for bad in ["", "a b", "a'b", "$(id)", "a;b", "a\nb", "`x`", "a|b", "!x", "~"] {
            assert!(!is_safe_word(bad), "{bad:?}");
        }
    }

    #[test]
    fn nothing_is_forwarded_and_host_keys_are_never_waved_through() {
        let ssh =
            Ssh { program: "ssh".into(), destination: "alice@studio".into(), port: Some(2222), accept_new: false };
        let args = ssh.common().join(" ");
        for want in ["-a", "-x", "ForwardAgent=no", "ForwardX11=no", "ClearAllForwardings=yes", "-p 2222"] {
            assert!(args.contains(want), "{want} missing from {args}");
        }
        for never in ["StrictHostKeyChecking", "UserKnownHostsFile", "sudo"] {
            assert!(!args.contains(never), "{never} in {args}");
        }
    }

    #[test]
    fn a_new_host_key_is_trusted_only_when_asked_and_a_changed_one_never() {
        // `--accept-new-host-key`: accept-new, never `no`.
        let ssh = Ssh::new("alice@studio", None).unwrap().accepting_new_host_keys(true);
        let args = ssh.common().join(" ");
        assert!(args.contains("StrictHostKeyChecking=accept-new"), "{args}");
        assert!(!args.contains("StrictHostKeyChecking=no"), "{args}");
        let plain = Ssh::new("alice@studio", None).unwrap().common().join(" ");
        assert!(!plain.contains("StrictHostKeyChecking"), "{plain}");
    }

    #[test]
    fn a_destination_is_never_an_option() {
        assert!(Ssh::new("-oProxyCommand=x", None).is_err());
        assert!(Ssh::new("a b", None).is_err());
        assert!(Ssh::new("alice@studio", None).is_ok());
    }
}
