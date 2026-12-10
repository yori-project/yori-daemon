//! Running git for the daemon's own reads and removals of worktrees: one
//! command in one folder, its output whole. A read is bounded in time, ends
//! with whoever waits for it and is one of a few running at once ([`Reads`]); a
//! change runs to its end.

use anyhow::{Context as _, Result, bail};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::sync::Semaphore;

/// The git every daemon runs: the one on its own `PATH`.
pub(super) const GIT: &str = "git";

/// How long one read may take: a status of a very large working tree is
/// seconds; past this the worktree is said to be unreadable.
pub(super) const READ_TIME: Duration = Duration::from_secs(30);

/// What git inherits from a daemon started inside a git command (a hook,
/// a rebase's step) that would point every repository at that one.
const INHERITED: [&str; 4] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"];

/// Before every command: a repository's
/// own config may name a program as its file system monitor, which a
/// status or a diff would run. The daemon reads every repository under
/// the home, one unpacked from a download too, so it never does.
const NO_MONITOR: [&str; 2] = ["-c", "core.fsmonitor=false"];

/// One git command's end.
#[derive(Debug)]
pub(crate) struct Ran {
    /// It exited with 0.
    pub ok: bool,
    /// What it wrote to its output.
    pub stdout: Vec<u8>,
    /// What it wrote to its error output.
    pub stderr: String,
}

impl Ran {
    /// Its output as text, without the white space around it.
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_string()
    }

    /// Why it failed, in git's words: its first line that isn't a hint,
    /// without the `fatal:` or `error:` before it.
    pub(crate) fn words(&self) -> String {
        let line = self.stderr.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with("hint:"));
        let line = line.unwrap_or("git failed without saying why");
        ["fatal: ", "error: "].iter().find_map(|label| line.strip_prefix(label)).unwrap_or(line).to_string()
    }

    /// It failed because this git doesn't know an option it was given: a
    /// git older than the daemon needs.
    pub(crate) fn met_an_unknown_option(&self) -> bool {
        !self.ok && ["unknown option", "unknown switch"].iter().any(|said| self.stderr.contains(said))
    }
}

/// Git can't do what the daemon needs on this machine, whatever the
/// repository: it couldn't be started, or it is too old.
#[derive(Debug)]
pub(crate) struct CantRun(String);

impl CantRun {
    /// This machine's git is older than listing worktrees needs.
    pub(crate) fn too_old() -> CantRun {
        CantRun("it is too old to list worktrees (git 2.36 or newer is needed)".into())
    }
}

impl std::fmt::Display for CantRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "can't run git on this machine: {}", self.0)
    }
}

impl std::error::Error for CantRun {}

/// One answer's reads: at most so many git processes at a time, whatever
/// asks for them (a repository, each of its worktrees, each fact of one).
pub(crate) struct Reads {
    program: String,
    running: Semaphore,
}

impl Reads {
    /// Reads that run at most `at_once` git processes at a time.
    pub(crate) fn new(at_once: usize) -> Reads {
        Reads { program: GIT.into(), running: Semaphore::new(at_once) }
    }

    /// Run the read `git <args>` in `folder`, once one of this answer's
    /// processes may start: optional locks are off, so it never rewrites
    /// an index under a program working there; it may take [`READ_TIME`]
    /// from its start, and is ended if whoever waits for it goes. An
    /// error only when git couldn't be run ([`CantRun`]) or took too
    /// long: one that ran and failed is [`Ran`] with `ok` false.
    pub(crate) async fn git(&self, folder: &Path, args: &[&str]) -> Result<Ran> {
        let _running = self.running.acquire().await.context("the reads were closed")?;
        run(&self.program, Some(READ_TIME), folder, args).await
    }

    /// As [`Reads::git`], for a read that must succeed: its output as
    /// text, or git's words as the error.
    pub(crate) async fn git_said(&self, folder: &Path, args: &[&str]) -> Result<String> {
        let ran = self.git(folder, args).await?;
        if !ran.ok {
            bail!("{}", ran.words());
        }
        Ok(ran.text())
    }
}

