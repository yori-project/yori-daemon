//! S-036's SSH server and the bootstrap's other paths: the container and its
//! network are gone after a run, and after a harness that was killed; a fresh
//! install that fails part way leaves the server as it was (its `--events`
//! ending `failed`, saying what was taken back); and on a server with a user
//! manager (a stand-in: the container has none) the daemon
//! gets a user unit, and lingering is turned on only on a yes. A `yori`
//! of another commit than this harness (the checkout moved while the
//! tests ran) still gets a server build of its own version.
//!
//! Each needs Docker, and is skipped (saying so) where there is none, as
//! S-036 is. The last needs a static Linux build too (`YORI_SERVER_BUILD`,
//! or this code's, which it builds, or finds up to date, before it runs).

use crate::{as_the_daemons_end, run_with};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use yori_scenario::{RunOptions, Scenario, ScenarioFuture, World};

const CHILD: &str = "YORI_SCENARIO_SSH_CHILD";

fn docker_here() -> bool {
    let ok = Command::new("docker")
        .args(["version", "--format", "{{.Server.Version}}"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        assert!(
            std::env::var_os(yori_scenario::NEED_DOCKER_VAR).is_none(),
            "there is no Docker here, and {} says there must be",
            yori_scenario::NEED_DOCKER_VAR
        );
        eprintln!("skipped: no Docker");
    }
    ok
}

/// Whether Docker still has a container or network called `name`.
fn docker_has(kind: &str, name: &str) -> bool {
    let args: Vec<&str> = match kind {
        "container" => vec!["ps", "--all", "--quiet", "--filter"],
        _ => vec!["network", "ls", "--quiet", "--filter"],
    };
    let filter = format!("name=^{name}$");
    let out = Command::new("docker").args(&args).arg(&filter).output().unwrap();
    !String::from_utf8_lossy(&out.stdout).trim().is_empty()
}

fn run(s: &'static Scenario) -> yori_scenario::Outcome {
    // Longer than a scenario's 60 s: starting a container on a loaded
    // machine may take most of that alone.
    let opts = RunOptions { timeout: Duration::from_secs(180), report_root: None, before_cleanup: None };
    run_with(s, opts)
}

fn passed(o: &yori_scenario::Outcome) {
    assert!(o.passed, "{}\n{}", o.failure.as_deref().unwrap_or_default(), o.story);
}

static NAMES: Mutex<Option<(String, String)>> = Mutex::new(None);

fn one_server(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let laptop = w.machine("laptop").await?;
        let studio = w.server("studio").reached_from(&laptop).await?;
        let (c, n) = studio.docker_names();
        *NAMES.lock().unwrap() = Some((c.to_string(), n.to_string()));
        studio.has_no_yori().await
    })
}

static ONE_SERVER: Scenario =
    Scenario { id: "S-998", name: "one_server", tags: &["ssh"], story: "a server, and nothing else", run: one_server };

#[test]
fn a_server_and_its_network_are_gone_after_a_run() {
    if !docker_here() {
        return;
    }
    let o = run(&ONE_SERVER);
    passed(&o);
    let (container, network) = NAMES.lock().unwrap().clone().unwrap();
    assert!(!docker_has("container", &container), "{container} is still there");
    assert!(!docker_has("network", &network), "{network} is still there");
}

#[test]
fn a_killed_harness_leaves_no_server_behind() {
    if !docker_here() {
        return;
    }
    let mut harness = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "ssh::harness_with_a_server_to_be_killed", "--ignored", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = BufReader::new(harness.stdout.take().unwrap());
    let (lines, said) = std::sync::mpsc::channel();
    let reading = std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            if let Some((_, rest)) = line.split_once("ready ") {
                let _ = lines.send(rest.trim().to_string());
            }
        }
    });
    let ready = match said.recv_timeout(Duration::from_secs(180)) {
        Ok(ready) => ready,
        Err(e) => {
            let _ = harness.kill();
            panic!("the child harness wasn't ready ({e}): {:?}", harness.wait());
        }
    };
    let (container, network) = ready.split_once(' ').unwrap();
    assert!(docker_has("container", container), "{container} isn't there before the harness is killed");
    harness.kill().unwrap(); // SIGKILL: no destructors, no cleanup of its own
    harness.wait().unwrap();
    reading.join().unwrap();
    // The watchdog removes the container, then the network, each with
    // Docker, which a loaded machine makes slow: up to two minutes.
    let deadline = Instant::now() + Duration::from_secs(120);
    while (docker_has("container", container) || docker_has("network", network)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(!docker_has("container", container), "the watchdog didn't remove {container}");
    assert!(!docker_has("network", network), "the watchdog didn't remove {network}");
}

