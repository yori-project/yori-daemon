//! Every request and answer about setting up a machine, each case once.

use crate::setup::{Answer, Ask, Item, Plan, PlannedPart, Problem, Reason, Reply, Standing, Step, StepAnswer};
use crate::{ClientMsg, ServerMsg};

pub(super) fn requests() -> Vec<ClientMsg> {
    let items = vec!["codex".to_string()];
    let answers = [
        Answer::SetUp,
        Answer::NotNow,
        Answer::Remove,
        Answer::Retry,
        Answer::Undo(items.clone()),
        Answer::Told(items),
    ];
    let answers = answers.map(|answer| StepAnswer { step: "agents".into(), revision: 2, answer }).to_vec();
    let environment = vec![("PATH".to_string(), b"/bin:/\xff".to_vec())];
    let plan = Ask::Plan { step: "agents".into(), environment: environment.clone() };
    [Ask::Watch, plan, Ask::Answer { answers, environment }].map(|ask| ClientMsg::Setup { id: 9, ask }).to_vec()
}

pub(super) fn told() -> Vec<ServerMsg> {
    let reasons = [
        Reason::ChangedMeanwhile,
        Reason::Unreadable,
        Reason::NotWritable,
        Reason::HasComments,
        Reason::Foreign,
        Reason::NeedsProgram("jq".into()),
        Reason::AddToPath("export PATH=\"$HOME/.local/bin:$PATH\"".into()),
        Reason::Unknown,
    ];
    let problem = |reason| Problem { part: "tools".into(), file: "/home/kai/.agent.json".into(), reason };
    let standings = [
        Standing::NeedsSetup,
        Standing::Working,
        Standing::Failed,
        Standing::SetUp { more: false },
        Standing::SetUp { more: true },
        Standing::NotNow,
        Standing::Unknown,
    ];
    let item = Item { id: "codex".into(), name: "Codex".into(), problems: reasons.map(problem).to_vec() };
    let step = |standing| Step {
        id: "agents".into(),
        revision: 2,
        title: "Connect your agents".into(),
        line: "What they gain.".into(),
        asks: true,
        standing,
        items: vec![item.clone()],
        untold: vec!["codex".into()],
    };
    let part = PlannedPart {
        item: "codex".into(),
        part: "tools".into(),
        file: "/home/kai/.agent.json".into(),
        adds: "yori: yori mcp".into(),
    };
    let also = PlannedPart { file: "/home/kai/usual/.agent.json".into(), ..part.clone() };
    let plan = Plan { revision: 2, parts: vec![part], left_alone: vec![item.clone()], also: vec![also] };
    [Reply::Steps(standings.map(step).to_vec()), Reply::Plan(plan), Reply::StepChanged]
        .map(|reply| ServerMsg::Setup { id: 9, reply })
        .to_vec()
}
