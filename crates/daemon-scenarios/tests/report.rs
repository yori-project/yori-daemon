//! Run folders: a
//! deliberately broken expectation produces a report an agent can fix
//! from without rerunning, a pass keeps its story and one-line summary in
//! its own folder, and the last five failures and the last five passes of
//! one id are kept apart, even when runs finish together.
//!
//! The scenarios here are test-only and not in the catalog. Each test has
//! its own report root in the system temp directory and deletes it.

use crate::run_with;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use yori_daemon_scenarios::InProcessMachines as _;
use yori_scenario::{
    Outcome, PASS_SUMMARY, PASSES_KEPT, Program, REPORTS_KEPT, Role, RunOptions, Scenario, ScenarioFuture, World,
};

/// A report root of one test, deleted when the test ends, even by a panic.
struct Root(PathBuf);

impl Root {
    fn new(test: &str) -> Root {
        let root = std::env::temp_dir().join(format!("yori-report-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Root(root)
    }

    /// Run folders under this root, as `RunOptions::for_scenario` makes
    /// them under `target`.
    fn options(&self) -> RunOptions {
        RunOptions { timeout: Duration::from_secs(60), report_root: Some(self.0.clone()), before_cleanup: None }
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}\n{text}", path.display()))
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The deliberate mistake: Kai, an editor, expects his typing to reach the
/// program without anyone handing him control. The daemon (rightly) drops
/// it, because Alice drives.
fn editor_types_without_control(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let studio = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&studio).await?;
        let kai = w.person("kai").joins(&studio, Role::Editor).await?;
        let t = alice.start(&studio, "pair", Program::Shell).await?;
        alice.attach(&t).await?;
        kai.attach(&t).await?;
        alice
            .types(&t, "printf '\\033]2;pair-%s\\007\\033[31mRED%sX\\033[0m\\n' title 2; echo from-alice-$((40+2))\r")
            .await?;
        kai.sees(&t, "from-alice-42").await?;
        kai.types(&t, "echo from-kai-$((6*7))\r").await?;
        alice.sees(&t, "from-kai-42").within(Duration::from_millis(500)).await?;
        Ok(())
    })
}

static EDITOR_TYPES: Scenario = Scenario {
    id: "S-990",
    name: "editor_types_without_control",
    tags: &[],
    story: "an editor's typing reaches the program without being handed control",
    run: editor_types_without_control,
};

