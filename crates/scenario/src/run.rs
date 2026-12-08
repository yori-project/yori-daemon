//! Registered scenarios and running one: a fresh world, the 60 s limit,
//! the run's folder (its failure report, or a pass's `story.md` and
//! summary), the cleanup hook, and the scratch root deleted afterwards.

mod budget;

use budget::within_budget;

use crate::transcript::Transcript;
use crate::{World, paths, report, story};
use futures_util::FutureExt as _;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, Instant, SystemTime};

/// A whole scenario fails after this long.
pub const SCENARIO_TIMEOUT: Duration = Duration::from_secs(60);

/// What a scenario function returns, boxed so scenarios can be listed.
pub type ScenarioFuture<'a> = Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;

/// A registered scenario. Made by `#[scenario(...)]`, never by hand.
#[derive(Debug, Clone, Copy)]
pub struct Scenario {
    /// Its catalog id, `S-004`.
    pub id: &'static str,
    /// The function's name, unique across scenarios.
    pub name: &'static str,
    /// Its tags: an area, `fast`, and the client kind (`protocol`, `cli`, `app`).
    pub tags: &'static [&'static str],
    /// The one-line story: the doc comment, without the id.
    pub story: &'static str,
    /// The scenario function itself.
    pub run: fn(&mut World) -> ScenarioFuture<'_>,
}

/// A scenario can't run yet: it needs something another task builds (the
/// stories S-050…S-059 need the app's tasks: [`World::needs`]; S-037
/// needed the transport, [`World::needs_the_transport`]).
/// Returned as its error, the run is then neither passed nor failed but
/// pending, says what it waits for, and writes no folder; but only for a
/// scenario its end's `MAY_PEND` lists with those tasks, and only while
/// they are in its `UNBUILT` ([`crate::Waiting`]). Otherwise it fails.
#[derive(Debug, Clone)]
pub struct Pending {
    /// Each task it waits for that isn't built, with what it builds.
    tasks: Vec<(String, String)>,
}

impl Pending {
    /// Waiting for `task`, a roadmap task id, which builds `what`.
    pub(crate) fn new(task: &str, what: &str) -> Pending {
        Pending { tasks: vec![(task.into(), what.into())] }
    }

    /// Waiting for each of `tasks`, with what each builds.
    pub(crate) fn on(tasks: Vec<(String, String)>) -> Pending {
        Pending { tasks }
    }

    /// The roadmap task ids it waits for.
    pub fn tasks(&self) -> Vec<&str> {
        self.tasks.iter().map(|(t, _)| t.as_str()).collect()
    }

    /// What it waits for: each task and what it builds.
    pub fn waits_for(&self) -> String {
        let each: Vec<String> = self.tasks.iter().map(|(t, w)| format!("{t}, {w}")).collect();
        each.join("; and ")
    }
}

impl std::fmt::Display for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "pending: this scenario waits for {}", self.waits_for())
    }
}

impl std::error::Error for Pending {}

/// A scenario this host can't run: S-036 where there is no Docker for its
/// SSH server, S-137 where no release of Yori runs. Returned as its error
/// before any step, the run is skipped, saying why (`skipped: no Docker`):
/// neither passed nor failed, with no folder; but only for a scenario with a
/// tag of [`MAY_SKIP`] (the kinds that need something a host may not have).
/// Otherwise it fails.
#[derive(Debug, Clone)]
pub struct Skipped(String);

/// The tags of the scenarios that may be skipped: `ssh` (a server in
/// Docker) and `released` (a published release for this system).
const MAY_SKIP: &[&str] = &["ssh", "released"];

impl Skipped {
    /// Skipped because of `why` (`no Docker`).
    pub fn new(why: &str) -> Skipped {
        Skipped(why.into())
    }

    /// Why it was skipped.
    pub fn why(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Skipped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "skipped: {}", self.0)
    }
}

impl std::error::Error for Skipped {}

/// How one run went.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The scenario's catalog id.
    pub id: &'static str,
    /// The scenario function's name.
    pub name: &'static str,
    /// No step failed, the scenario returned `Ok`, and cleanup worked.
    pub passed: bool,
    /// It didn't run: it waits for this ([`Pending`]). Not passed, and
    /// not failed either.
    pub pending: Option<String>,
    /// It didn't run: this host can't, for this reason ([`Skipped`]). Not
    /// passed, and not failed either.
    pub skipped: Option<String>,
    /// Why it failed: the failing step's message, with what was seen.
    pub failure: Option<String>,
    /// From the start of the run to the end of cleanup.
    pub took: Duration,
    /// Everything that happened, for reports.
    pub transcript: Transcript,
    /// The run as `story.md`.
    pub story: String,
    /// Where `story.md` was written: in [`Outcome::report_dir`].
    pub story_path: Option<PathBuf>,
    /// This run's folder (`target/scenarios/<id>/<timestamp>/`): a failed
    /// run's report, or a pass's `story.md` and one-line summary. `None`
    /// without a report root, or if the folder couldn't be written (a
    /// failure then says why; a pass still passes). It may be gone by the
    /// time you read it if more than [`crate::REPORTS_KEPT`] newer failures
    /// (or [`crate::PASSES_KEPT`] newer passes) of this id finished meanwhile.
    pub report_dir: Option<PathBuf>,
}