/// The harness that gets killed. Does nothing unless the test above runs it.
#[test]
#[ignore = "run only by a_killed_harness_leaves_no_server_behind"]
fn harness_with_a_server_to_be_killed() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _world = runtime.block_on(async {
        as_the_daemons_end();
        let mut w = World::new("a harness with a server, killed").unwrap();
        let laptop = w.machine("laptop").await.unwrap();
        let studio = w.server("studio").reached_from(&laptop).await.unwrap();
        let (c, n) = studio.docker_names();
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "ready {c} {n}").unwrap();
        stdout.flush().unwrap();
        w
    });
    let mut never = String::new();
    let _ = std::io::stdin().read_line(&mut never);
}

fn install_that_fails(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let laptop = w.machine("laptop").await?;
        let studio = w.server("studio").reached_from(&laptop).await?;
        let alice = w.person("alice").cli().owner_on(&laptop).await?;
        // A "build" whose daemon never starts: the install fails part way,
        // after the binary is in place. It says the version of the yori
        // alice runs, as every build does, or `yori connect` refuses it
        // first.
        laptop
            .has_as_server_build(|version| {
                format!("#!/bin/sh\n# {version}\necho this build is broken >&2\nexit 1\n").into_bytes()
            })
            .await?;
        alice.connects_over_ssh_following_its_events(&studio).await?;
        alice.is_asked_about_the_host_key_of(&studio).await?;
        alice.trusts_the_host_key().await?;
        alice.is_shown_the_plan_to_install_on(&studio).await?;
        alice.confirms_the_plan().await?;
        alice.is_told("starting its daemon on alice@studio failed").await?;
        // Why, at once: the start command failed, so the start didn't wait
        // out its 10 s for a daemon that can't come (owner, 2026-11-13).
        alice.is_told("this build is broken").await?;
        alice.is_told("`yori net` failed (exit 1)").await?;
        alice.is_told("nothing of Yori was left on alice@studio").await?;
        // `failed` ends its events, saying what it took back.
        alice
            .sees_its_events(&[
                "reaching",
                "looked",
                "plan",
                "question go-on",
                "answer go-on",
                "step copy begin",
                "step copy done",
                "step start begin",
                "failed (undone: nothing of Yori was left on alice@studio)",
            ])
            .await?;
        studio.is_as_it_was().await?;
        laptop.dials_exactly(&[]).await
    })
}

static INSTALL_THAT_FAILS: Scenario = Scenario {
    id: "S-997",
    name: "install_that_fails",
    tags: &["ssh"],
    story: "an install that fails part way",
    run: install_that_fails,
};

#[test]
fn a_fresh_install_that_fails_part_way_leaves_the_server_as_it_was() {
    if !docker_here() {
        return;
    }
    passed(&run(&INSTALL_THAT_FAILS));
}

/// The failure of 2026-11-12: the checkout moved to another commit while
/// the tests ran, and the `yori` the harness runs was built again with it,
/// so it said another version than the harness was built with; the stand-in
/// server build, stamped with the harness's own version, was refused by
/// `yori connect` before the install could fail. Here the `yori` says
/// another commit than this harness (a copy of it, its version changed), and
/// the install still gets as far as failing part way: the stand-in says
/// the version of the yori run, whatever the harness was built from.
#[test]
fn a_yori_of_another_commit_than_the_harness_still_gets_a_build_of_its_own_version() {
    if !docker_here() {
        return;
    }
    let ours = tokio::runtime::Runtime::new().unwrap().block_on(yori_scenario::yori_binary()).unwrap();
    let theirs = yori_scenario::version_of(&ours).unwrap();
    let other = another_commit(&theirs);
    let copy = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("yori-of-another-commit-{}", std::process::id()));
    let bytes = std::fs::read(&ours).unwrap();
    let (from, to) = (theirs.as_bytes(), other.as_bytes());
    let mut changed = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at..].starts_with(from) {
            changed.extend_from_slice(to);
            at += from.len();
        } else {
            changed.push(bytes[at]);
            at += 1;
        }
    }
    // Signed again on macOS, which kills a binary whose bytes no longer match its signature.
    yori_scenario::write_executable(&copy, &changed).unwrap();
    let said = yori_scenario::version_of(&copy).unwrap();
    assert_eq!(said, other, "the copy should say the other commit");
    // The install that fails, run by a harness of its own on the copy.
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "ssh::a_fresh_install_that_fails_part_way_leaves_the_server_as_it_was", "--nocapture"])
        .args(["--test-threads=1"])
        .env("YORI_BIN", &copy)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&copy);
    let out = format!("{}{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
    assert!(child.status.success(), "the install that fails, on a yori of another commit, failed:\n{out}");
    assert!(out.contains("1 passed"), "the install that fails didn't run:\n{out}");
}

