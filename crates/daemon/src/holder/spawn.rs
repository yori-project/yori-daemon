//! Starting a terminal's program on its PTY. Our own fork and exec (the
//! PTY itself comes from portable-pty) so that, between the two, the
//! program joins its terminal's cgroup and gets its `RLIMIT_NPROC`
//! ([`BeforeExec`]) before it can start anything.
//!
//! In the child, in order: every signal blocked; the limits; signal
//! dispositions back to their defaults; no signal blocked (as for every
//! program, `platform::command`); a new session, with the PTY as its
//! controlling terminal; every descriptor but the PTY marked
//! close-on-exec. The program is the user's shell as a login shell
//! (`-zsh`), or `argv[0]` found on the program's `PATH`; it runs in `cwd`
//! (its home if that isn't a directory, else `/`), which [`spawn`] says,
//! with the holder's environment
//! plus the daemon's entries, less [`NEVER_PASSED_ON`].
//!
//! An exec ([`spawn_exec`]) starts the same way but without a
//! terminal: its stdin, stdout and stderr are what the holder gives it, it
//! leads a session of its own with no controlling terminal, and it runs
//! through the login shell of its environment ([`login_command`]),
//! so the user's `PATH` applies. Its folder must be one.

use crate::platform::{fds, limits::BeforeExec};
use anyhow::{Context as _, Result, bail, ensure};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
pub(crate) mod cancellation;
mod checked;
mod login_environment;

pub(super) struct Launch {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) command: String,
    pub(super) program: Program,
    pub(super) size: (u16, u16),
}

/// What to run.
pub struct Program {
    /// `None`: the user's shell.
    pub argv: Option<Vec<String>>,
    pub cwd: Option<String>,
    /// Added to (and over) the holder's own environment.
    pub env: Vec<(String, String)>,
    pub checks: Option<yori_proto::holder::checked::CheckedSpawn>,
}

/// Never in a terminal's or an exec's environment, whatever the daemon or
/// the holder was started with, or an exec asks for: which `yori` the app and
/// the client crate run. One inherited would make a `yori` or an app started
/// inside a terminal use that build (a scratch one, or the one an app was
/// installed with) instead of the person's own.
pub const NEVER_PASSED_ON: [&str; 2] = ["YORI_BIN", "YORI_APP_YORI"];

fn passed_on(key: &OsStr) -> bool {
    key != super::program::kept_chat::EXCLUSION_ENV && !NEVER_PASSED_ON.iter().any(|never| key == *never)
}

/// The holder's environment with `extra` added (and over it), and the
/// user's shell, which `SHELL` names in it (added if it didn't).
fn environment(extra: Vec<(String, String)>) -> (Vec<(OsString, OsString)>, PathBuf) {
    environment_from(std::env::vars_os(), extra)
}

/// [`environment`], from `base` instead of the holder's own, less
/// [`NEVER_PASSED_ON`].
fn environment_from(
    base: impl IntoIterator<Item = (OsString, OsString)>,
    extra: Vec<(String, String)>,
) -> (Vec<(OsString, OsString)>, PathBuf) {
    let mut env = merge_environment(base, extra.into_iter().map(|(key, value)| (key.into(), value.into())));
    let shell = shell(lookup(&env, "SHELL").as_deref());
    if lookup(&env, "SHELL").is_none() {
        env.push(("SHELL".into(), shell.clone().into_os_string()));
    }
    (env, shell)
}

fn merge_environment(
    base: impl IntoIterator<Item = (OsString, OsString)>,
    extra: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut environment: Vec<_> = base.into_iter().filter(|(key, _)| passed_on(key)).collect();
    crate::mic::strip_nested_env(&mut environment);
    for (key, value) in extra.into_iter().filter(|(key, _)| passed_on(key)) {
        environment.retain(|(name, _)| name != &key);
        environment.push((key, value));
    }
    environment
}