#[test]
fn a_broken_expectation_leaves_a_report_to_fix_it_from() {
    let root = Root::new("useful");
    let o = run_with(&EDITOR_TYPES, root.options());
    assert!(!o.passed);
    let dir = o.report_dir.clone().expect("a failed run has a report folder");
    assert_eq!(dir.parent(), Some(root.0.join("S-990").as_path()), "{}", dir.display());

    let r = json(&dir.join("report.json"));
    assert_eq!(r["schema"], 1);
    assert_eq!(r["id"], "S-990");
    assert_eq!(r["name"], "editor_types_without_control");
    assert_eq!(r["passed"], false);
    assert!(r["seconds"].as_f64().unwrap() > 0.0, "{r:#}");
    assert!(r["started_at"].as_str().unwrap().ends_with('Z'), "{r:#}");

    // Which step failed, the expectation, and what was seen instead.
    let failed = &r["failed_step"];
    assert_eq!(failed["result"], "failed", "{r:#}");
    assert_eq!(failed["who"], "alice");
    assert_eq!(failed["what"], "sees \"from-kai-42\" in pair");
    assert_eq!(failed["expected"], "alice sees \"from-kai-42\" in pair");
    let seen = failed["seen"].as_str().unwrap();
    assert!(seen.contains("still not so after 0.50 s"), "{seen}");
    assert!(
        seen.contains("screen (80x24):") && seen.contains("from-alice-42"),
        "the screen is in what was seen: {seen}"
    );
    assert!(seen.contains("driver: alice (them)"), "the driver says why: {seen}");
    // Members come by id, which is random: either order.
    let members = ["members: alice (owner), kai (editor)", "members: kai (editor), alice (owner)"];
    assert!(members.iter().any(|m| seen.contains(m)), "{seen}");

    // Every step, in order, with its timing; the failed one is the last.
    let steps = r["steps"].as_array().unwrap();
    let index = failed["index"].as_u64().unwrap() as usize;
    assert_eq!(index, steps.len(), "{r:#}");
    assert_eq!(steps[index - 1]["result"], "failed");
    let typed = steps.iter().find(|s| s["who"] == "kai" && s["what"].as_str().unwrap().starts_with("types")).unwrap();
    assert_eq!(typed["result"], "passed", "Kai's typing was sent: {typed}");
    assert!(steps.iter().all(|s| s["at_seconds"].is_f64() && s["seconds"].is_f64()), "{r:#}");

    assert_eq!(o.story_path, Some(dir.join("story.md")), "the story is in the report");
    let story = read(&dir.join("story.md"));
    assert!(story.contains("**FAILED**"), "{story}");
    assert!(story.contains("kai types \"echo from-kai-$((6*7))\" and presses Enter."), "{story}");

    // Each person's last screen, as text and with colours, their titles and presence.
    let person = |name: &str| r["people"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap().clone();
    let (alice, kai) = (person("alice"), person("kai"));
    assert_eq!(kai["role"], "editor");
    let screen = &alice["screens"][0];
    assert_eq!(screen["terminal"], "pair");
    assert_eq!(screen["text"], "alice/pair.screen.txt");
    assert_eq!((screen["cols"].as_u64(), screen["rows"].as_u64()), (Some(80), Some(24)));
    let text = read(&dir.join("alice/pair.screen.txt"));
    assert!(text.contains("from-alice-42") && !text.contains("from-kai-42"), "{text}");
    assert!(text.contains("RED2X") && !text.contains("\x1b"), "the text screen has no colours: {text:?}");
    // The program printed RED2X in red: the coloured screen has it in red.
    let ansi = String::from_utf8(std::fs::read(dir.join(screen["ansi"].as_str().unwrap())).unwrap()).unwrap();
    // Red may be written as SGR 31 or as palette entry 1 (38;5;1).
    assert!(ansi.contains("\x1b[31mRED2X") || ansi.contains("\x1b[38;5;1mRED2X"), "{ansi:?}");
    assert!(dir.join("kai/pair.screen.txt").is_file());
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&dir.join("kai")), mode(&dir.join("studio"))), (0o700, 0o700, 0o700));
        assert_eq!(mode(&dir.join("report.json")), 0o600);
    }

    let titles = read(&dir.join(kai["titles"].as_str().unwrap()));
    assert!(titles.lines().any(|l| l.ends_with("\tpair\tpair-title")), "{titles:?}");

    let presence = read(&dir.join("kai/presence.jsonl"));
    // What Kai was shown while he typed: Alice driving, him an editor. (The
    // last line may be from when the run ended and people left.)
    let changes: Vec<Value> = presence.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(
        changes.iter().any(|p| p["terminal"] == "pair"
            && p["driver"] == "alice"
            && p["members"].as_array().unwrap().iter().any(|m| m["name"] == "kai" && m["role"] == "editor")),
        "{presence}"
    );

    // An in-process machine's daemon logs to its home, like a process
    // machine's, every line tagged with the machine.
    let studio = &r["machines"][0];
    assert_eq!((studio["name"].as_str(), studio["mode"].as_str()), (Some("studio"), Some("in-process")));
    assert_eq!(studio["daemon_log"], "studio/daemon.log", "{r:#}");
    let log = read(&dir.join("studio/daemon.log"));
    assert!(
        log.lines().next().is_some_and(|l| l.starts_with("[studio] yori: in-process daemon listening on ")),
        "{log}"
    );
    assert!(log.lines().all(|l| l.starts_with("[studio] ")), "every line is tagged: {log}");

    assert!(!o.transcript.root.exists(), "the scratch root is deleted after the report");
}

