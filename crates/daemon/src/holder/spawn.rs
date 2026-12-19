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
use anyhow::{Context as _, Result, bail};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};

/// What to run.
pub struct Program {
    /// `None`: the user's shell.
    pub argv: Option<Vec<String>>,
    pub cwd: Option<String>,
    /// Added to (and over) the holder's own environment.
    pub env: Vec<(String, String)>,
}

/// Never in a terminal's or an exec's environment, whatever the daemon or
/// the holder was started with, or an exec asks for: which `yori` the app and
/// the client crate run. One inherited would make a `yori` or an app started
/// inside a terminal use that build (a scratch one, or the one an app was
/// installed with) instead of the person's own.
pub const NEVER_PASSED_ON: [&str; 2] = ["YORI_BIN", "YORI_APP_YORI"];

fn passed_on(key: &OsStr) -> bool {
    !NEVER_PASSED_ON.iter().any(|never| key == *never)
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
    let mut env: Vec<(OsString, OsString)> = base.into_iter().filter(|(k, _)| passed_on(k)).collect();
    for (k, v) in extra.into_iter().filter(|(k, _)| passed_on(OsStr::new(k))) {
        env.retain(|(key, _)| key != k.as_str());
        env.push((k.into(), v.into()));
    }
    let shell = shell(lookup(&env, "SHELL").as_deref());
    if lookup(&env, "SHELL").is_none() {
        env.push(("SHELL".into(), shell.clone().into_os_string()));
    }
    (env, shell)
}

