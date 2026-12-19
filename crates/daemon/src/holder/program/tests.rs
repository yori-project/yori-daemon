//! The foreground program's tests: the name a program was started as,
//! interpreters' scripts and their options, the folder, reads bounded in
//! time, and the prober.

use super::interpreter::{Interpreter, framework_name, framework_python, interpreter, script};
use super::slow::{SLOW_READ, Slow};
use super::*;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use yori_proto::Program;

/// How long a test's slow reads are waited for: they must come back,
/// however loaded the machine (the product's [`SLOW_READ`] is 200 ms).
/// A read meant to hang is waited for [`SLOW_READ`] only.
const COMES_BACK: Duration = Duration::from_secs(30);

fn args(list: &[&str]) -> Vec<Vec<u8>> {
    list.iter().map(|a| a.as_bytes().to_vec()).collect()
}

/// The script of `list`, where only these are files.
fn script_of(list: &[&str]) -> Option<String> {
    let args = args(list);
    let kind = interpreter(&args[0]).expect("an interpreter");
    let files = [
        "/home/me/.local/bin/agent",
        "tool.py",
        "x.ts",
        "main.rb",
        "app.js",
        ".env",
        "secret-notes.txt",
        "lib",
        "always",
        "tsconfig.json",
        "w.log",
        "ca.pem",
    ];
    script(kind, &args, |a| files.iter().any(|f| f.as_bytes() == a)).map(|s| String::from_utf8(s).unwrap())
}

#[test]
fn interpreters_are_the_listed_ones_with_or_without_a_version() {
    for (name, kind) in [
        ("node", Some(Interpreter::Node)),
        ("python3", Some(Interpreter::Python)),
        ("python3.12", Some(Interpreter::Python)),
        ("ruby3.3", Some(Interpreter::Ruby)),
        ("bun", Some(Interpreter::Bun)),
        ("deno", Some(Interpreter::Deno)),
        ("python", None),
        ("nodemon", None),
        ("python3-config", None),
        ("vim", None),
    ] {
        assert_eq!(interpreter(name.as_bytes()), kind, "{name}");
    }
    let framework = b"/Library/Frameworks/Python.framework/Versions/3.12/Resources/Python.app/Contents/MacOS/Python";
    assert_eq!(framework_python(framework), Some(Interpreter::Python));
    assert_eq!(framework_python(b"/x/PYTHON.APP/Contents/MacOS/python"), Some(Interpreter::Python));
    assert_eq!(framework_python(b"/usr/bin/python3"), None);
    assert_eq!(framework_python(b"Python"), None);
    // Named as it was run, not as the `Python` it runs itself again as.
    assert_eq!(framework_name(framework).as_deref(), Some(&b"python3.12"[..]));
    let brew = b"/opt/homebrew/Cellar/python@3.14/3.14.6/Frameworks/Python.framework/Versions/3.14/Resources/Python.app/Contents/MacOS/Python";
    assert_eq!(framework_name(brew).as_deref(), Some(&b"python3.14"[..]));
    assert_eq!(framework_name(b"/x/PYTHON.APP/Contents/MacOS/python").as_deref(), Some(&b"python3"[..]));
    assert_eq!(framework_name(b"/usr/bin/python3"), None);
}

