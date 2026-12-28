//! `yori setup-agents`: an owner's answer about their agents, given at a
//! command line. The daemon keeps it and does the work, so it is known in the
//! app too, and on every other device.

use crate::attach;
use anyhow::{Context as _, Result, ensure};
use serde::Serialize;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use yori_client::setup::{
    Answer, CallerEnvironment, Item, Plan, PlannedPart, Problem, Reason, Standing, Step, StepAnswer,
};
use yori_client::{Client, Dials};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    SetUp,
    Remove,
    Show,
}

/// The step is asked for by its id, never looked up in the listing: only the
/// plan and the answer carry this process's environment, so the listing may not
/// have the step yet.
pub async fn run(what: What, json: bool, dials: &Dials) -> Result<()> {
    let mut options = attach::options(dials)?;
    options.env = Some(environment_for_a_daemon());
    let client = Client::connect_with(options).await?;
    let plan = plan_here(&client, what).await?;
    let answer = match what {
        What::Show => return show(plan, json),
        What::Remove => Answer::Remove,
        What::SetUp => Answer::SetUp,
    };
    let answer = StepAnswer { step: yori_setup::agents::ID.into(), revision: plan.revision, answer };
    let step = carried_out(&client, answer).await?;
    // A removal takes out what is in either place, and says so already.
    let also = if what == What::SetUp { plan.also } else { Vec::new() };
    say(what, step.as_ref(), also, json)
}

async fn plan_here(client: &Client, what: What) -> Result<Plan> {
    let plan = client.setup_plan_from(yori_setup::agents::ID.into(), environment()).await?;
    let covers_nothing = plan.parts.is_empty() && plan.left_alone.is_empty() && plan.also.is_empty();
    // An agent that is gone may have left what Yori wrote for it.
    ensure!(
        what == What::Remove || !covers_nothing,
        "nothing to set up: no agent Yori knows is installed for you here"
    );
    Ok(plan)
}

/// The step once the daemon is done with `answer`: none when everything is out
/// and no agent is left.
async fn carried_out(client: &Client, answer: StepAnswer) -> Result<Option<Step>> {
    client.answer_setup(vec![answer], environment()).await?;
    // Only now, so nothing it tells is of before the answer.
    let mut news = client.watch_setup().await?;
    loop {
        let steps = news.next().await.context("the daemon went away")?;
        let step = steps.iter().find(|step| step.id == yori_setup::agents::ID);
        if step.is_none_or(|step| step.standing != Standing::Working) {
            return Ok(step.cloned());
        }
    }
}

/// What a daemon started here gets. Without the folders this command names,
/// which go with its requests: the daemon would take them for the login
/// shell's as long as it runs, and the next one wouldn't.
fn environment_for_a_daemon() -> Vec<(OsString, OsString)> {
    let folders: Vec<String> = yori_setup::agents::variables().into_iter().filter(|name| name != "PATH").collect();
    std::env::vars_os().filter(|(name, _)| !folders.iter().any(|folder| name == folder.as_str())).collect()
}

/// This process's own, which may name folders the person's login shell doesn't.
fn environment() -> CallerEnvironment {
    let own = |name: String| Some((name.clone(), std::env::var_os(name)?.into_vec()));
    yori_setup::agents::variables().into_iter().filter_map(own).collect()
}

#[derive(Serialize)]
struct Row {
    agent: String,
    part: String,
    file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    adds: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    /// Set up by a later look, where the login shell has it.
    #[serde(skip_serializing_if = "is_false")]
    also: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// Said over the places a later look sets up besides those of this command's
/// own environment.
const ALSO: &str = "Your login shell has these elsewhere, so Yori sets them up there too, by itself, soon after:";

fn show(plan: Plan, json: bool) -> Result<()> {
    let left_alone = problems(&plan.left_alone);
    if json {
        let rows: Vec<Row> = plan
            .parts
            .into_iter()
            .map(planned)
            .chain(left_alone)
            .chain(plan.also.into_iter().map(planned_also))
            .collect();
        println!("{}", serde_json::to_string(&rows)?);
        return Ok(());
    }
    print_planned(&plan.parts);
    print_problems(&left_alone);
    if !plan.also.is_empty() {
        println!("{ALSO}");
        print_planned(&plan.also);
    }
    Ok(())
}

fn planned(part: PlannedPart) -> Row {
    Row { agent: part.item, part: part.part, file: part.file, adds: Some(part.adds), why: None, also: false }
}

fn planned_also(part: PlannedPart) -> Row {
    Row { also: true, ..planned(part) }
}

fn print_planned(parts: &[PlannedPart]) {
    for part in parts {
        println!("{} ({})", part.file, part.item);
        for line in part.adds.lines() {
            println!("  + {line}");
        }
    }
}

fn say(what: What, step: Option<&Step>, also: Vec<PlannedPart>, json: bool) -> Result<()> {
    let items = step.map(|step| step.items.as_slice()).unwrap_or_default();
    let problems = problems(items);
    if json {
        let rows: Vec<Row> = problems.into_iter().chain(also.into_iter().map(planned_also)).collect();
        println!("{}", serde_json::to_string(&rows)?);
    } else {
        let names: Vec<_> = items.iter().map(|item| item.name.as_str()).collect();
        match what {
            What::Remove if names.is_empty() => println!("no agent here has anything of Yori's"),
            What::Remove => println!("Yori's parts are out of: {}", names.join(", ")),
            What::SetUp | What::Show => println!("set up: {}", names.join(", ")),
        }
        print_problems(&problems);
        print_also(&also);
    }
    ensure!(
        step.is_none_or(|step| step.standing != Standing::Failed),
        "some of it couldn't be done: run this again once that is put right"
    );
    Ok(())
}

/// Each file once: a file may take several parts.
fn print_also(also: &[PlannedPart]) {
    if also.is_empty() {
        return;
    }
    println!("{ALSO}");
    for file in also.iter().map(|part| &part.file).collect::<BTreeSet<_>>() {
        println!("  {file}");
    }
}

fn problems(items: &[Item]) -> Vec<Row> {
    let each = items.iter().flat_map(|item| item.problems.iter().map(move |problem| (item, problem)));
    let row = |(item, problem): (&Item, &Problem)| Row {
        agent: item.id.clone(),
        part: problem.part.clone(),
        file: problem.file.clone(),
        adds: None,
        why: Some(words(&problem.reason)),
        also: false,
    };
    each.map(row).collect()
}

fn print_problems(problems: &[Row]) {
    for problem in problems {
        println!("  {} in {}: {}", problem.part, problem.file, problem.why.as_deref().unwrap_or_default());
    }
}

fn words(reason: &Reason) -> String {
    match reason {
        Reason::ChangedMeanwhile => "something kept changing the file".into(),
        Reason::Unreadable => "the file can't be read, or is damaged".into(),
        Reason::NotWritable => "the file can't be written".into(),
        Reason::HasComments => "left alone: it has comments, which would be lost".into(),
        Reason::Foreign => "left alone: an entry of that name isn't Yori's".into(),
        Reason::NeedsProgram(program) => format!("left out: it needs {program}"),
        Reason::AddToPath(line) => format!("add to your shell: {line}"),
        Reason::Unknown => "the daemon gave a reason this yori doesn't know".into(),
    }
}
