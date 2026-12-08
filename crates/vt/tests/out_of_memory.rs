//! A resize the library can't allocate for, for real: a child process caps
//! its address space just above what it uses, then grows a screen to the
//! largest size there is. The resize must fail with an error, and the
//! screen must keep working (or, if even a rebuild couldn't be allocated,
//! read as blank and refuse changes); nothing may crash.
//!
//! Linux only: macOS doesn't enforce `RLIMIT_AS`.
#![cfg(target_os = "linux")]

use std::process::Command;
use yori_vt::{MAX_COLS, MAX_ROWS, Screen};

const CHILD: &str = "YORI_VT_OUT_OF_MEMORY_CHILD";
const NAME: &str = "out_of_memory::a_resize_that_runs_out_of_memory_fails_cleanly";

#[test]
fn a_resize_that_runs_out_of_memory_fails_cleanly() {
    if let Ok(headroom) = std::env::var(CHILD) {
        child(headroom.parse().unwrap());
        return;
    }
    for headroom_kib in HEADROOM_KIB {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
            .env(CHILD, headroom_kib.to_string())
            .output()
            .unwrap();
        let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "the child failed ({headroom_kib} KiB): {:?}\n{stdout}\n{stderr}", out.status);
        assert!(stdout.contains("child: resize failed cleanly"), "{stdout}\n{stderr}");
    }
}

/// Address space left free, in KiB, one child each.
const HEADROOM_KIB: [u64; 2] = [0, 1024];

/// Kilobytes of address space this process has mapped.
fn mapped_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmSize:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn set_address_space_limit(bytes: u64) {
    let limit = libc::rlimit { rlim_cur: bytes, rlim_max: libc::RLIM_INFINITY };
    // SAFETY: setrlimit reads the struct we pass; it touches nothing else.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_AS, &limit) }, 0);
}

fn child(headroom_kib: u64) {
    let mut screen = Screen::new(80, 24).unwrap();
    screen.feed(b"\x1b]2;still here\x07hello\r\nworld");
    let before = screen.rows();
    let text = before.join("\n");

    // Little or no room for new mappings: growing the screen needs fresh
    // pages; with some room, rebuilding a small one may still fit.
    set_address_space_limit((mapped_kib() + headroom_kib) * 1024);
    let result = screen.resize(MAX_COLS, MAX_ROWS);
    set_address_space_limit(libc::RLIM_INFINITY);

    let err = result.expect_err("the resize should have run out of memory");
    assert!(err.to_string().contains("out of memory"), "{err:#}");
    assert_eq!(screen.size(), (80, 24));
    // Every call on it is safe now; this is what crashed before.
    let _ = (screen.text(), screen.styled(), screen.scrollback(), screen.redraw(), screen.cursor());
    screen.feed(b" again");
    if screen.is_usable() {
        assert_eq!(screen.rows()[..2], [before[0].clone(), format!("{} again", before[1])], "{text:?}");
        assert_eq!(screen.title().as_deref(), Some("still here"));
        assert!(screen.scrollback().is_empty());
        screen.resize(100, 30).unwrap();
        assert_eq!(screen.size(), (100, 30));
    } else {
        assert!(screen.resize(100, 30).is_err());
        assert_eq!(screen.rows(), vec![String::new(); 24]);
    }
    println!("child: resize failed cleanly (usable afterwards: {})", screen.is_usable());
}