#[test]
fn the_script_is_the_first_argument_that_is_no_option_and_names_a_file() {
    let agent = Some("/home/me/.local/bin/agent");
    // A script run by its first line (`#!/usr/bin/env node`).
    assert_eq!(script_of(&["node", "/home/me/.local/bin/agent", "--token", "s3cret"]).as_deref(), agent);
    assert_eq!(script_of(&["node", "--no-warnings", "/home/me/.local/bin/agent"]).as_deref(), agent);
    assert_eq!(script_of(&["python3.12", "-u", "-W", "ignore", "tool.py", "-p", "pw"]).as_deref(), Some("tool.py"));
    assert_eq!(script_of(&["python3", "-Wignore", "-X", "dev", "-Bu", "tool.py"]).as_deref(), Some("tool.py"));
    assert_eq!(script_of(&["node", "--", "/home/me/.local/bin/agent"]).as_deref(), agent);
    assert_eq!(script_of(&["bun", "run", "x.ts"]).as_deref(), Some("x.ts"));
    assert_eq!(script_of(&["deno", "run", "-A", "x.ts"]).as_deref(), Some("x.ts"));
    // Deno's `-r` is `--reload`: no value.
    assert_eq!(script_of(&["deno", "run", "-r", "x.ts"]).as_deref(), Some("x.ts"));
    assert_eq!(script_of(&["ruby", "-I", "lib", "main.rb"]).as_deref(), Some("main.rb"));
    assert_eq!(script_of(&["ruby", "-Ilib", "-rjson", "main.rb"]).as_deref(), Some("main.rb"));
    // Options whose value is a file are never taken for the script.
    assert_eq!(script_of(&["node", "--env-file", ".env", "app.js"]).as_deref(), Some("app.js"));
    assert_eq!(script_of(&["node", "--env-file=.env", "app.js"]).as_deref(), Some("app.js"));
    assert_eq!(script_of(&["bun", "--env-file", ".env", "app.js"]).as_deref(), Some("app.js"));
    assert_eq!(script_of(&["bun", "--cwd", "lib", "app.js"]).as_deref(), Some("app.js"));
    assert_eq!(script_of(&["deno", "run", "--cert", "ca.pem", "x.ts"]).as_deref(), Some("x.ts"));
    assert_eq!(script_of(&["deno", "run", "--allow-read", "--no-check", "x.ts"]).as_deref(), Some("x.ts"));
    assert_eq!(script_of(&["bun", "--hot", "app.js"]).as_deref(), Some("app.js"));
    // A value after `=` is part of its option, known or not.
    assert_eq!(script_of(&["node", "--redirect-warnings=w.log", "app.js"]).as_deref(), Some("app.js"));
    for value in ["-C", "--conditions", "--input-type", "--title", "--watch-path", "-r", "--require", "--import"] {
        assert_eq!(script_of(&["node", value, "secret-notes.txt", "app.js"]).as_deref(), Some("app.js"), "{value}");
    }
}

#[test]
fn code_modules_stdin_and_anything_not_a_file_are_never_a_script() {
    for list in [
        &["python3", "-c", "import os; print('s3cret')"][..],
        &["python3", "-m", "http.server"],
        &["node", "-e", "console.log('s3cret')"],
        &["node", "-p", "1+1"],
        &["ruby", "-e", "puts 1"],
        &["node", "-"],
        &["node"],
        &["python3", "s3cret"],
        &["deno", "eval", "1"],
        // Joined to the code or module, clustered, or after `=`: the
        // file after it is an argument of that code, never a script.
        &["python3", "-cimport sys; print(open(sys.argv[1]).read())", "secret-notes.txt"],
        &["python3", "-mhttp.server", "secret-notes.txt"],
        &["python3", "-Ic", "print(1)", "secret-notes.txt"],
        &["python3", "-Bm", "pydoc", "secret-notes.txt"],
        &["ruby", "-ne", "print", "secret-notes.txt"],
        &["ruby", "-eputs 1", "secret-notes.txt"],
        &["node", "-econsole.log(1)", "secret-notes.txt"],
        &["node", "--eval=require('fs').readFileSync(process.argv[1])", "secret-notes.txt"],
        &["node", "--print=1", "secret-notes.txt"],
        &["bun", "--eval", "1", "secret-notes.txt"],
        &["bun", "-pe", "1", "secret-notes.txt"],
        // An option it doesn't know, without `=`: its value may come
        // next, so nothing after it is taken for the script.
        &["python3", "--check-hash-based-pycs", "always", "tool.py"],
        &["bun", "--tsconfig-override", "tsconfig.json", "app.js"],
        &["node", "--env-file-if-exists", ".env", "app.js"],
        &["node", "--redirect-warnings", "w.log", "app.js"],
        &["deno", "run", "--some-new-flag", "x.ts"],
        &["node", "--some-new-flag", "app.js"],
    ] {
        assert_eq!(script_of(list), None, "{list:?}");
    }
}