fn lookup(env: &[(OsString, OsString)], key: &str) -> Option<OsString> {
    env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

pub(super) struct SpawnedChild {
    pub(super) child: std::process::Child,
    pub(super) cwd: PathBuf,
    pub(super) handover: Option<(yori_proto::holder::checked::HandoverOrigin, super::agent_handover::Intended)>,
}

/// Start `program` on the PTY whose slave side is `slave` (the path of the
/// terminal device), applying `before` between fork and exec: the child,
/// and the folder it runs in.
pub(super) fn spawn(
    slave: &Path,
    program: Program,
    before: BeforeExec,
    home: Option<&Path>,
    cancelled: &AtomicBool,
) -> Result<SpawnedChild> {
    let strict =
        program.checks.is_some() || program.env.iter().any(|(k, _)| k == crate::shell_integration::REQUIRE_FOLDER);
    let (mut env, shell) = environment(program.env.clone());
    env.retain(|(key, _)| key != crate::shell_integration::REQUIRE_FOLDER);
    let bash_rc = crate::shell_integration::apply_shell_env(&mut env, &shell, program.argv.is_none());
    let cwd = resolve_cwd(&program, &env, strict)?;
    let capture = login_environment::CheckedEnvironment { shell: &shell, path: &cwd, home, before, cancelled };
    let env = login_environment::prepare(&program, env, capture)?;
    let (handover, exec_argv) = prepare_handover_launch(&program, lookup(&env, "PATH").as_deref())?;
    let effective_argv = exec_argv.as_deref().or(program.argv.as_deref());
    let mut cmd = build_command(effective_argv, &shell, bash_rc, &cwd, lookup(&env, "PATH").as_deref())?;
    attach_terminal(&mut cmd, slave, env, &cwd)?;
    prepare_terminal(&mut cmd, before);
    checked::configure(&mut cmd, program.argv.as_deref(), program.checks.as_ref(), &cwd, home)?;
    ensure!(!cancelled.load(Ordering::Acquire), "the launch was cancelled");
    let child = cmd.spawn().with_context(|| format!("starting {}", cmd.get_program().to_string_lossy()))?;
    Ok(SpawnedChild { child, cwd, handover })
}

fn resolve_cwd(program: &Program, env: &[(OsString, OsString)], strict: bool) -> Result<PathBuf> {
    let asked = program.cwd.as_ref().map(PathBuf::from);
    if strict {
        return asked.filter(|p| p.is_absolute()).context("resuming needs an absolute folder");
    }
    Ok(asked
        .filter(|d| d.is_dir())
        .or_else(|| lookup(env, "HOME").map(PathBuf::from).filter(|d| d.is_dir()))
        .unwrap_or_else(|| PathBuf::from("/")))
}

fn build_command(
    argv: Option<&[String]>,
    shell: &Path,
    bash_rc: Option<OsString>,
    cwd: &Path,
    path: Option<&OsStr>,
) -> Result<std::process::Command> {
    let Some(argv) = argv else {
        return Ok(default_shell_command(shell, bash_rc));
    };
    let Some((first, rest)) = argv.split_first() else { bail!("the command is empty") };
    let mut cmd = crate::platform::command::new(resolve(first, cwd, path)?);
    cmd.arg0(first).args(rest);
    Ok(cmd)
}

type HandoverBinding = (yori_proto::holder::checked::HandoverOrigin, super::agent_handover::Intended);

fn prepare_handover_launch(
    program: &Program,
    path_env: Option<&OsStr>,
) -> Result<(Option<HandoverBinding>, Option<Vec<String>>)> {
    let Some(checks) = program.checks.as_ref() else { return Ok((None, None)) };
    let Some(origin) = checks.handover.clone() else { return Ok((None, None)) };
    let argv = program.argv.as_deref().context("a checked handover launch needs a direct command")?;
    let resolved = super::program::source::ExpectedLaunch::capture_with_path(argv, &checks.command, path_env)?;
    Ok((Some((origin, super::agent_handover::Intended { launch: resolved.expected })), resolved.exec_argv))
}

fn attach_terminal(
    command: &mut std::process::Command,
    slave: &Path,
    environment: Vec<(OsString, OsString)>,
    folder: &Path,
) -> Result<()> {
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(slave)
        .with_context(|| format!("opening {}", slave.display()))?;
    command
        .env_clear()
        .envs(environment)
        .current_dir(folder)
        .stdin(tty.try_clone()?)
        .stdout(tty.try_clone()?)
        .stderr(tty);
    Ok(())
}

fn prepare_terminal(cmd: &mut std::process::Command, before: BeforeExec) {
    let masks = crate::platform::command::Masks::new();
    // SAFETY: everything below is async-signal-safe system calls on values
    // made before the fork; nothing allocates.
    unsafe {
        cmd.pre_exec(move || {
            masks.block_all();
            before.apply()?;
            for signal in [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGALRM] {
                libc::signal(signal, libc::SIG_DFL);
            }
            masks.unblock_all();
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            // The type of TIOCSCTTY differs between platforms.
            #[allow(clippy::useless_conversion)]
            if libc::ioctl(0, libc::TIOCSCTTY.into(), 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            fds::close_on_exec_from(3);
            Ok(())
        });
    }
}

fn default_shell_command(shell: &Path, bash_rc: Option<OsString>) -> std::process::Command {
    let mut cmd = crate::platform::command::new(shell);
    if let Some(rc) = bash_rc {
        cmd.arg("--rcfile").arg(rc).arg("-i");
    } else {
        let name = shell.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "sh".into());
        cmd.arg0(format!("-{name}"));
    }
    cmd
}

/// What an exec runs.
pub struct ExecProgram {
    /// The command and its arguments; never empty.
    pub argv: Vec<String>,
    /// Its folder (absolute: the daemon resolved it); `None`: the home of
    /// its environment.
    pub cwd: Option<String>,
    /// Added to (and over) the holder's own environment.
    pub env: Vec<(String, String)>,
}

/// An exec's stdin, stdout and stderr.
pub type Stdio = (std::process::Stdio, std::process::Stdio, std::process::Stdio);

/// Start an exec through the login shell its environment names (or
/// `/bin/sh`: [`login_command`]), so the user's login profile sets its `PATH`; with
/// `stdio` as given, leading a session of its own (no controlling
/// terminal), applying `before` between fork and exec.
pub fn spawn_exec(program: ExecProgram, before: BeforeExec, stdio: Stdio) -> Result<std::process::Child> {
    if program.argv.is_empty() {
        bail!("the command is empty");
    }
    let (mut env, shell) = environment(program.env);
    let _ = crate::shell_integration::apply_shell_env(&mut env, &shell, false);
    let cwd = match program.cwd {
        Some(dir) => PathBuf::from(dir),
        None => lookup(&env, "HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")),
    };
    if !cwd.is_dir() {
        bail!("{} isn't a folder", cwd.display());
    }
    let (login, args) = login_command(&shell, &program.argv);
    let mut cmd = crate::platform::command::new(&login);
    cmd.args(&args);
    let (stdin, stdout, stderr) = stdio;
    cmd.env_clear().envs(env).current_dir(&cwd).stdin(stdin).stdout(stdout).stderr(stderr);
    prepare_exec(&mut cmd, before);
    cmd.spawn().with_context(|| format!("starting {}", login.display()))
}