/// Run hook: sees the finished run (its report already written) while
/// every machine's home is still on disk. Called on passes and failures
/// alike; the scratch root is deleted right after.
pub type BeforeCleanup = Box<dyn FnOnce(&Outcome, &Path) + Send>;

/// How [`run_with`] runs a scenario.
pub struct RunOptions {
    /// The whole scenario's limit. Default [`SCENARIO_TIMEOUT`].
    pub timeout: Duration,
    /// The root of run folders: every run writes `<root>/<id>/<timestamp>/`
    /// (a failure its report, a pass its `story.md` and summary), and the
    /// last [`crate::REPORTS_KEPT`] failures and [`crate::PASSES_KEPT`]
    /// passes of an id are kept. `None` writes nothing, `story.md`
    /// included. Default `target/scenarios`.
    pub report_root: Option<PathBuf>,
    /// Called with the outcome (its report already written) while the
    /// homes are still there.
    pub before_cleanup: Option<BeforeCleanup>,
}

impl RunOptions {
    /// The defaults for `s` (the same for every scenario today): 60 s, run
    /// folders under `target/scenarios`, no hook.
    pub fn for_scenario(_s: &Scenario) -> RunOptions {
        RunOptions {
            timeout: SCENARIO_TIMEOUT,
            report_root: Some(paths::target_dir().join("scenarios")),
            before_cleanup: None,
        }
    }
}

/// Run one scenario in a fresh world on its own runtime, and clean up.
pub fn run(s: &Scenario) -> Outcome {
    run_with(s, RunOptions::for_scenario(s))
}

/// Run one scenario like [`run`], with these options.
pub fn run_with(s: &Scenario, opts: RunOptions) -> Outcome {
    let started = Started { clock: Instant::now(), wall: SystemTime::now() };
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build();
    let runtime = match runtime {
        Ok(r) => r,
        Err(e) => {
            // No runtime, so no async threads to keep free: write it here.
            let mut o = not_started(s, &started, format!("couldn't start a runtime: {e}"));
            write_report(s, opts.report_root.as_deref(), started.wall, &mut o);
            return o;
        }
    };
    runtime.block_on(run_in(s, opts, started))
}

/// When a run started: `clock` for its timings, `wall` for its report's name.
struct Started {
    clock: Instant,
    wall: SystemTime,
}

