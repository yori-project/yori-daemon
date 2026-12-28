use super::*;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yori-shell-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const NO_ARGS: [OsString; 0] = [];

fn env_of(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect()
}

fn get<'a>(env: &'a [(OsString, OsString)], key: &str) -> Option<&'a str> {
    env.iter().rev().find(|(k, _)| k == key).and_then(|(_, v)| v.to_str())
}

#[test]
fn zsh_and_bash_default_shells_get_integration_and_strip_handoff_vars() {
    let mut env =
        env_of(&[("HOME", "/home/a"), ("YORI_ZSH_DIR", "/yori/shell/zsh"), ("YORI_BASH_RC", "/yori/init.bash")]);
    assert_eq!(apply_shell_env(&mut env, Path::new("/bin/zsh"), true), NO_ARGS);
    assert_eq!(get(&env, "ZDOTDIR"), Some("/yori/shell/zsh"));
    assert_eq!(get(&env, "YORI_ORIG_ZDOTDIR"), None);
    assert_eq!(get(&env, "YORI_ZSH_DIR"), None);
    assert_eq!(get(&env, "YORI_BASH_RC"), None);

    let mut with_orig = env_of(&[("HOME", "/home/a"), ("ZDOTDIR", "/custom/zsh"), ("YORI_ZSH_DIR", "/yori/shell/zsh")]);
    assert_eq!(apply_shell_env(&mut with_orig, Path::new("/usr/bin/zsh"), true), NO_ARGS);
    assert_eq!(get(&with_orig, "ZDOTDIR"), Some("/yori/shell/zsh"));
    assert_eq!(get(&with_orig, "YORI_ORIG_ZDOTDIR"), Some("/custom/zsh"));

    let mut bash =
        env_of(&[("HOME", "/home/a"), ("YORI_ZSH_DIR", "/yori/shell/zsh"), ("YORI_BASH_RC", "/yori/init.bash")]);
    assert_eq!(apply_shell_env(&mut bash, Path::new("/bin/bash"), true), ["--rcfile", "/yori/init.bash", "-i"]);
    assert_eq!(get(&bash, "YORI_ZSH_DIR"), None);
    assert_eq!(get(&bash, "YORI_BASH_RC"), None);
}

#[test]
fn non_integrated_shells_explicit_commands_and_opt_out_leave_env_alone() {
    for (shell, default_shell, extra) in [
        ("/bin/sh", true, None),
        ("/bin/zsh", false, None),
        ("/bin/bash", false, None),
        ("/bin/zsh", true, Some(("YORI_SHELL_INTEGRATION", "0"))),
        ("/bin/bash", true, Some(("YORI_SHELL_INTEGRATION", "0"))),
        ("/usr/bin/fish", false, None),
        ("/usr/bin/fish", true, Some(("YORI_SHELL_INTEGRATION", "0"))),
    ] {
        let mut pairs =
            vec![("ZDOTDIR", "/keep"), ("YORI_ZSH_DIR", "/yori/shell/zsh"), ("YORI_BASH_RC", "/yori/init.bash")];
        if let Some(pair) = extra {
            pairs.push(pair);
        }
        let mut env = env_of(&pairs);
        assert_eq!(
            apply_shell_env(&mut env, Path::new(shell), default_shell),
            NO_ARGS,
            "{shell} default={default_shell}"
        );
        assert_eq!(get(&env, "ZDOTDIR"), Some("/keep"), "{shell} default={default_shell}");
        assert_eq!(get(&env, "YORI_ORIG_ZDOTDIR"), None);
        assert_eq!(get(&env, "YORI_ZSH_DIR"), None);
        assert_eq!(get(&env, "YORI_BASH_RC"), None);
    }
}

#[test]
fn ensure_shell_scripts_write_and_are_idempotent() {
    let home = Scratch::new("idempotent");
    let zsh_dir = ensure_zsh_dir(home.path()).unwrap();
    assert_eq!(std::fs::read_to_string(zsh_dir.join(".zshenv")).unwrap(), ZSHENV);
    assert_eq!(std::fs::read_to_string(zsh_dir.join("shift-select.zsh")).unwrap(), SHIFT_SELECT);
    assert_eq!(std::fs::read_to_string(zsh_dir.join("prompt-marks.zsh")).unwrap(), ZSH_PROMPT_MARKS);
    assert_eq!(ensure_zsh_dir(home.path()).unwrap(), zsh_dir);

    let bash_rc = ensure_bash_rc(home.path()).unwrap();
    assert_eq!(std::fs::read_to_string(&bash_rc).unwrap(), BASH_INIT);
    assert_eq!(ensure_bash_rc(home.path()).unwrap(), bash_rc);
}