/// Run `program <args>` in `folder`. With a `limit` it is a read: ended
/// at the limit, and when the caller stops waiting. With none it is a
/// change, which runs to its end whatever becomes of the caller: one
/// ended halfway would leave a worktree half removed.
pub(super) async fn run(program: &str, limit: Option<Duration>, folder: &Path, args: &[&str]) -> Result<Ran> {
    let mut command = tokio::process::Command::from(crate::platform::command::new(program));
    // Named with `-C`, not as the command's own folder: one that is gone
    // is then git's failure to tell, never taken for git being missing.
    command.args(NO_MONITOR).arg("-C").arg(folder).args(args);
    command.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C");
    for name in INHERITED {
        command.env_remove(name);
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(limit.is_some());
    let child = command.spawn().map_err(|e| CantRun(e.to_string()))?;
    let output = match limit {
        None => child.wait_with_output().await,
        Some(limit) => match tokio::time::timeout(limit, child.wait_with_output()).await {
            Ok(output) => output,
            Err(_) => bail!("git took over {} s", limit.as_secs_f32()),
        },
    };
    let output = output.context("waiting for git")?;
    Ok(Ran {
        ok: output.status.success(),
        stdout: output.stdout,
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::scratch::Scratch;
    use crate::worktrees::until::until;

    fn failed(stderr: &str) -> Ran {
        Ran { ok: false, stdout: Vec::new(), stderr: stderr.into() }
    }

    #[test]
    fn gits_words_are_its_first_line_without_its_label_or_hints() {
        let refusal = "fatal: '/w' contains modified or untracked files, use --force to delete it\n";
        assert_eq!(failed(refusal).words(), "'/w' contains modified or untracked files, use --force to delete it");
        let kept = "hint: unrelated\nerror: the branch 'f' is not fully merged\nhint: If you are sure, run -D\n";
        assert_eq!(failed(kept).words(), "the branch 'f' is not fully merged");
        assert_eq!(failed("plain words\nmore").words(), "plain words");
        assert_eq!(failed("\n").words(), "git failed without saying why");
    }

    #[test]
    fn an_older_gits_complaint_about_an_option_is_told_from_any_other_failure() {
        assert!(failed("error: unknown switch `z'\nusage: git worktree list [<options>]\n").met_an_unknown_option());
        assert!(failed("error: unknown option `path-format=absolute'\n").met_an_unknown_option());
        assert!(
            !failed("fatal: not a git repository (or any of the parent directories): .git\n").met_an_unknown_option()
        );
        assert!(CantRun::too_old().to_string().starts_with("can't run git on this machine: it is too old"));
    }

    #[tokio::test]
    async fn a_git_that_cant_be_started_is_told_apart_from_one_that_fails() {
        let Err(missing) = run("/nowhere/no-such-git", Some(READ_TIME), Path::new("/"), &["status"]).await else {
            panic!("it ran")
        };
        assert!(missing.is::<CantRun>(), "{missing:#}");
        assert!(missing.to_string().starts_with("can't run git on this machine: "), "{missing:#}");
        // Git itself failing (no repository at a folder that isn't there) is its answer.
        let ran = Reads::new(1).git(Path::new("/nowhere/at/all"), &["status"]).await.unwrap();
        assert!(!ran.ok && !ran.words().is_empty());
    }

    #[tokio::test]
    async fn reads_run_four_git_processes_at_once_however_many_are_asked_for() {
        let scratch = Scratch::new();
        // Stands in for a git that takes a while: it says when it starts
        // and when it ends.
        let script = "cd \"$4\" && echo start >> ran && sleep 0.2 && echo end >> ran\n";
        let slow = scratch.program("slow-git", script).display().to_string();
        let reads = Reads { program: slow, running: Semaphore::new(4) };
        let asked = (0..12).map(|_| reads.git(scratch.path(), &[]));
        for ran in futures_util::future::join_all(asked).await {
            assert!(ran.unwrap().ok);
        }
        let ran = std::fs::read_to_string(scratch.path().join("ran")).unwrap();
        let (mut running, mut most) = (0, 0);
        for line in ran.lines() {
            running += if line == "start" { 1 } else { -1 };
            most = most.max(running);
        }
        assert_eq!((ran.lines().count(), most), (24, 4));
    }

    #[tokio::test]
    async fn a_read_ends_at_its_limit_and_with_its_caller_and_a_change_runs_to_its_end() {
        let scratch = Scratch::new();
        // Stands in for a git that takes a while: it says which process
        // it is (all at once, as it may be ended as soon as it has), and
        // when it is done.
        let script = "cd \"$4\" && echo $$ > \"$5.tmp\" && mv \"$5.tmp\" \"$5.pid\" && sleep 1 && echo done > \"$5\"\n";
        let slow = scratch.program("slow-git", script).display().to_string();
        let (folder, at) = (scratch.path().to_path_buf(), |name: &str| scratch.path().join(name));
        let late = run(&slow, Some(Duration::from_millis(50)), &folder, &["late"]).await.unwrap_err();
        assert_eq!(late.to_string(), "git took over 0.05 s");

        // Whoever waits for each goes while it runs.
        for (name, limit) in [("read", Some(READ_TIME)), ("change", None)] {
            let (slow, folder) = (slow.clone(), folder.clone());
            let waiting = tokio::spawn(async move { run(&slow, limit, &folder, &[name]).await.map(|_| ()) });
            until("it never began", || at(&format!("{name}.pid")).exists()).await;
            waiting.abort();
        }
        // The change still gets to its end; the read's process is gone
        // before it does, and the one past its limit never got there.
        until("the change was ended with its caller", || at("change").exists()).await;
        let read: i32 = std::fs::read_to_string(at("read.pid")).unwrap().trim().parse().unwrap();
        // SAFETY: signal 0 sends nothing: it only asks whether the process is there.
        until("the read outlived its caller", || unsafe { libc::kill(read, 0) } != 0).await;
        assert!(!at("read").exists() && !at("late").exists());
    }

    /// Git, and the hooks it runs, get SIGINT unblocked even from a daemon
    /// that blocks it in every thread: a stand-in git, run from a thread
    /// that blocks it, says it isn't blocked. A perl script, as a shell
    /// clears its mask as it starts and could never tell.
    #[test]
    fn git_gets_sigint_unblocked_though_the_daemon_blocks_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = Scratch::new();
        let probe = "#!/usr/bin/perl\nuse POSIX qw(sigprocmask SIG_BLOCK SIGINT);\nmy $old = POSIX::SigSet->new;\n\
                     sigprocmask(SIG_BLOCK, POSIX::SigSet->new, $old) or die \"sigprocmask: $!\";\n\
                     print $old->ismember(SIGINT) ? \"blocked\" : \"unblocked\";\n";
        let git = scratch.file("mask-git", probe);
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (git, folder) = (git.display().to_string(), scratch.path().to_path_buf());
        let ran = std::thread::spawn(move || {
            let mut sigint = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
            // SAFETY: a set made empty, given SIGINT, and blocked in this
            // thread alone.
            unsafe {
                libc::sigemptyset(sigint.as_mut_ptr());
                libc::sigaddset(sigint.as_mut_ptr(), libc::SIGINT);
                assert_eq!(libc::pthread_sigmask(libc::SIG_BLOCK, sigint.as_ptr(), std::ptr::null_mut()), 0);
            }
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(run(&git, Some(READ_TIME), &folder, &[])).unwrap()
        });
        let ran = ran.join().unwrap();
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "unblocked", "{}", ran.stderr);
    }
}
