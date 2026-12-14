use super::*;
use std::os::fd::AsRawFd as _;

/// How long a test waits for what it needs before it fails.
const WAIT: Duration = Duration::from_secs(10);

fn scratch() -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("yori-client-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Write an executable script at `path` from another process: a file
/// this one had open for writing could be inherited, for a moment, by a
/// child another test is starting, and running it then fails ("text
/// file busy").
fn write_script(path: &Path, text: &str) {
    use std::io::Write as _;
    let mut write = std::process::Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    write.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    assert!(write.wait().unwrap().success(), "writing {}", path.display());
}

/// `check` holds within `WAIT`. A descriptor closed here can live on
/// for a moment in a child another test is starting (until it runs its
/// program, which closes it), and a lock it holds with it.
fn soon(mut check: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        if check() {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn waits_grow_from_100_ms_doubling_to_2_s() {
    let mut waits = vec![FIRST_WAIT];
    while waits.len() < 8 {
        waits.push(next_wait(*waits.last().unwrap()));
    }
    let ms: Vec<u128> = waits.iter().map(|w| w.as_millis()).collect();
    assert_eq!(ms, [100, 200, 400, 800, 1600, 2000, 2000, 2000]);
}

#[test]
fn the_lock_is_held_only_while_someone_holds_it() {
    let home = scratch();
    assert!(!lock_is_held(&home), "no lock file: nobody holds it");
    let file = std::fs::File::create(home.join("daemon.lock")).unwrap();
    assert!(!lock_is_held(&home), "a lock file nobody holds");
    // The shared lock that asking took can live on for a moment in a
    // child another test is starting (see `soon`).
    // SAFETY: flock on a descriptor this test owns.
    assert!(soon(|| unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0));
    assert!(lock_is_held(&home), "held as a daemon holds it");
    drop(file);
    assert!(soon(|| !lock_is_held(&home)), "let go");
    // Asking never leaves it held: a daemon could take it now.
    let again = std::fs::File::open(home.join("daemon.lock")).unwrap();
    // SAFETY: as above.
    assert!(soon(|| unsafe { libc::flock(again.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0));
    drop(again);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn yori_is_looked_for_in_yori_bin_then_the_install_folder() {
    let home = scratch();
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let named = home.join("named-yori");
    std::fs::write(&named, b"").unwrap();
    assert_eq!(look_for_yori(None, Some(home.clone().into())), None, "nothing installed");
    std::fs::write(bin.join("yori"), b"").unwrap();
    assert_eq!(look_for_yori(None, Some(home.clone().into())), Some(bin.join("yori")));
    assert_eq!(look_for_yori(Some(named.clone().into()), Some(home.clone().into())), Some(named.clone()));
    let missing = home.join("missing");
    assert_eq!(
        look_for_yori(Some(missing.into()), Some(home.clone().into())),
        Some(bin.join("yori")),
        "a YORI_BIN that isn't a file is passed over"
    );
    std::fs::remove_dir_all(&home).unwrap();
}

#[tokio::test]
async fn a_login_shell_that_takes_too_long_is_ended_with_everything_it_started() {
    let home = scratch();
    // A shell whose profile starts something and never finishes.
    let shell = home.join("slow-shell");
    let started = home.join("started");
    let script =
        format!("#!/bin/sh\n[ \"$1\" = warm ] && exit 0\nsleep 600 &\necho $! >'{}'\nwait\n", started.display());
    write_script(&shell, &script);
    // Run once first, to no effect: a new program's first run can wait
    // seconds on a busy Mac while the system scans it, which the
    // shell's limit below isn't for.
    assert!(std::process::Command::new(&shell).arg("warm").status().unwrap().success());
    // The login shell's limit, on the short timers: seconds for it to
    // start its `sleep` and say so on a busy machine, and given up on
    // well before that `sleep` would end.
    yori_proto::timers::use_short();
    let limit = yori_proto::timers::get().login_shell_wait;
    let asked = std::time::Instant::now();
    assert_eq!(ask_login_shell(&shell, limit, None).await, None);
    assert!(asked.elapsed() < limit + WAIT, "{:?}", asked.elapsed());
    let pid: i32 = std::fs::read_to_string(&started).unwrap().trim().parse().unwrap();
    // Gone (or, on Linux, a zombie for a moment before init reaps it).
    let gone = || {
        // SAFETY: signal 0 delivers nothing; it asks whether the process exists.
        let exists = unsafe { libc::kill(pid, 0) } == 0;
        !exists
            || std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|s| s.rsplit(')').next().unwrap_or("").trim_start().starts_with('Z'))
    };
    let waiting = std::time::Instant::now();
    while !gone() {
        assert!(waiting.elapsed() < WAIT, "the shell's `sleep` ({pid}) was left running");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    std::fs::remove_dir_all(&home).unwrap();
}

#[tokio::test]
async fn a_login_shell_that_knows_yori_says_where() {
    let home = scratch();
    let yori = home.join("yori");
    std::fs::write(&yori, b"").unwrap();
    let shell = home.join("shell");
    // It says where only when run with exactly the environment given.
    let script = format!(
        "#!/bin/sh\necho 'a profile says hello'\n[ \"$MARK\" = given ] && [ -z \"$OTHER\" ] && echo '{}'\n",
        yori.display()
    );
    write_script(&shell, &script);
    let env: Vec<(OsString, OsString)> = vec![("PATH".into(), "/usr/bin:/bin".into()), ("MARK".into(), "given".into())];
    // Each shell ends of itself: the limit is only how long a busy
    // machine may take to start one.
    let limit = Duration::from_secs(60);
    assert_eq!(ask_login_shell(&shell, limit, Some(&env)).await, Some(yori));
    let leaky: Vec<(OsString, OsString)> = env.iter().cloned().chain([("OTHER".into(), "x".into())]).collect();
    assert_eq!(ask_login_shell(&shell, limit, Some(&leaky)).await, None);
    std::fs::remove_dir_all(&home).unwrap();
}

#[tokio::test]
async fn without_yori_and_without_a_daemon_it_says_yori_isnt_installed() {
    let home = scratch();
    let daemon = Daemon::new(home.clone(), Some(home.join("no-yori-here")), Some(Vec::new()));
    let err = daemon.reach(Patience::LAUNCH).next().await.unwrap_err();
    assert!(matches!(err, Error::NoDaemon(ref why) if why.contains("couldn't run")), "{err:?}");
    std::fs::remove_dir_all(&home).unwrap();
}

#[tokio::test]
async fn a_daemon_that_holds_the_lock_is_waited_for_never_replaced() {
    let home = scratch();
    let file = std::fs::File::create(home.join("daemon.lock")).unwrap();
    // SAFETY: flock on a descriptor this test owns.
    assert_eq!(unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
    // A `yori` that would fail if it were ever run.
    let daemon = Daemon::new(home.clone(), Some(home.join("no-yori-here")), Some(Vec::new()));
    let patience = Patience { free_for: Duration::ZERO, held_for: Some(Duration::from_millis(300)) };
    let err = daemon.reach(patience).next().await.unwrap_err();
    assert!(matches!(err, Error::NoDaemon(ref why) if why.contains("hasn't answered")), "{err:?}");
    drop(file);
    std::fs::remove_dir_all(&home).unwrap();
}
