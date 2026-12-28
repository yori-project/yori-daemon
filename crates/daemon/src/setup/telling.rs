//! How the steps stand, said to the owners' clients that watch.

use super::steps::{self, Facts, STEPS};
use super::worker::joined;
use crate::Daemon;
use crate::conn::Conn;
use crate::task_guard::TaskGuard;
use anyhow::{Result, ensure};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use yori_proto::setup::{self as told, Plan, PlannedPart, Reply};
use yori_proto::{Refusal, ServerMsg};
use yori_setup::{Environment, Failure, Item, Reason, Standing, Wanted};

/// A plan's text in all, far within a frame.
const MAX_PLAN: usize = 1 << 20;

impl Daemon {
    /// Tell `conn` at each change until it closes. A slow one hears the latest,
    /// never each.
    pub(super) fn watch_setup(&self, conn: &Conn) {
        self.setup.watchers.lock().unwrap().entry(conn.id).or_insert_with(|| {
            let mut changed = self.setup.changed.subscribe();
            let (me, out) = (self.me.clone(), conn.out.clone());
            TaskGuard::spawn(async move {
                while changed.changed().await.is_ok() {
                    let Ok(room) = out.reserve().await else { break };
                    changed.mark_unchanged();
                    let Some(daemon) = me.upgrade() else { break };
                    room.send((0, ServerMsg::Setup { id: 0, reply: Reply::Steps(daemon.setup_steps()) }));
                }
            })
        });
    }

    /// The steps that apply here, or that something was agreed to.
    pub(super) fn setup_steps(&self) -> Vec<told::Step> {
        let state = self.setup.state.lock().unwrap();
        let nobody = Wanted::default();
        let of = |facts: &Facts| {
            let wanted = state.steps.get(facts.id).unwrap_or(&nobody);
            let items = state.items.get(facts.id).map(Vec::as_slice).unwrap_or_default();
            let applies = !items.is_empty() || wanted.is_worth_a_look();
            applies.then(|| step(facts, wanted, items, state.is_working_on(facts.id, wanted)))
        };
        STEPS.iter().filter_map(of).collect()
    }

    /// What a yes from a `caller` with that environment would do now. Asking
    /// changes nothing, not even for an answer that is waiting.
    pub(super) async fn setup_plan(&self, id: u64, step: String, caller: Environment) -> Result<ServerMsg> {
        let (Some(facts), Some(home)) = (steps::facts(&step), self.config.home.clone()) else {
            return Ok(ServerMsg::Refused { id, refusal: Refusal::NotFound });
        };
        let login = self.setup.shells.environment(&self.config.launch).await;
        let Some(environment) = joined(login.as_ref().ok(), &caller) else {
            let why = login.expect_err("a login shell's is enough");
            return Err(why.context("your login shell didn't say where programs are"));
        };
        let plan = tokio::task::spawn_blocking(move || plan(facts, &home, &environment, login.ok().as_ref())).await??;
        Ok(ServerMsg::Setup { id, reply: Reply::Plan(plan) })
    }
}

/// What a yes does with `environment`, and what the looks after it, which go
/// by the `login` shell's alone, add to that.
fn plan(facts: &Facts, home: &Path, environment: &Environment, login: Option<&Environment>) -> Result<Plan> {
    let mut plan = plan_at(facts, home, environment)?;
    if let Some(login) = login {
        let planned: BTreeSet<_> = plan.parts.iter().map(place).collect();
        plan.also = plan_at(facts, home, login)?.parts;
        plan.also.retain(|part| !planned.contains(&place(part)));
    }
    let parts = plan.parts.iter().chain(&plan.also);
    let size: usize = parts.map(|part| part.file.len() + part.adds.len()).sum();
    ensure!(size <= MAX_PLAN, "what would be written is too long to show: {size} bytes");
    Ok(plan)
}

/// What a part is, however its file is named.
fn place(part: &PlannedPart) -> (String, String, PathBuf) {
    (part.item.clone(), part.part.clone(), resolved(Path::new(&part.file)))
}

/// `path` with its links followed, as far as it is there.
fn resolved(path: &Path) -> PathBuf {
    match (path.canonicalize(), path.parent(), path.file_name()) {
        (Ok(real), ..) => real,
        (Err(_), Some(folder), Some(name)) => resolved(folder).join(name),
        _ => path.to_path_buf(),
    }
}

fn plan_at(facts: &Facts, home: &Path, environment: &Environment) -> Result<Plan> {
    let step = (facts.at)(home, environment)?;
    let mut plan = Plan { revision: facts.revision, ..Plan::default() };
    for item in step.items() {
        let mut left_alone = Vec::new();
        for part in item.parts.iter().filter(|part| part.since <= facts.revision) {
            let key = part.key.clone();
            match step.adds(&key) {
                Ok(adds) => {
                    let file = key.file.to_string_lossy().into_owned();
                    plan.parts.push(PlannedPart { item: key.item, part: key.part, file, adds });
                }
                Err(reason) => left_alone.push(problem(&Failure { key, reason })),
            }
        }
        if !left_alone.is_empty() {
            plan.left_alone.push(told::Item { id: item.id, name: item.name, problems: left_alone });
        }
    }
    Ok(plan)
}

fn step(facts: &Facts, wanted: &Wanted, items: &[Item], working: bool) -> told::Step {
    let standing = match wanted.standing(facts.revision, facts.asks, working) {
        Standing::NeedsSetup => told::Standing::NeedsSetup,
        Standing::Working => told::Standing::Working,
        Standing::Failed => told::Standing::Failed,
        Standing::SetUp { more } => told::Standing::SetUp { more },
        Standing::NotNow => told::Standing::NotNow,
    };
    let item = |item: &Item| told::Item {
        id: item.id.clone(),
        name: item.name.clone(),
        problems: wanted.failures.iter().filter(|failure| failure.key.item == item.id).map(problem).collect(),
    };
    told::Step {
        id: facts.id.into(),
        revision: facts.revision,
        title: facts.title.into(),
        line: facts.line.into(),
        asks: facts.asks,
        standing,
        items: items.iter().map(item).collect(),
        untold: wanted.untold.iter().cloned().collect(),
    }
}

fn problem(failure: &Failure) -> told::Problem {
    let reason = match &failure.reason {
        Reason::ChangedMeanwhile => told::Reason::ChangedMeanwhile,
        Reason::Unreadable => told::Reason::Unreadable,
        Reason::NotWritable => told::Reason::NotWritable,
        Reason::HasComments => told::Reason::HasComments,
        Reason::Foreign => told::Reason::Foreign,
        Reason::NeedsProgram(program) => told::Reason::NeedsProgram(program.clone()),
        Reason::AddToPath(line) => told::Reason::AddToPath(line.clone()),
    };
    let file = failure.key.file.to_string_lossy().into_owned();
    told::Problem { part: failure.key.part.clone(), file, reason }
}
