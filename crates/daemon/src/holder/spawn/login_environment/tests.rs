use super::{Capture, capture, process, records::Records};
use crate::holder::checked_folder::CheckedFolder;
use crate::platform::limits::BeforeExec;
use crate::worktrees::scratch::Scratch;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod integration;
mod real_shells;

const FRAME_LIMIT: usize = 1024 * 1024;
const WAIT: Duration = Duration::from_secs(3);

#[test]
fn records_preserve_unix_values_at_every_split_including_the_success_sentinel() {
    let bytes = b"PATH=/fixture/bin\0EMPTY=\0VALUE=one=two\n'quoted'\xff\0\0";
    let expected = vec![
        ("PATH".into(), "/fixture/bin".into()),
        ("EMPTY".into(), "".into()),
        ("VALUE".into(), OsString::from_vec(b"one=two\n'quoted'\xff".to_vec())),
    ];
    for split in 0..bytes.len() {
        let mut records = Records::default();
        assert!(!records.push(&bytes[..split]).unwrap(), "split {split}");
        assert!(records.push(&bytes[split..]).unwrap(), "split {split}");
        assert_eq!(records.finish().unwrap(), expected);
    }
    let mut records = Records::default();
    for (index, byte) in bytes.iter().enumerate() {
        assert_eq!(records.push(&[*byte]).unwrap(), index + 1 == bytes.len());
    }
    assert_eq!(records.finish().unwrap(), expected);
}

#[test]
fn records_require_the_success_sentinel_even_after_a_complete_last_record() {
    for bytes in [b"".as_slice(), b"NAME", b"NAME=value", b"NAME=value\0"] {
        let mut records = Records::default();
        assert!(!records.push(bytes).unwrap());
        assert!(records.finish().is_err());
    }
    let mut empty = Records::default();
    assert!(empty.push(b"\0").unwrap());
    assert!(empty.finish().unwrap().is_empty());
}

#[test]
fn malformed_duplicate_and_trailing_records_refuse_without_exposing_values() {
    for bytes in [
        b"not-an-assignment\0\0".as_slice(),
        b"=private-sentinel\0\0",
        b"NAME=private-sentinel\0NAME=again\0\0",
        b"NAME=private-sentinel\0\0extra",
    ] {
        let mut records = Records::default();
        let error = records.push(bytes).expect_err("invalid records accepted");
        assert!(!format!("{error:#?}").contains("private-sentinel"));
    }
}

#[test]
fn records_bound_total_capture_even_when_no_delimiter_arrives() {
    let mut records = Records::default();
    let mut oversized = b"NAME=".to_vec();
    oversized.resize(FRAME_LIMIT + 1, b'x');
    assert!(records.push(&oversized).is_err());
    let mut records = Records::default();
    let piece = vec![b'x'; 4096];
    assert!(!records.push(b"NAME=").unwrap());
    let mut refused = false;
    for _ in 0..=FRAME_LIMIT / piece.len() {
        if records.push(&piece).is_err() {
            refused = true;
            break;
        }
    }
    assert!(refused, "incremental capture escaped its total size limit");
}

#[test]
fn dedicated_pipe_ignores_noisy_stdio_and_requires_complete_success() {
    let fixture = Fixture::new();
    let cancelled = AtomicBool::new(false);
    let environment = run(fixture.command("complete"), &cancelled, WAIT).unwrap();
    assert_eq!(value(&environment, "CAPTURED"), Some(OsStr::new("yes")));
    assert!(value(&environment, "FORGED").is_none());
    for mode in ["partial", "malformed", "failed", "oversized"] {
        assert!(run(fixture.command(mode), &cancelled, WAIT).is_err(), "{mode}");
    }
}

#[test]
fn records_bound_entry_count_independently_of_total_bytes() {
    let mut records = Records::default();
    for index in 0..4096 {
        assert!(!records.push(format!("KEY_{index}=value\0").as_bytes()).unwrap());
    }
    assert!(records.push(b"EXTRA=value\0").is_err());
}

#[test]
fn hung_capture_times_out_and_reaps_its_owned_leader() {
    let fixture = Fixture::new();
    let cancelled = AtomicBool::new(false);
    let started = Instant::now();
    assert!(run(fixture.command("hung"), &cancelled, Duration::from_millis(500)).is_err());
    assert!(started.elapsed() < WAIT, "capture exceeded its bounded timeout");
    assert_reaped(fixture.pid("leader"));
}

#[test]
fn cancellation_interrupts_an_inflight_capture_before_its_timeout() {
    let fixture = Fixture::new();
    let cancelled = AtomicBool::new(false);
    let observed = AtomicBool::new(false);
    let started = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + WAIT;
            while Instant::now() < deadline {
                if fixture.read_pid("leader").is_some() {
                    observed.store(true, Ordering::Release);
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            cancelled.store(true, Ordering::Release);
        });
        assert!(run(fixture.command("hung"), &cancelled, WAIT * 2).is_err());
    });
    assert!(observed.load(Ordering::Acquire), "fixture never started");
    assert!(started.elapsed() < WAIT, "cancellation waited for the capture timeout");
    assert_reaped(fixture.pid("leader"));
}

