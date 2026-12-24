use super::{Fixture, WAIT, value};
use crate::holder::{checked_command, program::source::ProcessSnapshot, spawn};
use crate::platform::limits::BeforeExec;
use portable_pty::{PtyPair, PtySize, native_pty_system};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use yori_proto::holder::checked::{CheckedSpawn, DirectoryIdentity, Fingerprint, HandoverOrigin};

#[test]
fn prepare_restores_explicit_reserved_values_and_reviewed_pwd_after_profile_chdir() {
    let fixture = Fixture::new();
    let source = Source::new(&fixture);
    let mut program = source.destination(&fixture);
    program.env.extend([
        ("TERM".into(), "explicit-term".into()),
        ("YORI_TOKEN".into(), "explicit-token".into()),
        ("YORI_ZSH_DIR".into(), "internal-before".into()),
        ("YORI_BASH_RC".into(), "internal-before".into()),
    ]);
    let profile_folder = fixture.scratch.folder("profile-folder");
    program.env.push(("FIXTURE_PROFILE_DIRECTORY".into(), profile_folder.to_str().unwrap().into()));
    let (mut environment, shell) = spawn::environment_from(fixture.environment(), program.env.clone());
    crate::shell_integration::apply_shell_env(&mut environment, &shell, false);
    let cancelled = AtomicBool::new(false);
    let captured = super::super::prepare(
        &program,
        environment,
        super::super::CheckedEnvironment {
            shell: &shell,
            path: &source.folder,
            home: None,
            before: BeforeExec::default(),
            cancelled: &cancelled,
        },
    )
    .unwrap();
    assert_eq!(value(&captured, "PATH").unwrap(), "/fixture/login/bin:/usr/bin:/bin");
    assert_eq!(value(&captured, "TERM").unwrap(), "explicit-term");
    assert_eq!(value(&captured, "YORI_TOKEN").unwrap(), "explicit-token");
    assert_eq!(value(&captured, "YORI_HOME").unwrap(), fixture.scratch.path().join("home"));
    assert_eq!(value(&captured, "PWD").unwrap(), source.folder);
    for forbidden in ["YORI_BIN", "YORI_APP_YORI", "YORI_ZSH_DIR", "YORI_BASH_RC"] {
        assert!(value(&captured, forbidden).is_none(), "{forbidden} escaped final environment filtering");
    }
}

#[test]
fn direct_target_starts_after_capture_without_touching_the_source() {
    let fixture = Fixture::new();
    let source = Source::new(&fixture);
    let before = source.snapshot();
    let (pair, slave) = terminal();
    let program = source.destination(&fixture);
    let spawn::SpawnedChild { child, cwd, .. } =
        spawn::spawn(&slave, program, BeforeExec::default(), None, &AtomicBool::new(false)).unwrap();
    let mut target = OwnedChild(Some(child));
    assert!(target.0.as_mut().unwrap().wait().unwrap().success());
    target.0 = None;
    assert_eq!(cwd, source.folder);
    assert!(fixture.scratch.path().join("target-started").exists());
    before.recheck().unwrap();
    drop(pair);
}

#[test]
fn source_exit_during_capture_refuses_before_target_spawn() {
    capture_race(Change::Source);
}

#[test]
fn folder_replacement_during_capture_refuses_before_target_spawn() {
    capture_race(Change::Folder);
}

#[test]
fn executable_replacement_during_capture_refuses_before_target_spawn() {
    capture_race(Change::Executable);
}

#[test]
fn dropped_request_during_capture_cancels_before_target_spawn() {
    capture_race(Change::Cancelled);
}

enum Change {
    Source,
    Folder,
    Executable,
    Cancelled,
}

fn capture_race(change: Change) {
    let fixture = Fixture::new();
    let mut source = Source::new(&fixture);
    let mut program = source.destination(&fixture);
    program.env.push(("FIXTURE_BARRIER".into(), fixture.scratch.path().to_str().unwrap().into()));
    let (pair, slave) = terminal();
    let mut cancellation = Some(spawn::cancellation::CancelOnDrop::default());
    let cancelled = cancellation.as_ref().unwrap().flag.clone();
    std::thread::scope(|scope| {
        let started = scope.spawn(move || spawn::spawn(&slave, program, BeforeExec::default(), None, &cancelled));
        let ready = fixture.scratch.path().join("capture-ready");
        let deadline = Instant::now() + WAIT;
        while !ready.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ready.exists(), "checked launch never reached the synthetic profile barrier");
        match change {
            Change::Source => source.process.stop(),
            Change::Folder => {
                std::fs::rename(&source.folder, fixture.scratch.path().join("old-folder")).unwrap();
                std::fs::create_dir(&source.folder).unwrap();
            }
            Change::Executable => {
                let original = fixture.binary.with_file_name("original");
                std::fs::rename(&fixture.binary, &original).unwrap();
                std::fs::copy(original, &fixture.binary).unwrap();
            }
            Change::Cancelled => drop(cancellation.take()),
        }
        std::fs::write(fixture.scratch.path().join("capture-release"), b"continue").unwrap();
        match started.join().unwrap() {
            Ok(spawn::SpawnedChild { child, .. }) => {
                let _child = OwnedChild(Some(child));
                panic!("checked target started after relevant source facts changed");
            }
            Err(error) => {
                let message = format!("{error:#}");
                let expected = match change {
                    Change::Source => "source",
                    Change::Folder => "folder",
                    Change::Executable => "executable",
                    Change::Cancelled => "cancelled",
                };
                assert!(message.contains(expected), "unexpected refusal: {message}");
            }
        }
    });
    assert!(!fixture.scratch.path().join("target-started").exists());
    drop(pair);
}

