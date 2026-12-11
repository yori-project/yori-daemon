//! Tests of the runner: selection, parallel runs, the fast budget, its lines
//! for people and as JSON, the builds it finds, and what runs leave in the
//! runtime folder.

use super::builds::{built_executable, cargo_target_dir_of};
use super::*;
use crate::{ScenarioFuture, World};

#[test]
fn what_a_run_adds_to_the_runtime_folders_yori_entries_is_found_and_nothing_else() {
    let root = std::env::temp_dir().join(format!("yori-runtime-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("yori-1000/put/old")).unwrap();
    std::fs::create_dir_all(root.join("other")).unwrap();
    let before = yori_entries(&root);
    assert!(before.contains(&root.join("yori-1000/put/old")), "{before:?}");
    std::fs::create_dir_all(root.join("yori-1000/put/0123456789abcdef")).unwrap();
    std::fs::write(root.join("yori-1000/put/0123456789abcdef/shot.png"), b"x").unwrap();
    std::fs::write(root.join("other/not-ours"), b"x").unwrap();
    let added = added_to_runtime(&root, &before);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        added,
        [root.join("yori-1000/put/0123456789abcdef"), root.join("yori-1000/put/0123456789abcdef/shot.png")]
    );
}
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

fn nothing(_: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async { Ok(()) })
}

static ONE: Scenario = Scenario { id: "S-001", name: "one", tags: &["fast", "sharing"], story: "one", run: nothing };
static TWO_P: Scenario =
    Scenario { id: "S-002", name: "two_protocol", tags: &["fast", "protocol"], story: "two", run: nothing };
static TWO_C: Scenario = Scenario { id: "S-002", name: "two_cli", tags: &["cli"], story: "two", run: nothing };
static SLOW: Scenario = Scenario { id: "S-003", name: "slow", tags: &["network"], story: "three", run: nothing };

const LONG: Duration = Duration::from_secs(60);

fn catalog() -> Vec<&'static Scenario> {
    vec![&ONE, &TWO_P, &TWO_C, &SLOW]
}

fn names(found: &[&Scenario]) -> Vec<&'static str> {
    found.iter().map(|s| s.name).collect()
}

fn outcome(s: &'static Scenario, passed: bool) -> Outcome {
    let mut o = failed_run(s, Duration::from_millis(1250), String::new());
    o.passed = passed;
    o.failure = (!passed).then(|| "expected: alice sees \"x\"\n| a \"quoted\" \\ line\u{1b}[0m".to_string());
    o.story_path = Some(PathBuf::from("/w/target/scenarios/S-001/20261103T101500.000000Z/story.md"));
    o.report_dir = Some(PathBuf::from("/w/target/scenarios/S-001/20261103T101500.000000Z"));
    o
}

fn tally(runs: usize, planned: usize, fast: bool) -> Tally {
    Tally { id: "S-001", name: "one", runs, passed: 0, pending: 0, skipped: 0, planned, fast }
}

#[test]
fn ids_select_every_scenario_with_that_id_in_catalog_order() {
    let ids = Selection::Ids(vec!["S-002".into(), "S-001".into(), "S-002".into()]);
    assert_eq!(names(&select(&catalog(), &ids).unwrap()), ["one", "two_protocol", "two_cli"]);
}

#[test]
fn a_tag_selects_the_scenarios_that_carry_it() {
    let fast = Selection::Tag("fast".into());
    assert_eq!(names(&select(&catalog(), &fast).unwrap()), ["one", "two_protocol"]);
    assert_eq!(select(&catalog(), &Selection::All).unwrap().len(), 4);
}

#[test]
fn an_unknown_id_is_an_error_and_never_runs_everything() {
    let e = select(&catalog(), &Selection::Ids(vec!["S-001".into(), "S-099".into()])).unwrap_err();
    assert_eq!(e.to_string(), "no scenario \"S-099\"; `list` shows them");
    let e = select(&catalog(), &Selection::Ids(vec!["s-001".into(), "S-9".into()])).unwrap_err();
    assert_eq!(e.to_string(), "no scenarios \"s-001\", \"S-9\"; `list` shows them");
    assert!(select(&catalog(), &Selection::Ids(Vec::new())).is_err());
}

#[test]
fn an_unknown_tag_is_an_error_that_lists_the_tags() {
    let e = select(&catalog(), &Selection::Tag("quick".into())).unwrap_err();
    assert_eq!(e.to_string(), "no scenario is tagged \"quick\"; the tags are cli, fast, network, protocol, sharing");
}