/// `version` (`0.4.11+0ae30c8.local`) with another commit of the same
/// length, so a build holding it can be changed in place.
fn another_commit(version: &str) -> String {
    let (release, meta) = version.split_once('+').expect("a version with a commit");
    let (commit, rest) = meta.split_at(7);
    assert!(commit.bytes().all(|b| b.is_ascii_hexdigit()), "{version} has no commit");
    let other: String = commit.chars().map(|c| if c == 'f' { 'e' } else { 'f' }).collect();
    format!("{release}+{other}{rest}")
}

/// What the user manager test saw, for the assertions after the run.
static CALLS: Mutex<Option<String>> = Mutex::new(None);
static UNIT: Mutex<Option<String>> = Mutex::new(None);

fn with_a_user_manager(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let laptop = w.machine("laptop").await?;
        let studio = w.server("studio").reached_from(&laptop).await?;
        studio.fakes_a_user_manager().await?;
        let alice = w.person("alice").cli().owner_on(&laptop).await?;
        laptop.has_the_server_builds().await?;
        alice.connects_over_ssh(&studio).await?;
        alice.is_asked_about_the_host_key_of(&studio).await?;
        alice.trusts_the_host_key().await?;
        alice.is_shown_the_plan_to_install_on(&studio).await?;
        alice
            .is_told_before_answering("start its daemon with a user unit, ~/.config/systemd/user/yori-daemon.service")
            .await?;
        alice.confirms_the_plan().await?;
        alice.is_told("started its daemon with the user unit yori-daemon.service").await?;
        // Lingering is off: she is told what that means, and asked. No.
        alice.is_told("Run `loginctl enable-linger alice` there? [y/N]").await?;
        alice.answers("n").await?;
        alice.is_told("lingering stays off").await?;
        alice.is_told_it_installed_and_connected_to(&studio).await?;
        *UNIT.lock().unwrap() = studio.file(".config/systemd/user/yori-daemon.service").await?;
        let before_yes = studio.user_manager_calls().await?;
        // Again, the same build: nothing to copy; asked again. Yes.
        alice.connects_over_ssh(&studio).await?;
        alice.is_told_before_answering("it is this build already").await?;
        alice.confirms_the_plan().await?;
        alice.is_told("Run `loginctl enable-linger alice` there? [y/N]").await?;
        alice.answers("y").await?;
        alice.is_told("lingering is on for alice").await?;
        let calls = studio.user_manager_calls().await?;
        *CALLS.lock().unwrap() = Some(format!("{before_yes}---\n{calls}"));
        // Removing it removes the unit, and leaves the server as it was.
        alice.removes_yori_from(&studio).await?;
        alice.is_told_before_answering("its user unit").await?;
        alice.confirms_the_plan().await?;
        alice.is_told("removed Yori from studio").await?;
        studio.is_as_it_was().await
    })
}

static WITH_A_USER_MANAGER: Scenario = Scenario {
    id: "S-996",
    name: "with_a_user_manager",
    tags: &["ssh"],
    story: "a server with a user manager",
    run: with_a_user_manager,
};

#[test]
fn a_server_with_a_user_manager_gets_a_unit_and_lingers_only_on_a_yes() {
    if !docker_here() {
        return;
    }
    // `YORI_SERVER_BUILD`, or this code's own static build, built (or
    // found up to date: cargo builds nothing when nothing changed) before
    // the scenario starts, never one left in the target directory: one of
    // an earlier commit would be built afresh inside the scenario, past its
    // 60 s on a cold target, and none at all would skip it. Skipped, saying
    // why, where there can be none (no musl target installed).
    if std::env::var_os(yori_scenario::SERVER_BUILD_VAR).is_none()
        && let Err(why) = yori_daemon_scenarios::build_server_yori()
    {
        eprintln!("skipped: {why}");
        return;
    }
    let o = run(&WITH_A_USER_MANAGER);
    passed(&o);
    let unit = UNIT.lock().unwrap().clone().expect("the unit was written");
    assert!(unit.contains("ExecStart=%h/.local/bin/yori daemon"), "{unit}");
    let calls = CALLS.lock().unwrap().clone().unwrap();
    let (before_yes, after) = calls.split_once("---\n").unwrap();
    assert!(before_yes.contains("systemctl --user enable --now yori-daemon.service"), "{calls}");
    assert!(!before_yes.contains("enable-linger"), "lingering was turned on without a yes:\n{calls}");
    assert_eq!(after.matches("loginctl enable-linger alice").count(), 1, "{calls}");
}