struct Source {
    process: OwnedChild,
    _terminal: PtyPair,
    folder: PathBuf,
}

impl Source {
    fn new(fixture: &Fixture) -> Self {
        let folder = fixture.scratch.folder("reviewed");
        let (pair, slave) = terminal();
        let program = spawn::Program {
            argv: Some(vec!["/bin/cat".into()]),
            cwd: Some(folder.to_str().unwrap().into()),
            env: text_environment(fixture),
            checks: None,
        };
        let spawn::SpawnedChild { child, .. } =
            spawn::spawn(&slave, program, BeforeExec::default(), None, &AtomicBool::new(false)).unwrap();
        Self { process: OwnedChild(Some(child)), _terminal: pair, folder }
    }

    fn snapshot(&self) -> ProcessSnapshot {
        ProcessSnapshot::capture(self.process.0.as_ref().unwrap().id()).unwrap()
    }

    fn destination(&self, fixture: &Fixture) -> spawn::Program {
        let source = self.snapshot();
        let (_, directory) = source.folder().unwrap();
        let (device, inode) = directory.identity();
        spawn::Program {
            argv: Some(vec![
                fixture.binary.to_str().unwrap().into(),
                "target".into(),
                fixture.scratch.path().to_str().unwrap().into(),
            ]),
            cwd: Some(self.folder.to_str().unwrap().into()),
            env: text_environment(fixture),
            checks: Some(CheckedSpawn {
                source: source.holder_check(),
                directory: DirectoryIdentity { device, inode },
                command: checked_command::capture(&fixture.binary).unwrap(),
                handover: Some(HandoverOrigin { caller: 1, source: Fingerprint::read(&[1; 32]).unwrap() }),
                fork_observation: None,
            }),
        }
    }
}

fn terminal() -> (PtyPair, PathBuf) {
    let pair = native_pty_system().openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 }).unwrap();
    let slave = pair.master.tty_name().unwrap();
    (pair, slave)
}

fn text_environment(fixture: &Fixture) -> Vec<(String, String)> {
    fixture
        .environment()
        .into_iter()
        .filter(|(key, _)| key != "PATH")
        .map(|(key, value)| (key.into_string().unwrap(), value.into_string().unwrap()))
        .collect()
}

struct OwnedChild(Option<Child>);

impl OwnedChild {
    fn stop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        self.stop();
    }
}

#[tokio::test]
async fn kill_and_forget_during_background_checked_spawn_cancel_launch_cleanly() {
    use crate::holder::{Holder, sweep};
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use yori_proto::holder::{FromHolder, ToHolder, checked::Spawn};

    for forget in [false, true] {
        let fixture = Fixture::new();
        let source = Source::new(&fixture);
        let mut program = source.destination(&fixture);
        program.env.push(("FIXTURE_BARRIER".into(), fixture.scratch.path().to_str().unwrap().into()));
        program.env.push((sweep::TOKEN_VAR.into(), sweep::new_token().unwrap()));
        let mut checks = program.checks.unwrap();
        checks.command = checked_command::capture("/bin/sleep".as_ref()).unwrap();
        let spawn = Spawn {
            id: 9,
            name: "cancel/1".into(),
            command: "sleep".into(),
            argv: vec!["/bin/sleep".into(), "20".into()],
            cwd: program.cwd.unwrap(),
            env: program.env,
            cols: 80,
            rows: 24,
        };
        let holder = Holder::new("test", "test");
        let (out, mut said) = tokio::sync::mpsc::channel(64);
        let mut pumps = BTreeMap::new();
        let first = Arc::new(Mutex::new(BTreeMap::new()));
        holder
            .handle(ToHolder::SpawnChecked { spawn, checks: Box::new(checks) }, 7, &out, &mut pumps, &first)
            .await
            .unwrap();
        while !fixture.scratch.path().join("capture-ready").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!holder.is_empty(), "holder must not report empty while a checked spawn is in flight");
        let cancel_msg = if forget { ToHolder::Forget { id: 9 } } else { ToHolder::Kill { id: 9 } };
        holder.handle(cancel_msg, 7, &out, &mut pumps, &first).await.unwrap();
        std::fs::write(fixture.scratch.path().join("capture-release"), b"go").unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(8), said.recv()).await.unwrap().unwrap();
        assert!(
            matches!(answer, FromHolder::SpawnFailed { id: 9, .. }),
            "expected cancelled SpawnFailed (forget={forget}), got {answer:?}"
        );
        assert!(holder.is_empty(), "holder should be empty once cancelled spawn finishes");
    }
}
