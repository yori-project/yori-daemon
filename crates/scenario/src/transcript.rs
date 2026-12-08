//! What happened in a run, as data: every step with its timing and
//! result, and what each person was shown. `story.md` is written from it,
//! and failure reports are built from it.

use crate::Mode;
use anyhow::Result;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use yori_proto::{Presence, Role};

/// One thing a person or the world did or checked.
#[derive(Debug, Clone)]
pub struct Step {
    /// Who did it: a person's or machine's name.
    pub who: String,
    /// What, in plain English, without the subject: `sees "from-kai" in pair`.
    pub what: String,
    /// When it started, from the start of the run.
    pub at: Duration,
    /// How long it took; `None` while it is still running.
    pub took: Option<Duration>,
    /// How it went.
    pub result: StepResult,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// How a step went.
pub enum StepResult {
    /// Still running (the scenario's own timeout stopped the run here).
    Running,
    /// Done, or the condition held.
    Passed,
    /// Failed, with everything the failure message said, including what
    /// was seen instead.
    Failed(String),
}

/// A machine as the run left it.
#[derive(Debug, Clone)]
pub struct MachineRecord {
    /// Its name.
    pub name: String,
    /// The real daemon binary, or in-process.
    pub mode: Mode,
    /// Its `YORI_HOME`, inside the scratch root. Deleted after the run,
    /// after [`crate::RunOptions::before_cleanup`] has had a look.
    pub home: PathBuf,
    /// The daemon's log, inside `home`: its stdout and stderr in process
    /// mode; in-process, what its daemon logged, each line tagged `[<machine>]`.
    pub log: Option<PathBuf>,
    /// The daemon's process id (process mode only).
    pub pid: Option<u32>,
    /// The `yori` binary the daemon runs (process mode only).
    pub binary: Option<PathBuf>,
    /// When that binary was last modified, to spot an old build.
    pub binary_modified: Option<SystemTime>,
}

/// How a person reaches the daemon: their client kind in the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientKind {
    /// Speaks `yori-proto` to the daemon directly.
    Protocol,
    /// Runs the real `yori` command line in a real terminal.
    Cli,
    /// Uses the real app through its automation socket.
    App,
}

/// What an app person's app left for the report: files in
/// the run's scratch root, copied into a failure report.
#[derive(Debug, Clone, Default)]
pub struct AppRecord {
    /// A screenshot of the window, taken when the run failed.
    pub shot: Option<PathBuf>,
    /// The app's last `state`, as JSON, taken when the run failed.
    pub state: Option<PathBuf>,
    /// What the app printed (its stdout and stderr).
    pub log: Option<PathBuf>,
}

/// A person and what they were shown.
#[derive(Debug, Clone)]
pub struct PersonRecord {
    /// Their name.
    pub name: String,
    /// The machine they joined.
    pub machine: String,
    /// The role the daemon granted them.
    pub role: Role,
    /// Their client kind: a protocol client or the `yori` command line.
    pub client: ClientKind,
    /// Every terminal they attached to, in the order they first attached.
    /// A CLI person's is what their latest window on it showed, with the
    /// titles of every window they had on it, and no presence: they read
    /// who is here from the title. An app person's is empty: their
    /// screens are in their app's `state` ([`PersonRecord::app`]).
    pub screens: Vec<ScreenRecord>,
    /// An app person's shot, last state and log.
    pub app: Option<AppRecord>,
}

/// One terminal as one person last saw it.
#[derive(Debug, Clone)]
pub struct ScreenRecord {
    /// The terminal's name.
    pub terminal: String,
    /// `(cols, rows)` of their screen.
    pub size: (u16, u16),
    /// The visible screen as plain text.
    pub text: String,
    /// The same screen with colours and attributes, as escape sequences.
    pub styled: Vec<u8>,
    /// Window titles the program set, with when they arrived.
    pub titles: Vec<(Duration, String)>,
    /// Every presence change they received, with when.
    pub presence: Vec<(Duration, Presence)>,
    /// `Some(code)` once they were told the program ended.
    pub ended: Option<Option<u32>>,
}

/// Everything about one run.
#[derive(Debug, Clone)]
pub struct Transcript {
    /// The scenario's id and story, or a name for a world built by hand.
    pub title: String,
    /// Every step, in the order they started.
    pub steps: Vec<Step>,
    /// Every machine, in the order they started.
    pub machines: Vec<MachineRecord>,
    /// Every person, in the order they joined.
    pub people: Vec<PersonRecord>,
    /// The scratch root every home is in.
    pub root: PathBuf,
    /// The network between the machines: its seed, and what each link
    /// did.
    pub net: crate::NetRecord,
    /// The programs the run used, each by its version: none for a world built
    /// by hand, outside a runner.
    pub programs: Vec<crate::runner::programs::ProgramRecord>,
}

impl Transcript {
    /// The first failed step, if any.
    pub fn failed_step(&self) -> Option<&Step> {
        self.steps.iter().find(|s| matches!(s.result, StepResult::Failed(_)))
    }
}

/// The step list of a running world, shared by its people and machines.
pub struct Steps {
    started: Instant,
    steps: Mutex<Vec<Step>>,
}

impl Steps {
    pub(crate) fn new() -> Steps {
        Steps { started: Instant::now(), steps: Mutex::new(Vec::new()) }
    }

    /// Time since the run started.
    pub fn now(&self) -> Duration {
        self.started.elapsed()
    }

    /// Run `step` and record it, its timing and its result.
    pub async fn record<T>(&self, who: &str, what: String, step: impl Future<Output = Result<T>>) -> Result<T> {
        let at = self.now();
        let index = {
            let mut steps = self.steps.lock().unwrap();
            steps.push(Step { who: who.into(), what, at, took: None, result: StepResult::Running });
            steps.len() - 1
        };
        let result = step.await;
        let mut steps = self.steps.lock().unwrap();
        let s = &mut steps[index];
        s.took = Some(self.now() - at);
        s.result = match &result {
            Ok(_) => StepResult::Passed,
            Err(e) => StepResult::Failed(format!("{e:#}")),
        };
        result
    }

    /// Record a check that doesn't wait.
    pub fn record_now<T>(&self, who: &str, what: String, result: Result<T>) -> Result<T> {
        let at = self.now();
        let step = Step {
            who: who.into(),
            what,
            at,
            took: Some(Duration::ZERO),
            result: match &result {
                Ok(_) => StepResult::Passed,
                Err(e) => StepResult::Failed(format!("{e:#}")),
            },
        };
        self.steps.lock().unwrap().push(step);
        result
    }

    /// Every step so far.
    pub fn snapshot(&self) -> Vec<Step> {
        self.steps.lock().unwrap().clone()
    }
}
