//! Setting up a machine in major one.

use super::areas::{Area, Taken};
use crate::setup::{
    Answer, Ask, CallerEnvironment, Item, MAX_ITEMS, MAX_STEPS, Plan, PlannedPart, Problem, Reason, Reply, Standing,
    Step, StepAnswer,
};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::{Context as _, Result, ensure};
use wire::setup_answer::Answer as WireAnswer;
use wire::{from_daemon::Message as FromDaemon, to_daemon::Message as ToDaemon};

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries { requests: &["Setup"], to_clients: &["Setup"] },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let ask = match case {
        ToDaemon::WatchSetup(_) => Ok(Ask::Watch),
        ToDaemon::PlanSetup(a) => Ok(Ask::Plan { step: a.step, environment: environment(a.environment) }),
        ToDaemon::AnswerSetup(a) => answers(a),
        other => return Taken::Not(other),
    };
    Taken::Mine(ask.map(|ask| ClientMsg::Setup { id, ask }))
}

fn answers(asked: wire::AnswerSetup) -> Result<Ask> {
    ensure!(asked.answers.len() <= MAX_STEPS, "more than {MAX_STEPS} answers");
    let answers = asked.answers.into_iter().map(step_answer).collect::<Result<_>>()?;
    Ok(Ask::Answer { answers, environment: environment(asked.environment) })
}

fn environment(said: Vec<wire::SetupVariable>) -> CallerEnvironment {
    said.into_iter().map(|variable| (variable.name, variable.value)).collect()
}

fn step_answer(a: wire::SetupAnswer) -> Result<StepAnswer> {
    let items = |named: wire::SetupItems| {
        ensure!(named.items.len() <= MAX_ITEMS, "more than {MAX_ITEMS} items");
        Ok(named.items)
    };
    let answer = match a.answer.context("missing answer")? {
        WireAnswer::SetUp(_) => Answer::SetUp,
        WireAnswer::NotNow(_) => Answer::NotNow,
        WireAnswer::Remove(_) => Answer::Remove,
        WireAnswer::Retry(_) => Answer::Retry,
        WireAnswer::Undo(named) => Answer::Undo(items(named)?),
        WireAnswer::Told(named) => Answer::Told(items(named)?),
    };
    Ok(StepAnswer { step: a.step, revision: a.revision, answer })
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    let ClientMsg::Setup { ask, .. } = msg else { return None };
    Some(match ask {
        Ask::Watch => ToDaemon::WatchSetup(wire::WatchSetup {}),
        Ask::Plan { step, environment } => {
            ToDaemon::PlanSetup(wire::PlanSetup { step: step.clone(), environment: wire_environment(environment) })
        }
        Ask::Answer { answers, environment } => ToDaemon::AnswerSetup(wire::AnswerSetup {
            answers: answers.iter().map(wire_step_answer).collect(),
            environment: wire_environment(environment),
        }),
    })
}

fn wire_environment(said: &CallerEnvironment) -> Vec<wire::SetupVariable> {
    said.iter().map(|(name, value)| wire::SetupVariable { name: name.clone(), value: value.clone() }).collect()
}

fn wire_step_answer(a: &StepAnswer) -> wire::SetupAnswer {
    let all = wire::SetupAll {};
    let answer = match &a.answer {
        Answer::SetUp => WireAnswer::SetUp(all),
        Answer::NotNow => WireAnswer::NotNow(all),
        Answer::Remove => WireAnswer::Remove(all),
        Answer::Retry => WireAnswer::Retry(all),
        Answer::Undo(items) => WireAnswer::Undo(wire::SetupItems { items: items.clone() }),
        Answer::Told(items) => WireAnswer::Told(wire::SetupItems { items: items.clone() }),
    };
    wire::SetupAnswer { step: a.step.clone(), revision: a.revision, answer: Some(answer) }
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let reply = match case {
        FromDaemon::SetupSteps(s) => steps(s),
        FromDaemon::SetupPlan(p) => Ok(Reply::Plan(plan(p))),
        FromDaemon::SetupStepChanged(_) => Ok(Reply::StepChanged),
        other => return Taken::Not(other),
    };
    Taken::Mine(reply.map(|reply| ServerMsg::Setup { id, reply }))
}

fn steps(told: wire::SetupSteps) -> Result<Reply> {
    ensure!(told.steps.len() <= MAX_STEPS, "more than {MAX_STEPS} steps");
    Ok(Reply::Steps(told.steps.into_iter().map(step).collect()))
}

fn step(s: wire::SetupStep) -> Step {
    let standing = match wire::SetupStanding::try_from(s.standing) {
        Ok(wire::SetupStanding::NeedsSetup) => Standing::NeedsSetup,
        Ok(wire::SetupStanding::Working) => Standing::Working,
        Ok(wire::SetupStanding::Failed) => Standing::Failed,
        Ok(wire::SetupStanding::SetUp) => Standing::SetUp { more: s.more },
        Ok(wire::SetupStanding::NotNow) => Standing::NotNow,
        Ok(wire::SetupStanding::Unspecified) | Err(_) => Standing::Unknown,
    };
    Step {
        id: s.id,
        revision: s.revision,
        title: s.title,
        line: s.line,
        asks: s.asks,
        standing,
        items: s.items.into_iter().map(item).collect(),
        untold: s.untold,
    }
}