#[test]
fn an_already_cancelled_capture_never_starts_the_command() {
    let fixture = Fixture::new();
    let cancelled = AtomicBool::new(true);
    assert!(run(fixture.command("complete"), &cancelled, WAIT).is_err());
    assert!(fixture.read_pid("leader").is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn complete_sentinel_cleans_up_the_group_without_waiting_for_descendant_pipe_eof() {
    let fixture = Fixture::new();
    let cancelled = AtomicBool::new(false);
    let started = Instant::now();
    let environment = run(fixture.command("descendant"), &cancelled, WAIT).unwrap();
    assert_eq!(value(&environment, "CAPTURED"), Some(OsStr::new("yes")));
    assert!(started.elapsed() < WAIT, "capture waited for the inherited pipe to close");
    assert_reaped(fixture.pid("leader"));
    let descendant = fixture.pid("descendant");
    let deadline = Instant::now() + WAIT;
    while running(descendant) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!running(descendant), "capture descendant survived group cleanup");
}

#[test]
fn concurrent_capture_streams_remain_separate() {
    let fixture = Fixture::new();
    std::thread::scope(|scope| {
        let runs: Vec<_> = ["first", "second"]
            .into_iter()
            .map(|tag| {
                let fixture = &fixture;
                scope.spawn(move || {
                    let cancelled = AtomicBool::new(false);
                    let mut command = fixture.command("tagged");
                    command.env("FIXTURE_TAG", tag);
                    let environment = run(command, &cancelled, WAIT).unwrap();
                    assert_eq!(value(&environment, "TAG"), Some(OsStr::new(tag)));
                })
            })
            .collect();
        for run in runs {
            run.join().unwrap();
        }
    });
}

#[test]
fn capture_uses_login_exports_and_unsets_without_reading_real_profiles() {
    let fixture = Fixture::new();
    let folder = CheckedFolder::capture(fixture.scratch.path()).unwrap();
    let cancelled = AtomicBool::new(false);
    let mut environment = fixture.environment();
    environment.push(("REMOVE_BY_PROFILE".into(), "old".into()));
    environment.push(("NON_UTF8".into(), OsString::from_vec(b"quoted '\xff\nvalue".to_vec())));
    let captured = capture(
        environment,
        Capture {
            shell: &fixture.binary,
            folder: &folder,
            path: fixture.scratch.path(),
            before: BeforeExec::default(),
            cancelled: &cancelled,
        },
    )
    .unwrap();
    assert_eq!(value(&captured, "PATH"), Some(OsStr::new("/fixture/login/bin:/usr/bin:/bin")));
    assert_eq!(value(&captured, "LOGIN_EXPORT"), Some(OsStr::new("literal '$()' value")));
    assert_eq!(value(&captured, "NON_UTF8").unwrap().as_bytes(), b"quoted '\xff\nvalue");
    assert!(value(&captured, "REMOVE_BY_PROFILE").is_none());
    assert!(value(&captured, "FORGED").is_none());
}

/// `command`, the fixture, answering on a channel of its own.
fn run(mut command: Command, cancelled: &AtomicBool, wait: Duration) -> anyhow::Result<super::Environment> {
    let channel = process::Channel::open()?;
    command.env("FIXTURE_CHANNEL", channel.path()).stdin(std::process::Stdio::null());
    process::run(channel, command, cancelled, BeforeExec::default(), wait)
}

struct Fixture {
    scratch: Scratch,
    binary: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let scratch = Scratch::new();
        let crate_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let source = crate_root.join("src/holder/spawn/login_environment/tests/fixture.rs");
        let build = crate_root
            .join("../../target/checked-launch/environment-fixtures")
            .join(scratch.path().file_name().unwrap());
        std::fs::create_dir_all(&build).unwrap();
        let binary = build.join("bash");
        let output = Command::new("clippy-driver")
            .args(["--edition=2024", "-Dwarnings", "--crate-name=login_environment_fixture"])
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(output.status.success(), "fixture compilation failed: {}", String::from_utf8_lossy(&output.stderr));
        Self { scratch, binary }
    }

    fn command(&self, mode: &str) -> Command {
        let mut command = Command::new(&self.binary);
        command.arg(mode).arg(self.scratch.path()).env_clear().envs(self.environment());
        command
    }

    fn environment(&self) -> Vec<(OsString, OsString)> {
        vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("SHELL".into(), self.binary.as_os_str().to_owned()),
            ("FIXTURE_PROFILE".into(), "yes".into()),
            ("YORI_HOME".into(), self.scratch.path().join("home").into_os_string()),
            ("YORI_APP_HOME".into(), self.scratch.path().join("app").into_os_string()),
            ("YORI_CONFIG_HOME".into(), self.scratch.path().join("config").into_os_string()),
        ]
    }

    fn read_pid(&self, name: &str) -> Option<libc::pid_t> {
        std::fs::read_to_string(self.scratch.path().join(name)).ok()?.parse().ok()
    }

    fn pid(&self, name: &str) -> libc::pid_t {
        self.read_pid(name).expect("fixture did not record its process identity")
    }
}

fn value<'a>(environment: &'a [(OsString, OsString)], key: &str) -> Option<&'a OsStr> {
    environment.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_os_str())
}

fn assert_reaped(pid: libc::pid_t) {
    let mut status = 0;
    assert_eq!(unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) }, -1, "capture leader was not reaped");
    assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
}

#[cfg(target_os = "linux")]
fn running(pid: libc::pid_t) -> bool {
    let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return false };
    status.rsplit_once(')').and_then(|(_, fields)| fields.split_whitespace().next()) != Some("Z")
}