/// A process machine: its home, with `daemon.log`, is copied in. Bob, at
/// the command line, has his screen and titles in it too.
fn waits_for_what_never_comes(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let studio = w.machine("studio").await?;
        let alice = w.person("alice").owner_on(&studio).await?;
        let bob = w.person("bob").cli().owner_on(&studio).await?;
        let t = alice.start(&studio, "demo", Program::Cat).await?;
        alice.attach(&t).await?;
        bob.attach(&t).await?;
        alice.types(&t, "hello\r").await?;
        bob.sees(&t, "hello").await?;
        alice.sees(&t, "goodbye").within(Duration::from_millis(500)).await?;
        Ok(())
    })
}

static NEVER_COMES: Scenario = Scenario {
    id: "S-991",
    name: "waits_for_what_never_comes",
    tags: &[],
    story: "an owner waits for text that never comes",
    run: waits_for_what_never_comes,
};

#[test]
fn a_process_machine_s_home_and_daemon_log_are_in_the_report() {
    let root = Root::new("process");
    let o = run_with(&NEVER_COMES, root.options());
    assert!(!o.passed);
    let dir = o.report_dir.clone().expect("a report folder");
    let r = json(&dir.join("report.json"));
    let studio = &r["machines"][0];
    assert_eq!(studio["mode"], "process", "{r:#}");
    assert_eq!(studio["daemon_log"], "studio/daemon.log", "{r:#}");
    assert!(dir.join("studio/daemon.log").is_file());
    let skipped = studio["skipped"].as_array().unwrap();
    assert!(skipped.iter().any(|s| s["path"] == "daemon.sock" && s["why"] == "a socket"), "{skipped:?}");
    assert!(std::fs::symlink_metadata(dir.join("studio/daemon.sock")).is_err(), "sockets aren't copied");
    assert!(read(&dir.join("alice/demo.screen.txt")).contains("hello"));

    // A CLI person's real screen and window titles, and their client kind.
    let person = |name: &str| r["people"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap().clone();
    assert_eq!(person("alice")["client"], "protocol", "{r:#}");
    let bob = person("bob");
    assert_eq!((bob["client"].as_str(), bob["role"].as_str()), (Some("cli"), Some("owner")), "{r:#}");
    assert_eq!(bob["screens"][0]["text"], "bob/demo.screen.txt", "{r:#}");
    assert!(read(&dir.join("bob/demo.screen.txt")).contains("hello"));
    assert!(dir.join("bob/demo.screen.ansi").is_file());
    let titles = read(&dir.join(bob["titles"].as_str().unwrap()));
    assert!(
        // Bob is another window of this machine's owners: he drives with
        // Alice, and she is him, not someone with him (D26).
        titles.lines().any(|l| l.ends_with("\tdemo\tyori demo · you drive · ^] ? keys")),
        "{titles:?}"
    );
    assert!(!o.transcript.root.exists(), "the scratch root is deleted after the report");
}

/// Fails at once: a check that doesn't wait.
fn fails_at_once(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let studio = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&studio).await?;
        let t = alice.start(&studio, "demo", Program::Cat).await?;
        alice.attach(&t).await?;
        alice.types(&t, "secret\r").await?;
        alice.sees(&t, "secret").await?;
        alice.never_saw(&t, "secret")?;
        Ok(())
    })
}

static FAILS_AT_ONCE: Scenario =
    Scenario { id: "S-992", name: "fails_at_once", tags: &[], story: "fails at once", run: fails_at_once };

/// The finished folders of `id` under `root`, sorted (names sort in time order).
fn folders(root: &Root, id: &str) -> Vec<PathBuf> {
    let mut left: Vec<PathBuf> = std::fs::read_dir(root.0.join(id)).unwrap().map(|e| e.unwrap().path()).collect();
    left.sort();
    left
}