#[test]
fn the_name_is_what_it_was_started_as_made_whole_when_the_kernel_cut_it() {
    let none = || None;
    // vim run through a link to vim.basic is still vim.
    assert_eq!(started_as(b"vim", Some(b"vim.basic"), none), Some(b"vim".to_vec()));
    // 15 bytes may be cut: made whole as far as the executable's name goes.
    let cut = b"a-very-long-pro";
    assert_eq!(started_as(cut, Some(b"a-very-long-program"), none), Some(b"a-very-long-program".to_vec()));
    let argv0 = || Some(b"/opt/bin/a-very-long-program-name --token s3cret".to_vec());
    assert_eq!(started_as(cut, Some(b"a-very-long-program-name"), argv0), Some(b"a-very-long-program-name".to_vec()));
    // argv[0] where it stops short of the executable's name (started as).
    let shorter = || Some(b"/usr/bin/a-very-long-program".to_vec());
    assert_eq!(started_as(cut, Some(b"a-very-long-program.bin"), shorter), Some(b"a-very-long-program".to_vec()));
    // argv[0] is the program's to set (`exec -a`): never past the
    // executable's own name.
    let secret = || Some(b"a-very-long-program-python3-S3CRET".to_vec());
    assert_eq!(
        started_as(cut, Some(b"a-very-long-program-python3"), secret),
        Some(b"a-very-long-program-python3".to_vec())
    );
    let link = || Some(b"/usr/bin/a-very-long-pro-gram".to_vec());
    assert_eq!(started_as(cut, Some(b"a-very-long-pro-v2"), link), Some(b"a-very-long-pro-v2".to_vec()));
    // With no executable to bound it (or one named otherwise), the cut
    // name as it is.
    assert_eq!(started_as(cut, Some(b"2.0.1"), argv0), Some(cut.to_vec()));
    assert_eq!(started_as(cut, None, || Some(b"a-very-long-pro-S3CRET".to_vec())), Some(cut.to_vec()));
    // A login shell's `-zsh`.
    assert_eq!(started_as(b"zsh", Some(b"zsh"), none), Some(b"zsh".to_vec()));
    assert_eq!(started_as(b"", Some(b"zsh"), none), Some(b"zsh".to_vec()));
    assert_eq!(started_as(b"", None, none), None);
}

#[test]
fn a_title_a_program_gave_itself_never_brings_its_arguments() {
    let none = || None;
    // npm sets its title (and so its command name) to its arguments.
    assert_eq!(started_as(b"npm login --pas", Some(b"node"), none), Some(b"npm".to_vec()));
    assert_eq!(started_as(b"npm", Some(b"node"), none), Some(b"npm".to_vec()));
    // A title written over argv[0]: its first word, then its file name.
    let titled = || Some(b"npm install --token=abc/def".to_vec());
    assert_eq!(started_as(b"npm-install-mor", Some(b"npm-install-more"), titled), Some(b"npm-install-more".to_vec()));
    let exe = Some(&b"a-very-long-program-name"[..]);
    let path = || Some(b"/opt/a-very-long-program-name x/y --token=s3cret/z".to_vec());
    assert_eq!(started_as(b"a-very-long-pro", exe, path), Some(b"a-very-long-program-name".to_vec()));
    let tail = || Some(b"a-very-long-pro --key=a/a-very-long-program".to_vec());
    assert_eq!(started_as(b"a-very-long-pro", exe, tail), Some(b"a-very-long-pro".to_vec()));
    assert_eq!(started_as(b" spaced", Some(b"zsh"), none), Some(b"zsh".to_vec()));
}

#[test]
fn the_name_run_by_is_argv0s_file_name_never_its_arguments() {
    let run = |a: &str| run_by(a.as_bytes()).map(|n| String::from_utf8(n).unwrap());
    assert_eq!(run("/Users/me/.local/bin/claude").as_deref(), Some("claude"));
    assert_eq!(run("claude").as_deref(), Some("claude"));
    assert_eq!(run("/bin/sh").as_deref(), Some("sh"));
    // A login shell.
    assert_eq!(run("-zsh").as_deref(), Some("zsh"));
    // A title written over argv[0] (npm's): its first word only.
    assert_eq!(run("npm login --password=s3cret/x").as_deref(), Some("npm"));
    assert_eq!(run("/opt/tool x/y --token=s3cret/z").as_deref(), Some("tool"));
    for nothing in ["", "-", "/", "/usr/bin/", " leading"] {
        assert_eq!(run(nothing), None, "{nothing:?}");
    }
}