#[test]
fn a_passing_run_is_one_json_object_with_its_folder_and_no_failure() {
    assert_eq!(
        json_line(&outcome(&ONE, true), &tally(1, 1, true)),
        r#"{"id":"S-001","name":"one","passed":true,"seconds":1.250,"report_dir":"/w/target/scenarios/S-001/20261103T101500.000000Z"}"#
    );
    let mut no_folder = outcome(&ONE, true);
    no_folder.report_dir = None;
    assert_eq!(
        json_line(&no_folder, &tally(1, 1, true)),
        r#"{"id":"S-001","name":"one","passed":true,"seconds":1.250}"#
    );
}

#[test]
fn a_failing_run_carries_its_failure_and_report_folder_escaped() {
    let line = json_line(&outcome(&ONE, false), &tally(1, 1, true));
    assert_eq!(
        line,
        r#"{"id":"S-001","name":"one","passed":false,"seconds":1.250,"failure":"expected: alice sees \"x\"\n| a \"quoted\" \\ line\u001b[0m","report_dir":"/w/target/scenarios/S-001/20261103T101500.000000Z"}"#
    );
    assert!(!line.contains('\n'), "one object per line");
}

#[test]
fn a_fast_scenario_over_its_budget_is_flagged_and_still_passes() {
    let mut slow = outcome(&ONE, true);
    slow.took = FAST_BUDGET;
    assert!(over_fast_budget(&slow, &tally(1, 1, true)));
    assert!(json_line(&slow, &tally(1, 1, true)).ends_with(r#","over_fast_budget":true}"#));
    assert!(json_line(&slow, &tally(1, 1, true)).contains(r#""passed":true"#));
    assert_eq!(
        fast_budget_line(&slow, &tally(3, 20, true)).as_deref(),
        Some("SLOW S-001 one took 5.00 s, over the 5 s budget for a fast scenario (run 3 of 20)")
    );
    assert_eq!(
        fast_budget_line(&slow, &tally(1, 1, true)).as_deref(),
        Some("SLOW S-001 one took 5.00 s, over the 5 s budget for a fast scenario")
    );
    // Not tagged fast: no budget.
    assert!(!over_fast_budget(&slow, &tally(1, 1, false)));
    assert_eq!(fast_budget_line(&slow, &tally(1, 1, false)), None);
    assert!(!json_line(&slow, &tally(1, 1, false)).contains("over_fast_budget"));
    // Under it: nothing.
    slow.took = FAST_BUDGET - Duration::from_millis(1);
    assert!(!over_fast_budget(&slow, &tally(1, 1, true)));
    assert!(!json_line(&slow, &tally(1, 1, true)).contains("over_fast_budget"));
    assert_eq!(FAST_BUDGET, Duration::from_secs(5));
}

#[test]
fn a_listed_scenario_is_one_json_object() {
    assert_eq!(
        list_json_line(&TWO_P),
        r#"{"id":"S-002","name":"two_protocol","tags":["fast","protocol"],"story":"two"}"#
    );
}

#[test]
fn the_list_tells_two_scenarios_with_one_id_apart() {
    let lines = list_lines(&[&TWO_P, &TWO_C]);
    assert_eq!(lines, ["S-002  two_protocol  fast,protocol  two", "S-002  two_cli       cli            two"]);
}

#[test]
fn the_yori_cargo_built_is_the_one_used() {
    let messages = concat!(
        r#"{"reason":"compiler-artifact","target":{"kind":["custom-build"],"name":"build-script-build"},"executable":null}"#,
        "\n",
        r#"{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"yori_daemon"},"filenames":["/x/libyori_daemon.rlib"],"executable":null,"fresh":true}"#,
        "\n",
        r#"{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"yori"},"executable":"/tmp/my \"odd\" dir\\t/debug/yori","fresh":false}"#,
        "\n",
        r#"{"reason":"build-finished","success":true}"#,
    );
    assert_eq!(built_executable(messages, "yori"), Some(PathBuf::from("/tmp/my \"odd\" dir\\t/debug/yori")));
    assert_eq!(built_executable(messages, "yori-scenario"), None);
    assert_eq!(built_executable(r#"{"reason":"build-finished","success":true}"#, "yori"), None);
}

#[test]
fn the_build_goes_to_the_target_dir_the_runner_sits_in() {
    let root = std::env::temp_dir().join(format!("yori-runner-test-{}", std::process::id()));
    let target = root.join("elsewhere");
    std::fs::create_dir_all(target.join("debug/deps")).unwrap();
    // Tagged as cargo tags it: the root, and each triple's own folder.
    let triple = target.join("x86_64-unknown-linux-gnu");
    std::fs::create_dir_all(triple.join("debug/deps")).unwrap();
    for tagged in [&target, &triple] {
        std::fs::write(tagged.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55").unwrap();
    }

    let found = (
        cargo_target_dir_of(&target.join("debug/yori-scenario")),
        cargo_target_dir_of(&target.join("debug/deps/yori_scenario-0123")),
        cargo_target_dir_of(&target.join("x86_64-unknown-linux-gnu/debug/yori-scenario")),
        cargo_target_dir_of(&target.join("x86_64-unknown-linux-gnu/debug/deps/yori_scenario-0123")),
        // Deep enough that every folder searched is inside `root`, which
        // holds no target directory's files.
        cargo_target_dir_of(&root.join("opt/tools/bin/yori-scenario")),
    );
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(found, (Some(target.clone()), Some(target.clone()), Some(target.clone()), Some(target), None));
}

#[test]
fn a_target_dir_made_before_cargo_wrote_its_tag_is_found_by_its_compiler_cache() {
    let root = std::env::temp_dir().join(format!("yori-runner-untagged-{}", std::process::id()));
    let target = root.join("target");
    std::fs::create_dir_all(target.join("debug/deps")).unwrap();
    std::fs::write(target.join(".rustc_info.json"), "{}").unwrap();
    // A triple's folder still gets its tag when its build makes it.
    let triple = target.join("x86_64-unknown-linux-gnu");
    std::fs::create_dir_all(triple.join("debug/deps")).unwrap();
    std::fs::write(triple.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55").unwrap();

    let found = (
        cargo_target_dir_of(&target.join("debug/deps/yori_scenario-0123")),
        cargo_target_dir_of(&triple.join("debug/deps/yori_scenario-0123")),
    );
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(found, (Some(target.clone()), Some(target)));
}

#[test]
fn every_repeat_of_every_scenario_runs_and_is_tallied() {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let mut seen = Vec::new();
    let ran_by_runs = Arc::clone(&ran);
    let summary = run_many(
        &[&ONE, &TWO_P],
        3,
        4,
        LONG,
        move |s| {
            ran_by_runs.lock().unwrap().push(s.name);
            outcome(s, s.name == "one")
        },
        |o, t| {
            seen.push((o.name, t.runs, t.passed));
            ControlFlow::Continue(())
        },
    );
    assert_eq!(ran.lock().unwrap().len(), 6);
    assert_eq!(seen.len(), 6);
    assert_eq!(summary.planned, 6);
    let counts: Vec<_> = summary.tallies.iter().map(|t| (t.id, t.runs, t.passed, t.fast)).collect();
    assert_eq!(counts, [("S-001", 3, 3, true), ("S-002", 3, 0, true)]);
    let not_fast = run_many(&[&SLOW], 1, 1, LONG, |s| outcome(s, true), |_, _| ControlFlow::Continue(()));
    assert!(!not_fast.tallies[0].fast);
    assert!(!summary.all_passed());
    let text = human_summary(&summary);
    assert!(text.contains("  S-001 one: 3 of 3 passed"), "{text}");
    assert!(text.contains("! S-002 two_protocol: 0 of 3 passed"), "{text}");
    assert!(text.contains("6 runs: 3 passed, 3 failed"), "{text}");
    assert!(!text.contains("fast budget"), "{text}");
    let over = Summary { over_fast_budget: 2, ..summary };
    assert!(human_summary(&over).ends_with("; 2 runs over the fast budget (5 s)"), "{}", human_summary(&over));
}

#[test]
fn no_more_than_jobs_runs_happen_at_once_and_never_on_the_callers_thread() {
    let counts = Arc::new((AtomicUsize::new(0), AtomicUsize::new(0)));
    let caller = std::thread::current().id();
    let seen = Arc::clone(&counts);
    let summary = run_many(
        &[&ONE],
        12,
        3,
        LONG,
        move |s| {
            let (now, most) = &*seen;
            let at_once = now.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(at_once, Ordering::SeqCst);
            assert_ne!(std::thread::current().id(), caller);
            now.fetch_sub(1, Ordering::SeqCst);
            outcome(s, true)
        },
        |_, _| ControlFlow::Continue(()),
    );
    assert!(summary.all_passed(), "{}", human_summary(&summary));
    assert_eq!(summary.jobs, 3);
    let most = counts.1.load(Ordering::SeqCst);
    assert!((1..=3).contains(&most), "{most} at once");
}

#[test]
fn jobs_never_exceed_the_runs() {
    let summary = run_many(&[&ONE], 1, 8, LONG, |s| outcome(s, true), |_, _| ControlFlow::Continue(()));
    assert_eq!(summary.jobs, 1);
    assert!(summary.all_passed());
    assert!(default_jobs() >= 1);
}

#[test]
fn a_panic_outside_the_scenario_is_a_failed_run_and_the_rest_still_run() {
    let mut failures = Vec::new();
    let summary = run_many(
        &[&ONE, &TWO_P],
        2,
        2,
        LONG,
        |s| if s.name == "one" { panic!("setup broke") } else { outcome(s, true) },
        |o, _| {
            failures.extend(o.failure.clone());
            ControlFlow::Continue(())
        },
    );
    assert_eq!((summary.runs(), summary.passed()), (4, 2));
    assert!(!summary.all_passed());
    assert_eq!(failures, ["the harness panicked outside the scenario: setup broke"; 2]);
}

#[test]
fn a_run_that_blocks_past_the_deadline_fails_and_the_runner_moves_on() {
    // The stuck run waits on this channel; dropping `release` at the end lets its thread go.
    let (release, stuck) = mpsc::channel::<()>();
    let stuck = Mutex::new(stuck);
    let mut seen = Vec::new();
    let summary = run_many(
        &[&ONE, &TWO_P],
        1,
        2,
        // Long enough that the other run, a thread doing next to
        // nothing, always finishes well within it on a busy machine.
        Duration::from_secs(2),
        move |s| {
            if s.name == "one" {
                let _ = stuck.lock().unwrap().recv();
            }
            outcome(s, true)
        },
        |o, _| {
            seen.push((o.name, o.passed, o.failure.clone().unwrap_or_default()));
            ControlFlow::Continue(())
        },
    );
    drop(release);
    assert_eq!((summary.runs(), summary.passed()), (2, 1));
    // Each by its name, not by when it was told: the other run's thread
    // may finish after the stuck one is given up on.
    let of = |name: &str| seen.iter().find(|s| s.0 == name).unwrap_or_else(|| panic!("no {name}: {seen:?}"));
    assert!(of("two_protocol").1);
    let one = of("one");
    assert!(!one.1);
    assert!(one.2.contains("was still going after 2 s, past the 60 s scenario limit"), "{}", one.2);
}

#[test]
fn stopping_starts_no_more_runs() {
    let mut seen = 0;
    let summary = run_many(
        &[&ONE],
        5,
        1,
        LONG,
        |s| outcome(s, true),
        |_, _| {
            seen += 1;
            ControlFlow::Break(())
        },
    );
    assert_eq!(seen, 1);
    assert!(summary.stopped);
    assert_eq!(summary.runs(), 1);
    assert!(!summary.all_passed());
}

#[test]
fn a_human_line_points_at_the_run_s_folder() {
    // A single run (one run of one scenario) shows a pass's folder.
    assert_eq!(
        human_line(&outcome(&ONE, true), &tally(1, 1, false), true),
        "PASS S-001 one (1.25 s)\n  folder: /w/target/scenarios/S-001/20261103T101500.000000Z"
    );
    // A failure's report always, single run or not.
    let line = human_line(&outcome(&ONE, false), &tally(2, 20, true), false);
    assert!(line.starts_with("FAIL S-001 one (1.25 s) run 2 of 20\n    expected: alice sees"), "{line}");
    assert!(line.ends_with("\n  report: /w/target/scenarios/S-001/20261103T101500.000000Z"), "{line}");

    // No folder (no report root, or it couldn't be written): no path.
    let mut no_report = outcome(&ONE, false);
    no_report.report_dir = None;
    assert!(!human_line(&no_report, &tally(1, 1, false), true).contains("report:"), "only the failure is shown");
    let mut no_folder = outcome(&ONE, true);
    no_folder.report_dir = None;
    assert_eq!(human_line(&no_folder, &tally(1, 1, false), true), "PASS S-001 one (1.25 s)");
}

#[test]
fn only_a_single_run_shows_a_pass_s_folder_and_the_json_always_has_it() {
    assert!(is_single_run(1, 1));
    assert!(!is_single_run(1, 20), "one scenario, repeated");
    assert!(!is_single_run(2, 1), "two scenarios (or two variants of one id)");
    let pass = outcome(&ONE, true);
    for t in [tally(1, 20, false), tally(1, 1, false)] {
        assert_eq!(human_line(&pass, &t, false).lines().count(), 1, "no folder line in a bigger command");
        assert!(json_line(&pass, &t).contains(r#""report_dir":"/w/target/scenarios/S-001/"#));
    }
}

#[test]
fn a_human_line_escapes_control_characters_from_programs() {
    let mut o = outcome(&ONE, false);
    o.failure = Some("screen:\n| a\u{1b}[2Jb\rc\u{0}d\te".into());
    let line = human_line(&o, &tally(1, 1, false), true);
    assert!(line.contains("\n    | a\\u{1b}[2Jb\\rc\\u{0}d\te"), "{line:?}");
    assert!(!line.chars().any(|c| c.is_control() && c != '\n' && c != '\t'), "{line:?}");
}

#[test]
fn the_relays_release_is_its_own_with_this_systems_build_under_the_relays_name() {
    let relay = Release::relay();
    let yori = yori_release::build_name(std::env::consts::OS, std::env::consts::ARCH).unwrap();
    assert_eq!((relay.file)().unwrap(), yori.replacen("yori", "yori-relay", 1));
    assert_eq!(relay.named_by, "YORI_RELAY_RELEASE");
    assert_eq!(relay.signed_as, yori_release::Program::YoriRelay);
}