#[test]
fn shift_select_and_osc_133_work_in_real_zsh() {
    let Some(zsh) = ["/usr/bin/zsh", "/bin/zsh"].into_iter().find(|p| Path::new(p).is_file()) else {
        return;
    };
    let tmp = Scratch::new("real-zsh");
    let yori_dir = ensure_zsh_dir(tmp.path()).unwrap();
    let home = tmp.path().join("user-home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join(".zshrc"), "PS1='P> '\nbindkey -e\n").unwrap();

    let out = run_zsh_pty(zsh, &home, &yori_dir, &[b"echo one two three", b"\x1b[1;4D", b"\x1b[1;4D", b"\x7f", b"\r"]);
    assert!(out.contains("\x1b]133;C\x07one\r\n"), "expected two words deleted after OSC 133;C, got:\n{out:?}");
    assert!(out.contains("\x1b]133;D;0\x07"), "expected OSC 133;D;0 in zsh output, got:\n{out:?}");
    assert!(out.contains("\x1b]133;A\x07P> \x1b]133;B\x07"), "expected wrapped prompt in zsh output, got:\n{out:?}");

    let out = run_zsh_pty(zsh, &home, &yori_dir, &[b"echo one two", b"\x1b[1;4D", b"ZZZ", b"\r"]);
    assert!(out.contains("\x1b]133;C\x07one ZZZ\r\n"), "expected selected word replaced, got:\n{out:?}");

    let out = run_zsh_pty(zsh, &home, &yori_dir, &[b"echo one two", b"\x1b[1;4D", b"\x1b[1;4C", b"\x7f", b"\r"]);
    assert!(out.contains("\x1b]133;C\x07one tw\r\n"), "expected empty selection to exit cleanly, got:\n{out:?}");

    let out = run_zsh_pty(zsh, &home, &yori_dir, &[b"echo \"Z=[${ZDOTDIR-UNSET}]\"\r"]);
    assert!(out.contains("Z=[UNSET]"), "expected ZDOTDIR restored to unset, got:\n{out}");
}

#[test]
fn osc_133_and_profile_loading_work_in_real_bash() {
    let Some(bash) = ["/usr/bin/bash", "/bin/bash"].into_iter().find(|p| Path::new(p).is_file()) else {
        return;
    };
    let tmp = Scratch::new("real-bash");
    let bash_rc = ensure_bash_rc(tmp.path()).unwrap();
    let home = tmp.path().join("user-home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join(".bash_profile"), "export USER_PROF=loaded\nPS1='B> '\n").unwrap();

    let (initial, after) = run_bash_pty(bash, &home, &bash_rc, &[b"echo \"PROF=$USER_PROF\"\r"]);
    assert!(initial.contains("\x1b]133;A\x07B> \x1b]133;B\x07"), "initial prompt wrapped, got:\n{initial:?}");
    assert!(after.contains("PROF=loaded"), "expected .bash_profile sourced, got:\n{after:?}");
    assert!(after.contains("\x1b]133;C\x07"), "expected OSC 133;C, got:\n{after:?}");
    assert!(after.contains("\x1b]133;D;0\x07"), "expected OSC 133;D;0, got:\n{after:?}");
    assert!(after.contains("\x1b]133;A\x07B> \x1b]133;B\x07"), "next prompt wrapped, got:\n{after:?}");
}

/// Startup files that rebuild `PATH`, add to it, or leave it alone.
const PATH_FILES: [&str; 3] = ["PATH=/usr/bin:/bin", "PATH=/opt/first:$PATH", ""];
const SAY_PATH: &[u8] = b"echo \"P=[$PATH]\"\r";

#[test]
fn a_zsh_prompt_has_yoris_programs_first_whatever_startup_files_did() {
    let Some(zsh) = ["/usr/bin/zsh", "/bin/zsh"].into_iter().find(|p| Path::new(p).is_file()) else {
        return;
    };
    let tmp = Scratch::new("zsh-path");
    let yori_dir = ensure_zsh_dir(tmp.path()).unwrap();
    for file in PATH_FILES {
        // ksh_arrays changes what `$path` means to code that doesn't guard against it.
        std::fs::write(tmp.path().join(".zshrc"), format!("PS1='P> '\nsetopt ksh_arrays\n{file}\n")).unwrap();
        let mut cmd = zsh_command(zsh, tmp.path(), &yori_dir);
        cmd.env("YORI_PROGRAMS", "/h/bin");
        cmd.env("PATH", "/h/bin:/usr/bin:/bin");
        let out = run_shell_pty(cmd, "P> ", &[SAY_PATH]).1;
        assert_eq!(out.matches("P=[/h/bin:").count(), 1, "{file:?}:\n{out}");
        assert!(!out.contains(":/h/bin"), "{file:?}: only once in it:\n{out}");
    }
}

#[test]
fn a_bash_prompt_has_yoris_programs_first_whatever_startup_files_did() {
    let tmp = Scratch::new("bash-path");
    let bash_rc = ensure_bash_rc(tmp.path()).unwrap();
    for bash in ["/bin/bash", "/usr/bin/bash", "/opt/homebrew/bin/bash"].into_iter().filter(|p| Path::new(p).is_file())
    {
        for file in PATH_FILES {
            std::fs::write(tmp.path().join(".bash_profile"), format!("PS1='B> '\n{file}\n")).unwrap();
            let mut cmd = bash_command(bash, tmp.path(), &bash_rc);
            cmd.env("YORI_PROGRAMS", "/h/bin");
            cmd.env("PATH", "/h/bin:/usr/bin:/bin");
            let out = run_shell_pty(cmd, "B> ", &[SAY_PATH]).1;
            assert_eq!(out.matches("P=[/h/bin:").count(), 1, "{bash} {file:?}:\n{out}");
            assert!(!out.contains(":/h/bin"), "{bash} {file:?}: only once in it:\n{out}");
        }
    }
}

/// fish only where it is installed.
#[test]
fn a_fish_shell_has_yoris_programs_first_after_its_configuration() {
    for fish in ["/usr/bin/fish", "/usr/local/bin/fish", "/opt/homebrew/bin/fish"] {
        if !Path::new(fish).is_file() {
            continue;
        }
        let tmp = Scratch::new("fish-path");
        std::fs::create_dir_all(tmp.path().join(".config/fish")).unwrap();
        std::fs::write(tmp.path().join(".config/fish/config.fish"), "set -gx PATH /usr/bin /bin\n").unwrap();
        let mut env = env_of(&[]);
        let args = apply_shell_env(&mut env, Path::new(fish), true);
        let out = std::process::Command::new(fish)
            .args(args)
            .args(["-c", "string join : $PATH"])
            .env_clear()
            .env("HOME", tmp.path())
            .env("PATH", "/usr/bin:/bin")
            .env("YORI_PROGRAMS", "/h/bin")
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("/h/bin:"), "{out:?}");
    }
}

fn run_zsh_pty(zsh: &str, home: &Path, yori_dir: &Path, chunks: &[&[u8]]) -> String {
    run_shell_pty(zsh_command(zsh, home, yori_dir), "P> ", chunks).1
}

fn zsh_command(zsh: &str, home: &Path, yori_dir: &Path) -> portable_pty::CommandBuilder {
    let mut cmd = portable_pty::CommandBuilder::new(zsh);
    cmd.args(["-l", "-i"]);
    cmd.env_clear();
    cmd.env("TERM", "xterm-256color");
    cmd.env("HOME", home);
    cmd.env("ZDOTDIR", yori_dir);
    cmd.env("PATH", "/usr/bin:/bin");
    cmd
}

fn run_bash_pty(bash: &str, home: &Path, bash_rc: &Path, chunks: &[&[u8]]) -> (String, String) {
    run_shell_pty(bash_command(bash, home, bash_rc), "B> ", chunks)
}

fn bash_command(bash: &str, home: &Path, bash_rc: &Path) -> portable_pty::CommandBuilder {
    let mut cmd = portable_pty::CommandBuilder::new(bash);
    cmd.arg("--rcfile");
    cmd.arg(bash_rc);
    cmd.arg("-i");
    cmd.env_clear();
    cmd.env("TERM", "xterm-256color");
    cmd.env("HOME", home);
    cmd.env("PATH", "/usr/bin:/bin");
    cmd
}

fn run_shell_pty(cmd: portable_pty::CommandBuilder, prompt: &str, chunks: &[&[u8]]) -> (String, String) {
    use portable_pty::{PtySize, native_pty_system};
    use std::io::{Read as _, Write as _};
    use std::time::Duration;

    let pair = native_pty_system().openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 }).unwrap();
    let mut child = pair.slave.spawn_command(cmd).unwrap();
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().unwrap();
    let mut writer = pair.master.take_writer().unwrap();

    let (tx, rx) = std::sync::mpsc::channel();
    let pump = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            let _ = tx.send(buf[..n].to_vec());
        }
    });
    let wait_for = |buf: &mut String, needle: &str, limit: Duration| {
        let deadline = std::time::Instant::now() + limit;
        while !buf.contains(needle) {
            let Some(rem) = deadline.checked_duration_since(std::time::Instant::now()) else { break };
            match rx.recv_timeout(rem.min(Duration::from_millis(50))) {
                Ok(b) => buf.push_str(&String::from_utf8_lossy(&b)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    };

    let mut initial = String::new();
    wait_for(&mut initial, &format!("{prompt}\x1b]133;B\x07"), Duration::from_secs(5));
    let mut after = String::new();
    for chunk in chunks {
        writer.write_all(chunk).unwrap();
        writer.flush().unwrap();
        std::thread::sleep(Duration::from_millis(40));
    }
    wait_for(&mut after, &format!("{prompt}\x1b]133;B\x07"), Duration::from_secs(5));
    let _ = child.kill();
    let _ = child.wait();
    drop(writer);
    drop(pair.master);
    let _ = pump.join();
    (initial, after)
}