fn item(i: wire::SetupItem) -> Item {
    Item { id: i.id, name: i.name, problems: i.problems.into_iter().map(problem).collect() }
}

fn problem(p: wire::SetupProblem) -> Problem {
    let reason = match wire::SetupReason::try_from(p.reason) {
        Ok(wire::SetupReason::ChangedMeanwhile) => Reason::ChangedMeanwhile,
        Ok(wire::SetupReason::Unreadable) => Reason::Unreadable,
        Ok(wire::SetupReason::NotWritable) => Reason::NotWritable,
        Ok(wire::SetupReason::HasComments) => Reason::HasComments,
        Ok(wire::SetupReason::Foreign) => Reason::Foreign,
        Ok(wire::SetupReason::NeedsProgram) => Reason::NeedsProgram(p.program),
        Ok(wire::SetupReason::AddToPath) => Reason::AddToPath(p.line),
        Ok(wire::SetupReason::Unspecified) | Err(_) => Reason::Unknown,
    };
    Problem { part: p.part, file: p.file, reason }
}

fn plan(p: wire::SetupPlan) -> Plan {
    Plan {
        revision: p.revision,
        parts: p.parts.into_iter().map(planned).collect(),
        left_alone: p.left_alone.into_iter().map(item).collect(),
        also: p.also.into_iter().map(planned).collect(),
    }
}

fn planned(p: wire::SetupPlannedPart) -> PlannedPart {
    PlannedPart { item: p.item, part: p.part, file: p.file, adds: p.adds }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    let ServerMsg::Setup { reply, .. } = msg else { return None };
    Some(match reply {
        Reply::Steps(steps) => {
            FromDaemon::SetupSteps(wire::SetupSteps { steps: steps.iter().map(wire_step).collect() })
        }
        Reply::Plan(plan) => FromDaemon::SetupPlan(wire::SetupPlan {
            parts: plan.parts.iter().map(wire_planned).collect(),
            revision: plan.revision,
            left_alone: plan.left_alone.iter().map(wire_item).collect(),
            also: plan.also.iter().map(wire_planned).collect(),
        }),
        Reply::StepChanged => FromDaemon::SetupStepChanged(wire::SetupStepChanged {}),
    })
}

fn wire_step(s: &Step) -> wire::SetupStep {
    let standing = match s.standing {
        Standing::NeedsSetup => wire::SetupStanding::NeedsSetup,
        Standing::Working => wire::SetupStanding::Working,
        Standing::Failed => wire::SetupStanding::Failed,
        Standing::SetUp { .. } => wire::SetupStanding::SetUp,
        Standing::NotNow => wire::SetupStanding::NotNow,
        Standing::Unknown => wire::SetupStanding::Unspecified,
    };
    wire::SetupStep {
        id: s.id.clone(),
        revision: s.revision,
        title: s.title.clone(),
        line: s.line.clone(),
        asks: s.asks,
        standing: standing.into(),
        more: s.standing == Standing::SetUp { more: true },
        items: s.items.iter().map(wire_item).collect(),
        untold: s.untold.clone(),
    }
}

fn wire_item(i: &Item) -> wire::SetupItem {
    wire::SetupItem { id: i.id.clone(), name: i.name.clone(), problems: i.problems.iter().map(wire_problem).collect() }
}

fn wire_problem(p: &Problem) -> wire::SetupProblem {
    let (reason, program, line) = match &p.reason {
        Reason::ChangedMeanwhile => (wire::SetupReason::ChangedMeanwhile, "", ""),
        Reason::Unreadable => (wire::SetupReason::Unreadable, "", ""),
        Reason::NotWritable => (wire::SetupReason::NotWritable, "", ""),
        Reason::HasComments => (wire::SetupReason::HasComments, "", ""),
        Reason::Foreign => (wire::SetupReason::Foreign, "", ""),
        Reason::NeedsProgram(program) => (wire::SetupReason::NeedsProgram, program.as_str(), ""),
        Reason::AddToPath(line) => (wire::SetupReason::AddToPath, "", line.as_str()),
        Reason::Unknown => (wire::SetupReason::Unspecified, "", ""),
    };
    wire::SetupProblem {
        part: p.part.clone(),
        file: p.file.clone(),
        reason: reason.into(),
        program: program.into(),
        line: line.into(),
    }
}

fn wire_planned(p: &PlannedPart) -> wire::SetupPlannedPart {
    wire::SetupPlannedPart { item: p.item.clone(), part: p.part.clone(), file: p.file.clone(), adds: p.adds.clone() }
}

#[test]
fn what_a_later_daemon_tells_reads_as_unknown_never_as_an_error() {
    let later = wire::SetupStep { standing: 99, ..Default::default() };
    assert_eq!(step(later).standing, Standing::Unknown);
    assert_eq!(problem(wire::SetupProblem { reason: 99, ..Default::default() }).reason, Reason::Unknown);
    assert!(step_answer(wire::SetupAnswer::default()).is_err(), "an answer it can't read is never a yes");
}