fn prepare_exec(cmd: &mut std::process::Command, before: BeforeExec) {
    let masks = crate::platform::command::Masks::new();
    // SAFETY: as in `spawn`: async-signal-safe system calls on values made
    // before the fork; nothing allocates.
    unsafe {
        cmd.pre_exec(move || {
            masks.block_all();
            before.apply()?;
            for signal in
                [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGALRM, libc::SIGPIPE]
            {
                libc::signal(signal, libc::SIG_DFL);
            }
            masks.unblock_all();
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            fds::close_on_exec_from(3);
            Ok(())
        });
    }
}

/// Shells whose `-l -c` takes POSIX `"$@"`.
const POSIX_SHELLS: &[&str] =
    &["sh", "bash", "dash", "zsh", "ksh", "ksh93", "mksh", "oksh", "loksh", "ash", "yash", "posh"];

/// How an exec runs `argv` through the login shell `shell`, so the user's
/// login profile sets its `PATH`: the program and its arguments.
/// - A POSIX shell (`sh`, `bash`, `zsh`, …): `$SHELL -l -c 'exec "$@"' <name> argv…`.
/// - fish: `fish -l -c 'exec $argv' argv…` (it has no `"$@"`; its `$argv`
///   is a list, each element one argument).
/// - Any other (nushell, csh, tcsh, …: none takes `"$@"`):
///   `/bin/sh -l -c 'exec "$@"' sh argv…`, so the command still runs,
///   with the system's login profile rather than that shell's.
pub fn login_command(shell: &Path, argv: &[String]) -> (PathBuf, Vec<String>) {
    let name = shell.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // A login shell's name may start with `-`.
    let kind = name.trim_start_matches('-');
    let mut args: Vec<String> = ["-l", "-c"].iter().map(|s| s.to_string()).collect();
    let program = if kind == "fish" {
        args.push("exec $argv".into());
        shell.to_path_buf()
    } else if POSIX_SHELLS.contains(&kind) {
        args.extend(["exec \"$@\"".to_string(), kind.to_string()]);
        shell.to_path_buf()
    } else {
        args.extend(["exec \"$@\"".to_string(), "sh".to_string()]);
        PathBuf::from("/bin/sh")
    };
    args.extend(argv.iter().cloned());
    (program, args)
}