#[test]
fn runs_of_one_id_finishing_together_keep_the_last_five() {
    let root = Root::new("together");
    let outcomes: Vec<Outcome> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..8).map(|_| scope.spawn(|| run_with(&FAILS_AT_ONCE, root.options()))).collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let mut dirs: Vec<PathBuf> = outcomes.iter().map(|o| o.report_dir.clone().expect("a report folder")).collect();
    dirs.sort();
    dirs.dedup();
    assert_eq!(dirs.len(), 8, "every run had its own folder: {dirs:?}");

    // What's left: exactly the five newest by name, whichever run pruned
    // last, each with its own run's whole story, and nothing half-written
    // or shared beside them.
    let left = folders(&root, "S-992");
    assert_eq!(left, dirs[dirs.len() - REPORTS_KEPT..], "{left:?}");
    for dir in &left {
        let r = json(&dir.join("report.json"));
        assert_eq!(r["failed_step"]["what"], "never saw \"secret\" in demo", "{r:#}");
        assert_eq!(r["failed_step"]["expected"], "alice never saw \"secret\" in demo", "{r:#}");
        assert!(r["failed_step"]["seen"].as_str().unwrap().contains("alice saw \"secret\" in demo"), "{r:#}");
        let o = outcomes.iter().find(|o| o.report_dir.as_ref() == Some(dir)).unwrap();
        assert_eq!(read(&dir.join("story.md")), o.story, "the story is this run's, whole");
    }
}

fn passes(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let studio = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&studio).await?;
        let t = alice.start(&studio, "demo", Program::Cat).await?;
        alice.attach(&t).await?;
        alice.types(&t, "fine\r").await?;
        alice.sees(&t, "fine").await?;
        Ok(())
    })
}

static PASSES: Scenario = Scenario { id: "S-993", name: "passes", tags: &[], story: "passes", run: passes };

/// Shares S-992 with [`FAILS_AT_ONCE`], as two client kinds of one story do.
static PASSES_TOO: Scenario = Scenario { id: "S-992", name: "passes_too", tags: &[], story: "passes", run: passes };

#[test]
fn a_pass_keeps_its_story_and_summary_in_its_own_folder() {
    let root = Root::new("pass");
    let o = run_with(&PASSES, root.options());
    assert!(o.passed, "{:?}", o.failure);
    let dir = o.report_dir.clone().expect("a pass has its own folder");
    assert_eq!(folders(&root, "S-993"), std::slice::from_ref(&dir), "and nothing beside it");
    assert_eq!(o.story_path, Some(dir.join("story.md")));
    let mut files: Vec<String> =
        std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    files.sort();
    assert_eq!(files, ["story.md", PASS_SUMMARY]);

    let story = read(&dir.join("story.md"));
    assert_eq!(story, o.story);
    assert!(story.contains("**Passed**") && story.contains("alice sees \"fine\" in demo."), "{story}");
    let line = read(&dir.join(PASS_SUMMARY));
    assert_eq!(line.lines().count(), 1, "{line:?}");
    let fields: Vec<&str> = line.split_whitespace().collect();
    assert_eq!(fields[1..4], ["pass", "S-993", "passes"], "{line:?}");
    assert!(fields[0].ends_with('Z') && fields[4].parse::<f64>().is_ok() && fields[5] == "s", "{line:?}");
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&dir.join("story.md")), mode(&dir.join(PASS_SUMMARY))), (0o700, 0o600, 0o600));
    }
    assert!(!o.transcript.root.exists(), "the scratch root is deleted after the folder is written");
}

