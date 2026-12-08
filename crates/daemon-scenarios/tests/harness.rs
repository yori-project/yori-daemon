//! The harness itself: how checks fail, the scenario limit, the cleanup
//! hook, the `fast` time budget. In-process machines only, so these stay
//! fast. (Catalog scenarios don't run under `cargo test`; these are not
//! scenarios.)

use crate::run_with;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use yori_daemon_scenarios::InProcessMachines as _;
use yori_scenario::{Program, RunOptions, Scenario, ScenarioFuture, StepResult, World, runner};

/// What the cleanup hook saw: whether every home was still there, and the root.
type HookSaw = Arc<Mutex<Option<(bool, PathBuf)>>>;

fn options(timeout: Duration) -> (RunOptions, HookSaw) {
    let seen = Arc::new(Mutex::new(None));
    let hook_saw = seen.clone();
    let opts = RunOptions {
        timeout,
        report_root: None,
        before_cleanup: Some(Box::new(move |outcome, root| {
            let homes_there = outcome.transcript.machines.iter().all(|m| m.home.is_dir());
            *hook_saw.lock().unwrap() = Some((homes_there, root.to_path_buf()));
        })),
    };
    (opts, seen)
}

fn never_sees(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let m = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&m).await?;
        let t = alice.start(&m, "demo", Program::Cat).await?;
        alice.attach(&t).await?;
        alice.types(&t, "hello-there\r").await?;
        alice.sees(&t, "hello-there").await?;
        alice.sees(&t, "something-else").within(Duration::from_millis(300)).await?;
        Ok(())
    })
}

static NEVER_SEES: Scenario =
    Scenario { id: "S-999", name: "never_sees", tags: &[], story: "a check that never holds", run: never_sees };

#[test]
fn a_check_that_never_holds_fails_with_what_was_seen() {
    let (opts, hook) = options(Duration::from_secs(60));
    let o = run_with(&NEVER_SEES, opts);
    assert!(!o.passed);
    let why = o.failure.as_deref().unwrap();
    assert!(why.contains("expected: alice sees \"something-else\" in demo"), "{why}");
    assert!(why.contains("| hello-there"), "the screen is in the message: {why}");
    assert!(why.contains("driver: alice"), "{why}");
    assert!(why.contains("members: alice (owner)"), "{why}");
    // It waited its own 300 ms, as it says: never the default 10 s, nor
    // the scenario's 60 s (the run as a whole, a machine started and
    // stopped too, is timed only against the latter).
    assert!(why.contains("still not so after 0.30 s"), "{why}");
    assert!(o.took < Duration::from_secs(30), "it waited its own 300 ms, not the scenario's 60 s: {:?}", o.took);

    let failed = o.transcript.failed_step().unwrap();
    assert_eq!(failed.who, "alice");
    assert!(o.story.contains("**FAILED**"), "{}", o.story);
    assert!(o.story.contains("alice sees \"hello-there\" in demo. ("), "{}", o.story);

    let alice = &o.transcript.people[0];
    assert!(alice.screens[0].text.contains("hello-there"), "{:?}", alice.screens);
    assert!(!alice.screens[0].presence.is_empty());

    let (homes_there, root) = hook.lock().unwrap().clone().expect("the hook ran");
    assert!(homes_there, "the hook ran before the homes were deleted");
    assert!(!root.exists(), "{} is still there after the run", root.display());
}

fn waits_too_long(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let m = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&m).await?;
        let t = alice.start(&m, "demo", Program::Cat).await?;
        alice.attach(&t).await?;
        alice.sees(&t, "never").within(Duration::from_secs(30)).await?;
        Ok(())
    })
}

static WAITS_TOO_LONG: Scenario =
    Scenario { id: "S-998", name: "waits_too_long", tags: &[], story: "longer than its limit", run: waits_too_long };

#[test]
fn a_scenario_is_stopped_at_its_limit() {
    // A limit of seconds, so a busy machine still starts the machine and
    // reaches the step that waits (30 s) before it: stopped at the limit,
    // well before that step's own wait.
    let (opts, hook) = options(Duration::from_secs(3));
    let o = run_with(&WAITS_TOO_LONG, opts);
    assert!(!o.passed);
    assert!(o.failure.as_deref().unwrap().contains("took longer than"), "{:?}", o.failure);
    assert!(o.took < Duration::from_secs(20), "{:?}", o.took);
    let last = o.transcript.steps.last().unwrap();
    assert_eq!(last.result, StepResult::Running, "{last:?}");
    assert!(o.story.contains("Still waiting when the run stopped"), "{}", o.story);
    let (_, root) = hook.lock().unwrap().clone().expect("the hook ran");
    assert!(!root.exists());
}

fn roles_from_the_harness(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let m = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&m).await?;
        let vera = w.person("vera").joins(&m, yori_scenario::Role::Viewer).await?;
        let t = alice.start(&m, "demo", Program::Cat).await?;
        alice.attach(&t).await?;
        vera.attach(&t).await?;
        vera.sees_members(&t, &[&alice, &vera]).await?;
        Ok(())
    })
}

static ROLES: Scenario = Scenario {
    id: "S-997",
    name: "roles",
    tags: &[],
    story: "people join with exact roles",
    run: roles_from_the_harness,
};

