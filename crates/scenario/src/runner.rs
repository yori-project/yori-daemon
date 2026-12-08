//! The runner each end's runner is: which scenarios a command selects,
//! building the programs they test, running them in parallel (each run on
//! its own thread, with its own runtime and scratch root), the `fast`
//! time budget, and the lines it prints, for people and as JSON
//! (docs/engineering/scenarios.md, "Running").

mod builds;
mod command_line;
mod lines;
pub mod programs;
mod release;
mod runtime_dir;

pub use builds::{build_program, build_yori, built_executable, cargo_target_dir_of};
pub use command_line::{BeforeRuns, Build, End, Need, command_line};
pub use lines::{
    fast_budget_line, human_line, human_summary, is_single_run, json_line, list_json_line, list_lines, over_fast_budget,
};
pub use release::Release;
pub use runtime_dir::{added_to_runtime, real_runtime_dir, yori_entries};

use crate::{Outcome, SCENARIO_TIMEOUT, Scenario, Transcript};
use anyhow::{Result, bail};
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// How long the runner waits for one run before it gives up on it: the
/// scenario limit plus a grace. A scenario that blocks its thread instead
/// of yielding can't be stopped by the limit inside its runtime; this
/// catches it.
pub const RUN_DEADLINE: Duration = SCENARIO_TIMEOUT.saturating_add(Duration::from_secs(15));

/// A scenario tagged `fast` takes less than this. One that takes longer is
/// flagged (a line on stderr, and `"over_fast_budget":true` in its JSON line),
/// not failed.
pub const FAST_BUDGET: Duration = Duration::from_secs(5);

/// Which scenarios to run: the ones with these ids, the ones with a tag, or all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Every scenario with one of these catalog ids (`S-004`).
    Ids(Vec<String>),
    /// Every scenario carrying this tag (`fast`).
    Tag(String),
    /// Every scenario.
    All,
}