async fn run_in(s: &Scenario, opts: RunOptions, started: Started) -> Outcome {
    let title = format!("{}: {}", s.id, s.story);
    // One mkdtemp and one small spawn: quick local system calls, fine here.
    let mut world = match World::new(&title) {
        Ok(w) => w,
        Err(e) => return reported(s, &opts, &started, not_started(s, &started, format!("{e:#}"))).await,
    };
    world.hand_cleanup_to_runner();

    let ran = within_budget(opts.timeout, AssertUnwindSafe((s.run)(&mut world)).catch_unwind()).await;
    let mut pending = None;
    let mut skipped = None;
    let mut failure = match ran {
        Ok(Ok(Ok(()))) => None,
        Ok(Ok(Err(e))) if e.downcast_ref::<Skipped>().is_some() => match s.tags.iter().any(|t| MAY_SKIP.contains(t)) {
            true => {
                skipped = e.downcast_ref::<Skipped>().map(|k| k.why().to_string());
                None
            }
            false => Some(format!("{e:#}, but only a scenario tagged {MAY_SKIP:?} may be skipped: it fails")),
        },
        Ok(Ok(Err(e))) if e.downcast_ref::<Pending>().is_some() => {
            let p = e.downcast_ref::<Pending>().cloned().unwrap_or_else(|| Pending::on(Vec::new()));
            match world.waiting().allows(s.id, &p.tasks()) {
                Ok(()) => {
                    pending = Some(p.waits_for());
                    None
                }
                Err(why) => Some(format!("{e:#}, but {why}")),
            }
        }
        Ok(Ok(Err(e))) => Some(format!("{e:#}")),
        Ok(Err(panic)) => Some(format!("the scenario panicked: {}", panic_text(&*panic))),
        Err(_) => Some(format!("the scenario took longer than {} s", opts.timeout.as_secs())),
    };
    // A run that failed keeps each app's shot and last state, before
    // anything stops.
    if failure.is_some() || world.transcript().failed_step().is_some() {
        world.keep_evidence().await;
    }
    if let Err(e) = world.finish().await {
        let e = format!("{e:#}");
        failure = Some(match failure {
            Some(f) => format!("{f}\n\nand then: {e}"),
            None => format!("the scenario passed, but cleaning up failed: {e}"),
        });
    }

    let took = started.clock.elapsed();
    let transcript = world.transcript();
    // A failed step fails the run even if the scenario carried on (`let _ =`).
    if failure.is_none()
        && let Some(step) = transcript.failed_step()
        && let crate::StepResult::Failed(why) = &step.result
    {
        failure = Some(format!("a step failed and the scenario carried on: {} {}\n{why}", step.who, step.what));
    }
    // Pending, it ran nothing: unless something failed after all.
    if failure.is_some() {
        pending = None;
        skipped = None;
    }
    let story = match (&pending, &skipped) {
        (Some(what), _) => format!("# {title}\n\n**Pending**: it waits for {what}.\n"),
        (None, Some(why)) => format!("# {title}\n\n**Skipped**: {why}.\n"),
        (None, None) => story::write(&transcript, failure.as_deref(), took),
    };
    let outcome = Outcome {
        id: s.id,
        name: s.name,
        passed: failure.is_none() && pending.is_none() && skipped.is_none(),
        pending,
        skipped,
        failure,
        took,
        transcript,
        story,
        story_path: None,
        report_dir: None,
    };
    // The homes are still there: the report copies them. File work, so
    // off the async threads like the hook and the cleanup below. A
    // pending or skipped run has nothing to report.
    let ran_nothing = outcome.pending.is_some() || outcome.skipped.is_some();
    let outcome = if ran_nothing { outcome } else { reported(s, &opts, &started, outcome).await };
    // The hook may copy whole homes, and deleting them is file work too:
    // both run off the async threads.
    let root = world.root().to_path_buf();
    let hook = opts.before_cleanup;
    let seen = outcome.clone();
    let cleaned = tokio::task::spawn_blocking(move || {
        if let Some(hook) = hook {
            hook(&seen, &root);
        }
        std::fs::remove_dir_all(&root)
    })
    .await;
    if !matches!(cleaned, Ok(Ok(()))) {
        // The hook panicked, or deleting failed part way: try once more.
        world.remove_files();
    }
    outcome
}

/// [`write_report`] on a blocking thread. If that thread panics, the run
/// still returns its outcome, without a report.
async fn reported(s: &Scenario, opts: &RunOptions, started: &Started, outcome: Outcome) -> Outcome {
    if opts.report_root.is_none() {
        return outcome;
    }
    let (scenario, root, wall) = (*s, opts.report_root.clone(), started.wall);
    let mut o = outcome.clone();
    let written = tokio::task::spawn_blocking(move || {
        write_report(&scenario, root.as_deref(), wall, &mut o);
        o
    })
    .await;
    written.unwrap_or(outcome)
}

/// The run's folder, if there's a report root: a failure report, or a
/// pass's story and summary. Blocking file work: call it off the async
/// threads.
fn write_report(s: &Scenario, root: Option<&Path>, wall: SystemTime, o: &mut Outcome) {
    let Some(root) = root else { return };
    if o.passed {
        // A folder that can't be written doesn't fail a pass.
        if let Ok(dir) = report::write_pass(root, o, wall) {
            o.story_path = Some(dir.join("story.md"));
            o.report_dir = Some(dir);
        }
        return;
    }
    match report::write_failure(root, s, o, wall) {
        Ok(dir) => {
            o.story_path = Some(dir.join("story.md"));
            o.report_dir = Some(dir);
        }
        Err(e) => {
            if let Some(f) = &mut o.failure {
                f.push_str(&format!("\n\n(and the failure report couldn't be written: {e:#})"));
            }
        }
    }
}

/// The outcome of a run that couldn't start, without its report yet.
fn not_started(s: &Scenario, started: &Started, why: String) -> Outcome {
    let transcript = Transcript {
        title: format!("{}: {}", s.id, s.story),
        steps: Vec::new(),
        machines: Vec::new(),
        people: Vec::new(),
        root: PathBuf::new(),
        net: crate::NetRecord::default(),
        programs: crate::runner::programs::prepared().to_vec(),
    };
    let failure = format!("the run couldn't start: {why}");
    let story = story::write(&transcript, Some(&failure), started.clock.elapsed());
    Outcome {
        id: s.id,
        name: s.name,
        passed: false,
        pending: None,
        skipped: None,
        failure: Some(failure),
        took: started.clock.elapsed(),
        transcript,
        story,
        story_path: None,
        report_dir: None,
    }
}

fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = panic.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = panic.downcast_ref::<String>() {
        s.clone()
    } else {
        "(no message)".into()
    }
}
