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

fn env_of(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect()
}

fn get<'a>(env: &'a [(OsString, OsString)], key: &str) -> Option<&'a str> {
    env.iter().rev().find(|(k, _)| k == key).and_then(|(_, v)| v.to_str())
}

#[test]
fn zsh_default_shell_gets_zdotdir_and_preserves_original() {
    let mut env = env_of(&[("HOME", "/home/a"), ("YORI_ZSH_DIR", "/yori/shell/zsh")]);
    apply_zsh_env(&mut env, Path::new("/bin/zsh"), true);
    assert_eq!(get(&env, "ZDOTDIR"), Some("/yori/shell/zsh"));
    assert_eq!(get(&env, "YORI_ORIG_ZDOTDIR"), None);
    assert_eq!(get(&env, "YORI_ZSH_DIR"), None);

    let mut with_orig = env_of(&[("HOME", "/home/a"), ("ZDOTDIR", "/custom/zsh"), ("YORI_ZSH_DIR", "/yori/shell/zsh")]);
    apply_zsh_env(&mut with_orig, Path::new("/usr/bin/zsh"), true);
    assert_eq!(get(&with_orig, "ZDOTDIR"), Some("/yori/shell/zsh"));
    assert_eq!(get(&with_orig, "YORI_ORIG_ZDOTDIR"), Some("/custom/zsh"));
    assert_eq!(get(&with_orig, "YORI_ZSH_DIR"), None);
}

#[test]
fn non_zsh_explicit_commands_and_opt_out_leave_zdotdir_alone() {
    for (shell, default_shell, extra) in [
        ("/bin/bash", true, None),
        ("/bin/zsh", false, None),
        ("/bin/zsh", true, Some(("YORI_SHELL_INTEGRATION", "0"))),
    ] {
        let mut pairs = vec![("ZDOTDIR", "/keep"), ("YORI_ZSH_DIR", "/yori/shell/zsh")];
        if let Some(pair) = extra {
            pairs.push(pair);
        }
        let mut env = env_of(&pairs);
        apply_zsh_env(&mut env, Path::new(shell), default_shell);
        assert_eq!(get(&env, "ZDOTDIR"), Some("/keep"), "{shell} default={default_shell}");
        assert_eq!(get(&env, "YORI_ORIG_ZDOTDIR"), None);
        assert_eq!(get(&env, "YORI_ZSH_DIR"), None);
    }
}

#[test]
fn ensure_zsh_dir_writes_scripts_and_is_idempotent() {
    let home = Scratch::new("idempotent");
    let dir = ensure_zsh_dir(home.path()).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join(".zshenv")).unwrap(), ZSHENV);
    assert_eq!(std::fs::read_to_string(dir.join("shift-select.zsh")).unwrap(), SHIFT_SELECT);
    // Calling a second time succeeds and keeps the same files.
    assert_eq!(ensure_zsh_dir(home.path()).unwrap(), dir);
}

#[test]
fn shift_option_arrow_selects_and_deletes_words_in_real_zsh() {
    let Some(zsh) = ["/usr/bin/zsh", "/bin/zsh"].into_iter().find(|p| Path::new(p).is_file()) else {
        return;
    };
    let tmp = Scratch::new("real-zsh");
    let yori_dir = ensure_zsh_dir(tmp.path()).unwrap();
    let home = tmp.path().join("user-home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join(".zshrc"), "PS1='P> '\nbindkey -e\n").unwrap();

    let out = run_zsh_pty(zsh, &home, &yori_dir, &[b"echo one two three", b"\x1b[1;4D", b"\x1b[1;4D", b"\x7f", b"\r"]);
    assert!(out.contains("\r\none\r\n"), "expected two words deleted, got:\n{out}");

    let out = run_zsh_pty(zsh, &home, &yori_dir, &[b"echo one two", b"\x1b[1;4D", b"ZZZ", b"\r"]);
    assert!(out.contains("\r\none ZZZ\r\n"), "expected selected word replaced, got:\n{out}");

    let out = run_zsh_pty(zsh, &home, &yori_dir, &[b"echo one two", b"\x1b[1;4D", b"\x1b[1;4C", b"\x7f", b"\r"]);
    assert!(out.contains("\r\none tw\r\n"), "expected empty selection to exit cleanly, got:\n{out}");

    let out = run_zsh_pty(zsh, &home, &yori_dir, &[b"echo \"Z=[${ZDOTDIR-UNSET}]\"\r"]);
    assert!(out.contains("Z=[UNSET]"), "expected ZDOTDIR restored to unset, got:\n{out}");
}

fn run_zsh_pty(zsh: &str, home: &Path, yori_dir: &Path, chunks: &[&[u8]]) -> String {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    use std::io::{Read as _, Write as _};
    use std::time::Duration;

    let pair = native_pty_system().openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 }).unwrap();
    let mut cmd = CommandBuilder::new(zsh);
    cmd.args(["-l", "-i"]);
    cmd.env_clear();
    cmd.env("TERM", "xterm-256color");
    cmd.env("HOME", home);
    cmd.env("ZDOTDIR", yori_dir);
    cmd.env("PATH", "/usr/bin:/bin");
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
    let mut buf = String::new();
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

    wait_for(&mut buf, "P> ", Duration::from_secs(5));
    buf.clear();
    for chunk in chunks {
        writer.write_all(chunk).unwrap();
        writer.flush().unwrap();
        std::thread::sleep(Duration::from_millis(40));
    }
    wait_for(&mut buf, "P> ", Duration::from_secs(5));
    let _ = child.kill();
    let _ = child.wait();
    drop(writer);
    drop(pair.master);
    let _ = pump.join();
    buf
}