/// The user's shell: `$SHELL` if it is executable, else the password
/// database's, else `/bin/sh`.
fn shell(from_env: Option<&OsStr>) -> PathBuf {
    if let Some(s) = from_env.map(PathBuf::from).filter(|p| executable(p)) {
        return s;
    }
    // SAFETY: getpwuid returns a pointer into static storage or null; read at once.
    let entry = unsafe { libc::getpwuid(libc::getuid()) };
    if !entry.is_null() {
        // SAFETY: a non-null passwd entry has a NUL-terminated pw_shell (or null).
        let shell = unsafe { (*entry).pw_shell };
        if !shell.is_null() {
            // SAFETY: as above.
            let shell = unsafe { std::ffi::CStr::from_ptr(shell) };
            let shell = PathBuf::from(<OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(shell.to_bytes()));
            if executable(&shell) {
                return shell;
            }
        }
    }
    PathBuf::from("/bin/sh")
}

/// Resolve only on absolute search paths. A relative PATH entry could
/// otherwise select a program supplied by the project being reopened.
pub(crate) fn agent_executable(name: &str) -> Option<String> {
    let local = std::env::var_os("HOME").map(|d| PathBuf::from(d).join(".local/bin"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(local)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|p| executable(p))?
        .into_os_string()
        .into_string()
        .ok()
}

fn executable(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return false };
    // SAFETY: a NUL-terminated path; access has no memory effects.
    p.is_file() && unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0
}

/// The program `name` names: a path (relative to `cwd`) if it has a slash,
/// else the first executable file of that name on `path` (whose relative
/// entries are relative to `cwd`).
fn resolve(name: &str, cwd: &Path, path: Option<&OsStr>) -> Result<PathBuf> {
    let check = |p: PathBuf| -> Result<PathBuf> {
        if p.is_dir() {
            bail!("{} is a directory", p.display());
        }
        if !p.exists() {
            bail!("{} doesn't exist", p.display());
        }
        if !executable(&p) {
            bail!("{} isn't executable", p.display());
        }
        Ok(p)
    };
    if name.contains('/') {
        return check(cwd.join(name));
    }
    let path = path.context("there is no PATH to find the program on")?;
    std::env::split_paths(path)
        .map(|dir| cwd.join(dir).join(name))
        .find(|p| executable(p))
        .with_context(|| format!("no program called {name} on PATH {}", path.to_string_lossy()))
}

#[cfg(test)]
mod tests;
