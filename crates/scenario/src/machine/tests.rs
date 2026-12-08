//! Tests of machines: the UDP sockets a daemon holds, its settings, a crashed
//! daemon and one the harness didn't start.

use super::network::{listening_on, proc_address, sockets_only_on_loopback, udp_sockets_of, udp_sockets_on};
use super::*;
use crate::paths;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt as _, BufReader};

#[test]
fn the_os_says_which_udp_sockets_this_process_holds_and_where() {
    // As `/proc/net/udp` prints them, on a little-endian machine.
    if cfg!(target_endian = "little") {
        assert_eq!(proc_address("0100007F:1F90", false), Some("127.0.0.1:8080".parse().unwrap()));
        assert_eq!(proc_address("00000000000000000000000001000000:1266", true), Some("[::1]:4710".parse().unwrap()));
    }
    assert_eq!(proc_address("zz:1", false), None);
    // A socket of this process, bound to loopback, is found where it is.
    if cfg!(target_os = "linux") {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = socket.local_addr().unwrap();
        assert!(udp_sockets_of(std::process::id()).unwrap().contains(&at));
        sockets_only_on_loopback("studio", std::process::id(), at.port()).unwrap();
        assert!(udp_sockets_on(at.port()).contains(&at));
    }
}

#[test]
fn a_daemon_listening_beyond_loopback_fails_the_run() {
    let at = |list: &[&str]| listening_on("studio", &list.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(at(&[]).unwrap(), None);
    assert_eq!(at(&["127.0.0.1:40123"]).unwrap(), Some("127.0.0.1:40123".parse().unwrap()));
    assert_eq!(at(&["[::1]:40123", "127.0.0.1:40124"]).unwrap(), Some("[::1]:40123".parse().unwrap()));
    for bad in ["0.0.0.0:4710", "[::]:4710", "192.168.1.4:4710", "100.64.0.2:4710"] {
        let e = at(&["127.0.0.1:40123", bad]).unwrap_err().to_string();
        assert!(e.contains("loopback only") && e.contains(bad), "{e}");
    }
    let e = at(&["127.0.0.1"]).unwrap_err().to_string();
    assert!(e.contains("isn't an address and port"), "{e}");
}

#[test]
fn a_machines_settings_say_loopback_only_no_real_relay_and_a_keepalive_under_the_idle_timeout() {
    let plain = Settings::default().text();
    assert!(plain.contains("[network]\nlisten = [\"127.0.0.1\"]\n"), "{plain}");
    assert!(!plain.contains("idle_timeout") && plain.ends_with("relay = \"off\"\n"), "{plain}");
    let short = Settings { idle_timeout: Some(Duration::from_secs(3)), ..Settings::default() }.text();
    assert!(short.contains("idle_timeout = 3\nkeepalive = 1\n"), "{short}");
    let long = Settings { idle_timeout: Some(Duration::from_secs(1000)), ..Settings::default() }.text();
    assert!(long.contains("idle_timeout = 300\nkeepalive = 150\n"), "{long}");
    let relayed = Settings { relay: Some("127.0.0.1:4433".into()), ..Settings::default() }.text();
    assert!(relayed.ends_with("relay = \"127.0.0.1:4433\"\n"), "{relayed}");
}

/// Wait (off the async threads) until our child `pid` has exited,
/// without reaping it.
async fn exited(pid: u32) {
    let _ = tokio::task::spawn_blocking(move || {
        // SAFETY: `info` is a valid, writable siginfo_t.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: as above; WNOWAIT leaves the child unreaped.
        unsafe { libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOWAIT) }
    })
    .await;
}

#[tokio::test]
async fn a_crashed_daemon_is_down_but_not_reaped_so_its_group_stays_ours() {
    crate::end_hooks::as_the_cores_tests();
    let mut w = World::new("a crashed daemon").unwrap();
    let studio = w.machine("studio").await.unwrap();
    let pid = studio.pid().unwrap();
    assert!(studio.is_up());

    // SAFETY: a signal to the daemon this test started.
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    exited(pid).await;
    assert!(!studio.is_up());
    // A CLI step checks the daemon first: it refuses.
    let joined = w.person("alice").cli().owner_on(&studio).await;
    assert!(joined.is_err_and(|e| format!("{e:#}").contains("isn't running")));
    assert!(!studio.is_up());
    // Still our unreaped child, so nobody else can have its pid, and the
    // kill of its group in `stop` can't reach anyone else's.
    // SAFETY: `info` is a valid, writable siginfo_t.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: as above; WNOHANG returns at once, WNOWAIT leaves it for `stop`.
    let r = unsafe { libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) };
    let gone = std::io::Error::last_os_error();
    assert_eq!(r, 0, "the crashed daemon was reaped before stop, so its group id could be reused: {gone}");
    // It can't list its terminals (it's dead), but stopping still cleans up.
    let _ = w.finish().await;
}

#[tokio::test]
async fn a_daemon_the_harness_did_not_start_fails_the_run() {
    crate::end_hooks::as_the_cores_tests();
    let mut w = World::new("a stray daemon").unwrap();
    let studio = w.machine("studio").await.unwrap();
    studio.stop().await.unwrap();
    // Stopping took the machine's builds away, and with them where its
    // `builds` link led: a daemon started there now makes its own.
    std::fs::remove_file(studio.home().join("builds")).unwrap();
    // A real `yori daemon` now listens on the machine's socket, as one
    // that `yori` started by itself would (this test stops it).
    let mut stray = tokio::process::Command::new(paths::yori_binary().await.unwrap())
        .arg("daemon")
        .env_clear()
        // The short timers, as the harness (`yori_proto::timers`), and the mark
        // of a test's daemon, which alone takes them.
        .envs(yori_proto::timers::pass_on())
        .env(yori_proto::test_started::TEST_STARTED_VAR, "1")
        .env("YORI_HOME", studio.home())
        .env("HOME", studio.home())
        .env(yori_proto::test_started::PUT_BASE_VAR, studio.home())
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(stray.stderr.take().unwrap()).lines();
    while let Some(line) = lines.next_line().await.unwrap() {
        if line.contains("daemon listening on") {
            break;
        }
    }
    let why = format!("{:#}", studio.no_stray_daemon().await.unwrap_err());
    assert!(why.contains("a daemon the harness didn't start is running on studio"), "{why}");
    assert!(why.contains(&format!("pid {}", stray.id().unwrap())), "it says which process: {why}");
    assert!(w.finish().await.is_err(), "finishing the world reports it too");
    stray.kill().await.unwrap();
}