#[test]
fn passes_and_failures_of_one_id_are_kept_apart_even_when_they_finish_together() {
    let root = Root::new("apart");
    // Failures first, then many more passes, as `--repeat 20` leaves them
    // when an early run fails: the passes never prune the failures.
    let early: Vec<Outcome> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..2).map(|_| scope.spawn(|| run_with(&FAILS_AT_ONCE, root.options()))).collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let passes: Vec<Outcome> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..12).map(|_| scope.spawn(|| run_with(&PASSES_TOO, root.options()))).collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let kept_failures: Vec<PathBuf> = early.iter().map(|o| o.report_dir.clone().unwrap()).collect();
    let left = folders(&root, "S-992");
    for dir in &kept_failures {
        assert!(left.contains(dir), "a failure was pruned by passes: {left:?}");
    }
    assert_eq!(left.len(), kept_failures.len() + PASSES_KEPT, "{left:?}");

    // Now both at once: every run its own folder, and the newest five of
    // each kind left.
    let mixed: Vec<Outcome> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..16)
            .map(|i| {
                let s = if i % 2 == 0 { &FAILS_AT_ONCE } else { &PASSES_TOO };
                let opts = root.options();
                scope.spawn(move || run_with(s, opts))
            })
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let all: Vec<&Outcome> = early.iter().chain(&passes).chain(&mixed).collect();
    let mut every: Vec<PathBuf> = all.iter().map(|o| o.report_dir.clone().expect("every run has a folder")).collect();
    every.sort();
    every.dedup();
    assert_eq!(every.len(), all.len(), "no two runs shared a folder");
    let newest = |passed: bool, keep: usize| {
        let mut dirs: Vec<PathBuf> =
            all.iter().filter(|o| o.passed == passed).map(|o| o.report_dir.clone().unwrap()).collect();
        dirs.sort();
        dirs.split_off(dirs.len() - keep)
    };
    let mut expected = [newest(false, REPORTS_KEPT), newest(true, PASSES_KEPT)].concat();
    expected.sort();
    let left = folders(&root, "S-992");
    assert_eq!(left, expected, "the newest five of each kind");
    for dir in &left {
        let o = all.iter().find(|o| o.report_dir.as_ref() == Some(dir)).unwrap();
        assert_eq!(dir.join("report.json").is_file(), !o.passed, "{}", dir.display());
        assert_eq!(dir.join(PASS_SUMMARY).is_file(), o.passed, "{}", dir.display());
        assert_eq!(read(&dir.join("story.md")), o.story, "each folder has its own run's whole story");
    }
}

#[test]
fn a_report_that_cant_be_written_says_why_and_the_run_still_cleans_up() {
    let root = Root::new("unwritable");
    // The report root is a file, so no report folder can be made under it.
    let file = root.0.join("not-a-folder");
    std::fs::write(&file, "").unwrap();
    let opts = RunOptions { report_root: Some(file.clone()), ..root.options() };
    let o = run_with(&FAILS_AT_ONCE, opts);
    assert!(!o.passed);
    assert_eq!((o.report_dir.as_ref(), o.story_path.as_ref()), (None, None));
    let why = o.failure.as_deref().unwrap();
    assert!(why.starts_with("alice saw \"secret\" in demo"), "the run's own failure comes first: {why}");
    assert!(why.contains("(and the failure report couldn't be written: making "), "{why}");
    assert!(!o.transcript.root.exists(), "the scratch root is still deleted");
    assert_eq!(read(&file), "", "nothing was written over the file");
}

/// Terminals whose names are long, or differ only in case.
fn awkward_terminal_names(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let studio = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&studio).await?;
        let long = "t".repeat(250);
        for (name, marker) in [("Pair", "upper"), ("pair", "lower"), (long.as_str(), "long")] {
            let t = alice.start(&studio, name, Program::Cat).await?;
            alice.attach(&t).await?;
            alice.types(&t, &format!("in-{marker}\r")).await?;
            alice.sees(&t, &format!("in-{marker}")).await?;
        }
        let t = alice.start(&studio, "last", Program::Cat).await?;
        alice.never_saw(&t, "anything")?; // never attached: fails at once
        Ok(())
    })
}

static AWKWARD: Scenario = Scenario {
    id: "S-994",
    name: "awkward_terminal_names",
    tags: &[],
    story: "terminal names a filesystem might not take",
    run: awkward_terminal_names,
};

#[test]
fn long_and_differently_cased_terminal_names_get_their_own_files() {
    let root = Root::new("names");
    let o = run_with(&AWKWARD, root.options());
    assert!(!o.passed);
    let dir = o.report_dir.clone().expect("a report folder, whatever the names");
    let r = json(&dir.join("report.json"));
    assert_eq!(r["skipped"], serde_json::json!([]), "{r:#}");
    let screens = r["people"][0]["screens"].as_array().unwrap();
    let files: Vec<&str> = screens.iter().map(|s| s["text"].as_str().unwrap()).collect();
    assert_eq!(files[..2], ["alice/Pair.screen.txt", "alice/pair-2.screen.txt"], "{r:#}");
    for (file, marker) in files.iter().zip(["in-upper", "in-lower", "in-long"]) {
        assert!(file.len() < 100, "{file}");
        assert!(read(&dir.join(file)).contains(marker), "{file}");
    }
}