fn lookup(env: &[(OsString, OsString)], key: &str) -> Option<OsString> {
    env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// Start `program` on the PTY whose slave side is `slave` (the path of the
/// terminal device), applying `before` between fork and exec: the child,
/// and the folder it runs in.
pub fn spawn(slave: &Path, program: Program, before: BeforeExec) -> Result<(std::process::Child, PathBuf)> {
    let strict = program.env.iter().any(|(k, _)| k == crate::shell_integration::REQUIRE_FOLDER);
    let (mut env, shell) = environment(program.env);
    env.retain(|(key, _)| key != crate::shell_integration::REQUIRE_FOLDER);
    let bash_rc = crate::shell_integration::apply_shell_env(&mut env, &shell, program.argv.is_none());
    let get = |key: &str| lookup(&env, key);
    let asked = program.cwd.map(PathBuf::from);
    let cwd = if strict {
        asked.filter(|p| p.is_absolute()).context("resuming needs an absolute folder")?
    } else {
        asked
            .filter(|d| d.is_dir())
            .or_else(|| get("HOME").map(PathBuf::from).filter(|d| d.is_dir()))
            .unwrap_or_else(|| PathBuf::from("/"))
    };
    let mut cmd = match program.argv {
        None => default_shell_command(&shell, bash_rc),
        Some(argv) => {
            let Some((first, rest)) = argv.split_first() else { bail!("the command is empty") };
            let mut cmd = crate::platform::command::new(resolve(first, &cwd, get("PATH").as_deref())?);
            cmd.arg0(first).args(rest);
            cmd
        }
    };
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(slave)
        .with_context(|| format!("opening {}", slave.display()))?;
    cmd.env_clear().envs(env).current_dir(&cwd).stdin(tty.try_clone()?).stdout(tty.try_clone()?).stderr(tty);
    prepare_terminal(&mut cmd, before);
    let child = cmd.spawn().with_context(|| format!("starting {}", cmd.get_program().to_string_lossy()))?;
    Ok((child, cwd))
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
    cmd.spawn().with_context(|| format!("starting {}", login.display()))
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
mod tests {
    use super::*;

    #[test]
    fn which_yori_to_run_is_never_passed_on_even_when_asked_for() {
        let base =
            [("PATH", "/usr/bin"), ("YORI_BIN", "/scratch/yori"), ("YORI_APP_YORI", "/app/yori"), ("SHELL", "/bin/sh")]
                .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let extra = vec![("YORI_BIN".to_string(), "/asked/yori".to_string()), ("A".into(), "b".into())];
        let (env, shell) = environment_from(base, extra);
        let keys: Vec<_> = env.iter().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
        assert_eq!(keys, ["PATH", "SHELL", "A"]);
        assert_eq!(shell, Path::new("/bin/sh"));
    }

    #[test]
    fn an_exec_runs_through_a_login_shell_that_can_take_its_arguments() {
        let argv = vec!["printf".to_string(), "%s|".into(), "a b".into(), "$HOME".into()];
        let built = |shell: &str| login_command(Path::new(shell), &argv);
        let posix = |shell: &str, name: &str| {
            let mut args: Vec<String> = vec!["-l".into(), "-c".into(), "exec \"$@\"".into(), name.into()];
            args.extend(argv.iter().cloned());
            (PathBuf::from(shell), args)
        };
        for (shell, name) in [("/bin/sh", "sh"), ("/usr/bin/bash", "bash"), ("/bin/zsh", "zsh"), ("/bin/dash", "dash")]
        {
            assert_eq!(built(shell), posix(shell, name), "{shell}");
        }
        let mut fish: Vec<String> = vec!["-l".into(), "-c".into(), "exec $argv".into()];
        fish.extend(argv.iter().cloned());
        assert_eq!(built("/usr/bin/fish"), (PathBuf::from("/usr/bin/fish"), fish));
        // No "$@" in these: the system's sh runs it instead.
        for other in ["/usr/bin/nu", "/bin/tcsh", "/bin/csh", "/opt/elvish", ""] {
            assert_eq!(built(other), posix("/bin/sh", "sh"), "{other}");
        }
    }

    /// Run `argv` through `shell` as an exec does, with a clean environment; its stdout.
    fn run_through(shell: &Path, argv: &[&str]) -> String {
        let argv: Vec<String> = argv.iter().map(|a| a.to_string()).collect();
        let (program, args) = login_command(shell, &argv);
        let out = std::process::Command::new(program)
            .args(args)
            .env_clear()
            .env("HOME", "/nonexistent")
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn arguments_reach_the_command_whole_through_each_shell_here() {
        let argv = ["printf", "%s|", "a b", "$HOME", "*", "'q'"];
        let want = "a b|$HOME|*|'q'|";
        assert_eq!(run_through(Path::new("/bin/sh"), &argv), want);
        assert_eq!(run_through(Path::new("/no/such/csh"), &argv), want, "an unknown shell falls back to /bin/sh");
        // fish only where it is installed.
        for fish in ["/usr/bin/fish", "/usr/local/bin/fish", "/opt/homebrew/bin/fish"] {
            if Path::new(fish).exists() {
                assert_eq!(run_through(Path::new(fish), &argv), want, "{fish}");
            }
        }
    }

    #[test]
    fn programs_are_found_on_the_path_or_by_their_path() {
        let path = OsStr::new("/nonexistent:/bin:/usr/bin");
        let sh = resolve("sh", Path::new("/"), Some(path)).unwrap();
        assert!(sh.ends_with("sh"), "{}", sh.display());
        assert!(
            resolve("no-such-program-here", Path::new("/"), Some(path)).unwrap_err().to_string().contains("on PATH")
        );
        assert!(resolve("./nope", Path::new("/"), Some(path)).unwrap_err().to_string().contains("doesn't exist"));
        assert!(resolve("/", Path::new("/"), Some(path)).unwrap_err().to_string().contains("directory"));
        assert!(resolve("/bin/sh", Path::new("/"), None).is_ok());
    }

    #[test]
    fn the_shell_falls_back_when_shell_isnt_executable() {
        assert_eq!(shell(Some(OsStr::new("/bin/sh"))), PathBuf::from("/bin/sh"));
        assert!(executable(&shell(Some(OsStr::new("/nonexistent/shell")))));
    }
}