#[test]
fn in_process_people_join_with_the_role_they_are_given() {
    let (opts, _) = options(Duration::from_secs(60));
    let o = run_with(&ROLES, opts);
    assert!(o.passed, "{:?}", o.failure);
    let vera = o.transcript.people.iter().find(|p| p.name == "vera").unwrap();
    assert_eq!(vera.role, yori_scenario::Role::Viewer);
    let last = vera.screens[0].presence.last().unwrap().1.clone();
    let seen = last.members.iter().find(|m| m.name == "vera").unwrap();
    assert_eq!(seen.role, yori_scenario::Role::Viewer, "the daemon gave vera the role the harness asked for");
}

fn ignores_a_failure(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let m = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&m).await?;
        let t = alice.start(&m, "demo", Program::Cat).await?;
        alice.attach(&t).await?;
        let _ = alice.sees(&t, "never").within(Duration::from_millis(100)).await;
        Ok(())
    })
}

static IGNORES: Scenario =
    Scenario { id: "S-996", name: "ignores", tags: &[], story: "a failed step is ignored", run: ignores_a_failure };

#[test]
fn a_failed_step_fails_the_run_even_if_the_scenario_carries_on() {
    let (opts, _) = options(Duration::from_secs(60));
    let o = run_with(&IGNORES, opts);
    assert!(!o.passed);
    assert!(o.failure.as_deref().unwrap().contains("carried on: alice sees \"never\""), "{:?}", o.failure);
}

fn list_never_agrees(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let m = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&m).await?;
        let t = alice.start(&m, "demo", Program::Cat).await?;
        alice.attach(&t).await?;
        alice.sees_terminal_not_listed(&t).within(Duration::from_secs(1)).await?;
        Ok(())
    })
}

static LIST_NEVER_AGREES: Scenario =
    Scenario { id: "S-995", name: "list", tags: &[], story: "a list that never agrees", run: list_never_agrees };

/// The most times a 1 s wait for a list that never agrees may read it. It
/// reads it once, then once for each message that changes what the
/// client knows; with nothing happening in the terminal, a few. A wait
/// that spins reads it hundreds of thousands of times in that second, and
/// even one that polled every 50 ms would read it 20 times.
const MOST_READS: u64 = 10;

/// The wait reads the list only as it changes: counted, not timed, so a
/// busy machine can't move it.
#[test]
fn waiting_on_the_terminal_list_doesnt_spin() {
    let (opts, _) = options(Duration::from_secs(60));
    let o = run_with(&LIST_NEVER_AGREES, opts);
    assert!(!o.passed);
    let why = o.failure.as_deref().unwrap();
    assert!(why.contains("the last list was: demo"), "{why}");
    let reads: u64 = why
        .split_once("having read the list ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no count of reads in {why:?}"));
    assert!(reads <= MOST_READS, "a 1 s wait read the list {reads} times: {why}");
}

/// A quick scenario. The test below says its runs took the whole fast
/// budget, instead of waiting that long.
fn quick(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let m = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&m).await?;
        let t = alice.start(&m, "demo", Program::Cat).await?;
        alice.attach(&t).await?;
        alice.types(&t, "still-here\r").await?;
        alice.sees(&t, "still-here").await?;
        Ok(())
    })
}

static FAST_ONE: Scenario = Scenario { id: "S-998", name: "fast_one", tags: &["fast"], story: "fast", run: quick };

/// The same, not tagged `fast`: no budget.
static NOT_FAST: Scenario = Scenario { id: "S-997", name: "not_fast", tags: &[], story: "not fast", run: quick };

#[test]
fn a_fast_scenario_over_its_budget_is_flagged_but_not_failed() {
    let mut seen = Vec::new();
    let summary = runner::run_many(
        &[&FAST_ONE, &NOT_FAST],
        1,
        2,
        runner::RUN_DEADLINE,
        // A real run, said to have taken the whole budget: nothing waits for it.
        |s| {
            let mut o = run_with(s, options(Duration::from_secs(60)).0);
            o.took = runner::FAST_BUDGET;
            o
        },
        |o, tally| {
            seen.push((o.name, runner::fast_budget_line(o, tally), runner::json_line(o, tally)));
            std::ops::ControlFlow::Continue(())
        },
    );
    assert!(summary.all_passed(), "over the budget doesn't fail a run: {}", runner::human_summary(&summary));
    seen.sort();
    let (fast, not_fast) = (&seen[0], &seen[1]);
    assert_eq!(fast.0, "fast_one");
    assert_eq!(fast.1.as_deref(), Some("SLOW S-998 fast_one took 5.00 s, over the 5 s budget for a fast scenario"));
    assert!(fast.2.contains(r#""passed":true"#) && fast.2.ends_with(r#","over_fast_budget":true}"#), "{}", fast.2);
    assert_eq!((not_fast.0, &not_fast.1), ("not_fast", &None));
    assert!(!not_fast.2.contains("over_fast_budget"), "{}", not_fast.2);
    assert_eq!(summary.over_fast_budget, 1);
    let text = runner::human_summary(&summary);
    assert!(text.ends_with("; 1 run over the fast budget (5 s)"), "{text}");
}