#[test]
fn names_are_bounded_text_without_control_or_bidi_characters() {
    assert_eq!(clean(b"vim").as_deref(), Some("vim"));
    assert_eq!(clean(b"\x1b]2;x\x07").as_deref(), Some("?]2;x?"));
    assert_eq!(clean("a\u{202e}b".as_bytes()).as_deref(), Some("a?b"));
    assert_eq!(clean(b"caf\xc3\xa9").as_deref(), Some("café"));
    assert_eq!(clean(b"\xff").as_deref(), Some("\u{fffd}"));
    assert_eq!(clean(b""), None);
    let long = "é".repeat(200);
    let cut = clean(long.as_bytes()).unwrap();
    assert!(cut.len() <= yori_proto::MAX_PROGRAM_NAME && cut.chars().all(|c| c == 'é'), "{}", cut.len());
    assert_eq!(file_name(b"/usr/bin/python3.12"), b"python3.12");
    assert_eq!(file_name(b"agent"), b"agent");
    assert_eq!(split_nul(b"node\0/x/agent\0--t\0"), args(&["node", "/x/agent", "--t"]));
    assert!(split_nul(b"").is_empty());
}

#[test]
fn a_skipped_slow_read_keeps_what_the_same_process_was_last_seen_running() {
    let me = std::process::id();
    // SAFETY: getsid(0) is this process's session; no memory effects.
    let session = u32::try_from(unsafe { libc::getsid(0) }).unwrap();
    let slow = Slow::waiting(COMES_BACK);
    let fresh = read(session, me, &slow, None).expect("this process");
    // The test binary's long name (`yori_daemon-<hash>`) is one the
    // kernel may have cut, so reading it reads argv[0], a slow read.
    assert!(fresh.program.name.len() >= MAYBE_CUT, "{fresh:?}");
    // Its slow thread hung: what was seen of this same process stays.
    let (go, wait) = mpsc::channel::<()>();
    assert_eq!(slow.run_within(move || wait.recv().is_ok(), SLOW_READ), None);
    let script = Program { name: fresh.program.name.clone(), script: Some("agent".into()) };
    let last = Seen { image: fresh.image.clone(), program: script.clone() };
    assert_eq!(read(session, me, &slow, Some(&last)).map(|s| s.program), Some(script));
    // Another process (another image): never another's program.
    let other = Seen { image: Image { started: Some(1), ..fresh.image.clone() }, ..last };
    assert_eq!(read(session, me, &slow, Some(&other)).map(|s| s.program), Some(fresh.program.clone()));
    go.send(()).unwrap();
}

