//! The sweep's tests: tokens and their entries, sessions matched only while
//! they are the program's, and which processes a scan finds and never
//! finds.

use super::*;

#[test]
fn a_token_is_128_random_bits_in_hex() {
    let (a, b) = (new_token().unwrap(), new_token().unwrap());
    assert!(is_token(&a) && is_token(&b), "{a} {b}");
    assert_eq!(a.len(), 32);
    assert_ne!(a, b);
    assert!(!is_token("") && !is_token(&a[1..]) && !is_token(&format!("{}g", &a[1..])));
}

#[test]
fn only_the_exact_entry_matches() {
    let token = "0123456789abcdef0123456789abcdef";
    let e = entry(token);
    assert!(holds(b"A=1\0YORI_TERMINAL_TOKEN=0123456789abcdef0123456789abcdef\0B=2\0", &e));
    assert!(holds(b"YORI_TERMINAL_TOKEN=0123456789abcdef0123456789abcdef", &e));
    assert!(!holds(b"YORI_TERMINAL_TOKEN=0123456789abcdef0123456789abcdef0\0", &e));
    assert!(!holds(b"XYORI_TERMINAL_TOKEN=0123456789abcdef0123456789abcdef\0", &e));
    assert!(!holds(b"OTHER=YORI_TERMINAL_TOKEN=0123456789abcdef0123456789abcdef\0", &e));
    assert!(!holds(b"", &e));
}

#[test]
fn a_processs_token_is_its_first_entry_and_only_a_valid_one() {
    let t = "0123456789abcdef0123456789abcdef";
    let e = |s: &str| s.replace('|', "\0").into_bytes();
    assert_eq!(token_in_environment(&e(&format!("A=1|YORI_TERMINAL_TOKEN={t}|B=2"))).unwrap().as_deref(), Ok(t));
    let other = "fedcba9876543210fedcba9876543210";
    let both = e(&format!("YORI_TERMINAL_TOKEN={t}|YORI_TERMINAL_TOKEN={other}"));
    assert_eq!(token_in_environment(&both).unwrap().as_deref(), Ok(t), "the first, as getenv reads it");
    assert_eq!(token_in_environment(&e("YORI_TERMINAL_TOKEN=short")), Some(Err(())));
    assert_eq!(token_in_environment(&e(&format!("XYORI_TERMINAL_TOKEN={t}"))), None);
    assert_eq!(token_in_environment(b""), None);
    // This test's own process: no token, or the one it was given.
    let mine = std::env::var(TOKEN_VAR).ok().filter(|v| is_token(v));
    assert_eq!(token_of(std::process::id()), mine);
}

#[test]
fn the_token_comes_from_the_environment_only_if_valid() {
    let env = |v: &str| vec![("TERM".to_string(), "x".to_string()), (TOKEN_VAR.to_string(), v.to_string())];
    assert_eq!(token_in(&env("0123456789abcdef0123456789abcdef")).as_deref(), Some("0123456789abcdef0123456789abcdef"));
    assert_eq!(token_in(&env("short")), None);
    assert_eq!(token_in(&[]), None);
}

#[test]
fn a_session_is_matched_only_while_its_number_is_the_programs() {
    // This process's own session: led by someone else (the test runner's
    // parent shell, or a session leader) or by no one alive.
    let mine = session_id(std::process::id()).unwrap();
    let led = platform::session_of(mine) == Some(mine);
    let ended = Session::of_ended_program(mine);
    // A live leader means the number was reused, unless its start time
    // is the program's.
    assert_eq!(ended.is_still_the_programs(), !led);
    if led {
        assert!(Session::of_program(mine).is_still_the_programs());
    }
    assert!(Mark::new(None, None).is_none());
    assert!(Mark::new(Some("not a token"), Some(Session { id: 1, started: None })).is_none());
}

/// Not a test: what [`only_a_child_carrying_the_token_is_found`] starts.
/// This test binary, not a system program: macOS hides the environment
/// of its own programs from other processes (see `platform`).
#[test]
#[ignore = "started by another test"]
fn sleeper() {
    std::thread::sleep(Duration::from_secs(30));
}

/// A child of this process, killed and waited for when dropped.
struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn sleeper_with(env: &[(&str, &str)]) -> Child {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "holder::sweep::tests::sleeper", "--ignored", "--quiet"]);
    command.envs(env.iter().copied()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    Child(command.spawn().unwrap())
}

#[test]
fn only_a_child_carrying_the_token_is_found() {
    let token = new_token().unwrap();
    let other = new_token().unwrap();
    let carrying_it = sleeper_with(&[(TOKEN_VAR, &token)]);
    let carrying_another = sleeper_with(&[(TOKEN_VAR, &other)]);
    let carrying_none = sleeper_with(&[]);
    let (yes, no, none) = (carrying_it.0.id(), carrying_another.0.id(), carrying_none.0.id());
    // Polled: while it execs, a process reads as if it had no environment.
    // A loaded machine can take a while to start three processes.
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut found = carrying(&token, &[]);
    while !found.contains(&yes) && Instant::now() < deadline {
        std::thread::sleep(POLL);
        found = carrying(&token, &[]);
    }
    assert_eq!(found, vec![yes], "only {yes}, not {no} or {none}");
    assert!(carrying(&token, &[yes]).is_empty(), "a spared pid isn't found");
}

/// The accepted limit on macOS: with
/// System Integrity Protection on, the kernel hides the environment of
/// Apple's own programs, so one carrying the token isn't found. If this
/// fails, SIP is off here, or macOS changed: update `docs/sessions.md`.
#[cfg(target_os = "macos")]
#[test]
fn macos_hides_the_token_of_its_own_programs() {
    let token = new_token().unwrap();
    let mut command = std::process::Command::new("/bin/sleep");
    command.arg("30").env(TOKEN_VAR, &token);
    let sleep = Child(command.spawn().unwrap());
    let pid = sleep.0.id();
    std::thread::sleep(Duration::from_millis(200)); // past its exec
    assert!(platform::same_user(pid) && platform::pids().contains(&pid));
    for _ in 0..5 {
        assert_eq!(platform::environment(pid).as_deref(), Some(&[][..]), "SIP is off, or macOS changed");
        assert!(carrying(&token, &[]).is_empty());
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn this_process_and_its_parent_are_never_found() {
    assert!(spared(std::process::id(), &[]));
    assert!(spared(parent(), &[]));
    assert!(spared(1, &[]) && spared(0, &[]));
    assert!(spared(4242, &[4242]));
}