/// An end's scenarios, as its scenario files register them, in catalog
/// order: by id, then name (one function per client kind of an id).
pub fn in_catalog_order(mut scenarios: Vec<&'static Scenario>) -> Vec<&'static Scenario> {
    scenarios.sort_by_key(|s| (s.id, s.name));
    scenarios
}

/// The scenarios `selection` names, in catalog order. An id or tag that
/// names nothing is an error, never "run everything".
pub fn select(from: &[&'static Scenario], selection: &Selection) -> Result<Vec<&'static Scenario>> {
    match selection {
        Selection::All => {
            if from.is_empty() {
                bail!("there are no scenarios");
            }
            Ok(from.to_vec())
        }
        Selection::Tag(tag) => {
            let found: Vec<_> = from.iter().copied().filter(|s| s.tags.contains(&tag.as_str())).collect();
            if found.is_empty() {
                bail!("no scenario is tagged {tag:?}; the tags are {}", tags_in_use(from).join(", "));
            }
            Ok(found)
        }
        Selection::Ids(ids) => {
            if ids.is_empty() {
                bail!("name a scenario id, or use --tag or --all");
            }
            let unknown: Vec<String> =
                ids.iter().filter(|id| !from.iter().any(|s| s.id == *id)).map(|id| format!("{id:?}")).collect();
            match unknown.len() {
                0 => {}
                1 => bail!("no scenario {}; `list` shows them", unknown[0]),
                _ => bail!("no scenarios {}; `list` shows them", unknown.join(", ")),
            }
            // Catalog order, each scenario once however often its id was named.
            Ok(from.iter().copied().filter(|s| ids.iter().any(|id| id == s.id)).collect())
        }
    }
}

/// Every tag some scenario carries, sorted.
pub fn tags_in_use(from: &[&'static Scenario]) -> Vec<&'static str> {
    let mut tags: Vec<&'static str> = from.iter().flat_map(|s| s.tags.iter().copied()).collect();
    tags.sort_unstable();
    tags.dedup();
    tags
}

/// Half the CPUs, at least one.
pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get() / 2).max(1)
}

/// How one scenario's runs went so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tally {
    /// The scenario's catalog id.
    pub id: &'static str,
    /// The scenario's function name.
    pub name: &'static str,
    /// Runs finished, passed or not.
    pub runs: usize,
    /// Runs that passed.
    pub passed: usize,
    /// Runs that were pending: the scenario waits for another task
    /// ([`crate::Pending`]).
    pub pending: usize,
    /// Runs that were skipped: this host can't run the scenario
    /// (`crate::Skipped`: S-036 without Docker).
    pub skipped: usize,
    /// Runs planned: `--repeat`.
    pub planned: usize,
    /// The scenario is tagged `fast`, so each run should take less than
    /// [`FAST_BUDGET`].
    pub fast: bool,
}

/// How a whole command went.
#[derive(Debug, Clone)]
pub struct Summary {
    /// One per selected scenario, in catalog order.
    pub tallies: Vec<Tally>,
    /// How many runs were planned: scenarios times `--repeat`.
    pub planned: usize,
    /// How many runs could happen at once.
    pub jobs: usize,
    /// Wall time for all the runs.
    pub took: Duration,
    /// The caller asked to stop (stdout went away): no more runs started.
    pub stopped: bool,
    /// Runs of `fast` scenarios that took [`FAST_BUDGET`] or longer.
    pub over_fast_budget: usize,
}

impl Summary {
    /// Runs finished, passed or not.
    pub fn runs(&self) -> usize {
        self.tallies.iter().map(|t| t.runs).sum()
    }

    /// Runs that passed.
    pub fn passed(&self) -> usize {
        self.tallies.iter().map(|t| t.passed).sum()
    }

    /// Runs that were pending.
    pub fn pending(&self) -> usize {
        self.tallies.iter().map(|t| t.pending).sum()
    }

    /// Runs that were skipped.
    pub fn skipped(&self) -> usize {
        self.tallies.iter().map(|t| t.skipped).sum()
    }

    /// Runs that failed: neither passed, pending nor skipped.
    pub fn failed(&self) -> usize {
        self.runs() - self.passed() - self.pending() - self.skipped()
    }

    /// Every planned run ran, and passed or was pending: none failed.
    pub fn all_passed(&self) -> bool {
        self.runs() == self.planned && self.failed() == 0
    }
}

/// Run each scenario `repeat` times, at most `jobs` at once, each run on
/// its own thread. `each` sees every outcome as it finishes, on the
/// calling thread, with that scenario's tally so far; it returns
/// `Break` to start no more runs.
///
/// Every planned run ends as an outcome: a failure doesn't stop the
/// others or later repeats, a panic outside the scenario is a failed run,
/// and a run still going after `deadline` is a failed run that's
/// abandoned, its thread left to end with the process (the harness
/// watchdog then stops whatever it started).
pub fn run_many<R, E>(
    scenarios: &[&'static Scenario],
    repeat: usize,
    jobs: usize,
    deadline: Duration,
    run_one: R,
    mut each: E,
) -> Summary
where
    R: Fn(&'static Scenario) -> Outcome + Send + Sync + 'static,
    E: FnMut(&Outcome, &Tally) -> ControlFlow<()>,
{
    let started = Instant::now();
    let mut tallies: Vec<Tally> = scenarios
        .iter()
        .map(|s| Tally {
            id: s.id,
            name: s.name,
            runs: 0,
            passed: 0,
            pending: 0,
            skipped: 0,
            planned: repeat,
            fast: s.tags.contains(&"fast"),
        })
        .collect();
    // Repeat by repeat, so one scenario's runs spread over the whole command.
    let work: Vec<usize> = (0..repeat).flat_map(|_| 0..scenarios.len()).collect();
    let jobs = jobs.clamp(1, work.len().max(1));
    let run_one = Arc::new(run_one);
    let (sent, finished) = mpsc::channel::<(usize, Outcome)>();
    // Runs in flight: (run number, scenario index, when it started, and how
    // long this process had spent getting yori ready by then: that time
    // isn't the run's, as its own budget leaves it out, `run::within_budget`).
    let mut running: Vec<(usize, usize, Instant, Duration)> = Vec::new();
    let due = |began: Instant, prepared: Duration| {
        began + deadline + crate::machine::time_preparing().saturating_sub(prepared)
    };
    let mut next = 0;
    let mut stopped = false;
    let mut over_budget = 0;

    loop {
        let mut done: Vec<(usize, Outcome)> = Vec::new();
        while !stopped && running.len() < jobs && next < work.len() {
            let (run, i) = (next, work[next]);
            next += 1;
            let s = scenarios[i];
            let (sent, run_one) = (sent.clone(), Arc::clone(&run_one));
            let spawned = std::thread::Builder::new().name(format!("scenario {}", s.id)).spawn(move || {
                let began = Instant::now();
                let outcome = match catch_unwind(AssertUnwindSafe(|| run_one(s))) {
                    Ok(o) => o,
                    Err(panic) => failed_run(
                        s,
                        began.elapsed(),
                        format!("the harness panicked outside the scenario: {}", panic_text(&*panic)),
                    ),
                };
                // The runner may have given up on this run already.
                let _ = sent.send((run, outcome));
            });
            match spawned {
                Ok(_) => running.push((run, i, Instant::now(), crate::machine::time_preparing())),
                Err(e) => done.push((i, failed_run(s, Duration::ZERO, format!("couldn't start a thread: {e}")))),
            }
        }
        if done.is_empty() {
            let Some(first_due) = running.iter().map(|r| due(r.2, r.3)).min() else { break };
            match finished.recv_timeout(first_due.saturating_duration_since(Instant::now())) {
                Ok((run, outcome)) => {
                    if let Some(at) = running.iter().position(|r| r.0 == run) {
                        done.push((running.swap_remove(at).1, outcome));
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    running.retain(|&(_, i, began, prepared)| {
                        if now < due(began, prepared) {
                            return true;
                        }
                        let why = format!(
                            "the run was still going after {} s, past the {} s scenario limit, and didn't stop; \
                             it was abandoned",
                            deadline.as_secs_f64(),
                            SCENARIO_TIMEOUT.as_secs()
                        );
                        done.push((i, failed_run(scenarios[i], deadline, why)));
                        false
                    });
                }
                // Never: this function holds a sender.
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        for (i, outcome) in done {
            let tally = &mut tallies[i];
            tally.runs += 1;
            tally.passed += usize::from(outcome.passed);
            tally.pending += usize::from(outcome.pending.is_some());
            tally.skipped += usize::from(outcome.skipped.is_some());
            over_budget += usize::from(over_fast_budget(&outcome, tally));
            if !stopped && each(&outcome, tally).is_break() {
                stopped = true;
            }
        }
    }

    Summary { tallies, planned: work.len(), jobs, took: started.elapsed(), stopped, over_fast_budget: over_budget }
}

/// A run that ended outside the harness's own handling.
fn failed_run(s: &'static Scenario, took: Duration, why: String) -> Outcome {
    Outcome {
        id: s.id,
        name: s.name,
        passed: false,
        pending: None,
        skipped: None,
        story: format!("# {}: {}\n\n**FAILED**: {why}\n", s.id, s.story),
        failure: Some(why),
        took,
        transcript: Transcript {
            title: format!("{}: {}", s.id, s.story),
            steps: Vec::new(),
            machines: Vec::new(),
            people: Vec::new(),
            root: PathBuf::new(),
            net: crate::NetRecord::default(),
            programs: crate::runner::programs::prepared().to_vec(),
        },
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

#[cfg(test)]
mod tests;