#[test]
fn a_slow_read_is_given_up_and_none_is_made_until_it_is_done() {
    let slow = Slow::waiting(COMES_BACK);
    assert_eq!(slow.run(|| 7), Some(7));
    let (go, wait) = mpsc::channel::<()>();
    assert_eq!(slow.run_within(move || wait.recv().is_ok(), SLOW_READ), None, "a read that hangs is given up");
    assert_eq!(slow.run(|| 8), None, "and none is made while it hangs");
    go.send(()).unwrap();
    let deadline = Instant::now() + COMES_BACK;
    while slow.run(|| 9) != Some(9) {
        assert!(Instant::now() < deadline, "reads never came back");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A scratch folder for one test, removed on drop.
pub(super) struct Scratch(pub(super) std::path::PathBuf);

impl Scratch {
    pub(super) fn new(what: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("yori-program-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir.canonicalize().unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A child of this process (so in its session) running `program`
/// with `args` in `folder`, killed on drop.
struct Child(std::process::Child);

impl Child {
    /// Starts `program` with `args` in `folder`.
    fn start(program: &std::path::Path, args: &[&str], folder: &std::path::Path) -> Child {
        Child::spawned(std::process::Command::new(program).args(args).current_dir(folder))
    }

    /// bash, reached through `program` (a copy of it, or a link to one),
    /// in `folder`, once it has run a line it was given: its exec is over
    /// by then, and it stays until it is killed. `spawn` comes back as soon
    /// as the exec has replaced the child's memory, and the kernel names
    /// the process after the file it runs only later in the exec: read
    /// sooner, it may still have this test's name. bash runs under any
    /// name, where a multicall build's `sleep` or `cat` (as some systems
    /// ship) refuses a name not its own and exits at once.
    fn answering(program: &std::path::Path, folder: &std::path::Path) -> Child {
        use std::io::{Read as _, Write as _};
        use std::process::Stdio;
        let mut child = Child::spawned(
            std::process::Command::new(program).current_dir(folder).stdin(Stdio::piped()).stdout(Stdio::piped()),
        );
        child.0.stdin.as_mut().unwrap().write_all(b"echo here\n").unwrap();
        let mut said = [0; 5];
        child.0.stdout.as_mut().unwrap().read_exact(&mut said).unwrap();
        assert_eq!(&said, b"here\n", "bash runs the line it reads");
        child
    }

    /// Starts `command`, trying again for a moment while its program is
    /// busy (`ETXTBSY`): a file just copied for a test can still be held
    /// open for writing by a child another test forked meanwhile, until
    /// that child's own exec closes it.
    fn spawned(command: &mut std::process::Command) -> Child {
        let mut tries = 0;
        loop {
            match command.spawn() {
                Ok(child) => return Child(child),
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 100 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("couldn't start {:?}: {e}", command.get_program()),
            }
        }
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn this_session() -> u32 {
    // SAFETY: getsid(0) is this process's session; no memory effects.
    u32::try_from(unsafe { libc::getsid(0) }).unwrap()
}

/// An install that links
/// `~/.local/bin/claude` to `…/versions/2.1.319` runs as `claude` on
/// either system (macOS's kernel names a process after the file a
/// link leads to; Linux's after the link).
#[test]
fn a_program_reached_through_a_link_is_named_after_the_link() {
    let scratch = Scratch::new("link");
    let versions = scratch.0.join("versions");
    std::fs::create_dir(&versions).unwrap();
    let target = versions.join("2.1.319");
    std::fs::copy("/bin/bash", &target).unwrap();
    let link = scratch.0.join("claude");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let child = Child::answering(&link, &scratch.0);
    let slow = Slow::waiting(COMES_BACK);
    let seen = read(this_session(), child.pid(), &slow, None).expect("the child, in this session");
    assert_eq!(seen.program, Program { name: "claude".into(), script: None });
}

/// The folder a process is in, as
/// the system says, for a terminal whose program reports none.
#[test]
fn a_processs_folder_is_read_and_nothing_outside_its_session_is() {
    let scratch = Scratch::new("folder");
    let child = Child::start(std::path::Path::new("/bin/sleep"), &["30"], &scratch.0);
    let session = this_session();
    assert_eq!(folder_of(session, child.pid()), scratch.0.to_str().map(String::from));
    assert_eq!(folder_of(session.wrapping_add(1), child.pid()), None, "another session's folder is never read");
}

#[test]
fn this_processs_own_name_is_read_and_nothing_outside_its_session_is() {
    let me = std::process::id();
    // SAFETY: getsid(0) is this process's session; no memory effects.
    let session = u32::try_from(unsafe { libc::getsid(0) }).unwrap();
    let slow = Slow::waiting(COMES_BACK);
    let mine = read(session, me, &slow, None).expect("this process, in its own session");
    assert!(!mine.program.name.is_empty());
    assert_eq!(read(session.wrapping_add(1), me, &slow, None), None, "another session's program is never read");
}

/// A writer still runs while a process of its number
/// that started when it did is there; one of the same number that
/// started at another time is another process.
#[test]
fn a_writer_runs_while_its_process_is_the_one_that_started_then() {
    use crate::agent::Writer;
    let me = std::process::id();
    let started = os::started(me);
    assert!(started.is_some());
    assert!(still_runs(Writer { pid: me, started }));
    assert!(still_there(Writer { pid: me, started }));
    assert!(!still_runs(Writer { pid: me, started: started.map(|s| s + 1) }), "the number used again");
    // No process has the largest number a pid can be.
    let none = Writer { pid: libc::pid_t::MAX as u32, started: None };
    assert!(!still_runs(none) && !still_there(none));
    assert!(!still_there(Writer { pid: 0, started: None }), "never a process group");
}
