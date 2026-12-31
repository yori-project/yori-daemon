//! Setting up the machine: how its steps stand as its daemon tells them, what
//! one would write, and its owner's answers.

use super::{Core, Link, speech::Speech};
use crate::{Client, Error, Runtime, peer_text};
use std::sync::Arc;
use tokio::sync::watch;
use yori_net::name::shown_lines;
use yori_proto::setup::{Ask, CallerEnvironment, Item, Plan, PlannedPart, Reason, Reply, Step, StepAnswer};
use yori_proto::{ClientMsg, Refusal, ServerMsg, capability};

/// The latest listing; none before the first.
pub(super) type Told = watch::Sender<Option<Arc<[Step]>>>;

impl Client {
    /// How the machine's setup steps stand, and each change from now on, over
    /// later connections too. Called again, its daemon looks again at what is
    /// installed. Only for its owners.
    pub async fn watch_setup(&self) -> Result<SetupNews, Error> {
        let core = self.core.clone();
        let told = core.news.setup.subscribe();
        self.runtime.run(async move { core.watch_setup(&*core.current()?).await }).await??;
        Ok(SetupNews { told, read_one: false, _runtime: self.runtime.clone() })
    }

    /// What setting up `step` would write.
    pub async fn setup_plan(&self, step: String) -> Result<Vec<PlannedPart>, Error> {
        Ok(self.setup_plan_from(step, CallerEnvironment::new()).await?.parts)
    }

    /// What [`Client::answer_setup`] with a yes to `step` and the same
    /// `environment` would do, what it would leave alone, and what the daemon
    /// would add by itself soon after.
    pub async fn setup_plan_from(&self, step: String, environment: CallerEnvironment) -> Result<Plan, Error> {
        let core = self.core.clone();
        self.runtime
            .run(async move {
                match core.ask_setup(&*core.current()?, Ask::Plan { step, environment }).await? {
                    ServerMsg::Setup { reply: Reply::Plan(plan), .. } => Ok(plan_safe_to_show(plan)),
                    other => Err(unexpected(other)),
                }
            })
            .await?
    }

    /// Say what the owner answered: kept all together, or none of it. The work
    /// goes on after this returns; [`Client::watch_setup`] tells how.
    /// `environment`: this process's own `PATH` and the variables that move
    /// agents' settings, for a person at a command line. These answers are
    /// carried out with it, and nobody else's are.
    pub async fn answer_setup(&self, answers: Vec<StepAnswer>, environment: CallerEnvironment) -> Result<(), Error> {
        let core = self.core.clone();
        self.runtime
            .run(async move {
                match core.ask_setup(&*core.current()?, Ask::Answer { answers, environment }).await? {
                    ServerMsg::Done { .. } => Ok(()),
                    ServerMsg::Setup { reply: Reply::StepChanged, .. } => Err(Error::SetupChanged),
                    other => Err(unexpected(other)),
                }
            })
            .await?
    }
}

/// How the steps stand, the latest always: one that reads slowly misses what
/// was in between.
pub struct SetupNews {
    told: watch::Receiver<Option<Arc<[Step]>>>,
    read_one: bool,
    _runtime: Arc<Runtime>,
}

impl SetupNews {
    /// The next listing not yet read, at once if there is one. None once the
    /// client is gone.
    pub async fn next(&mut self) -> Option<Arc<[Step]>> {
        loop {
            // The first is unread however long ago it came.
            if self.read_one {
                self.told.changed().await.ok()?;
            }
            self.read_one = true;
            if let Some(steps) = self.told.borrow_and_update().clone() {
                return Some(steps);
            }
        }
    }
}

impl Link {
    pub(super) fn can_set_up(&self) -> bool {
        matches!(self.speech, Speech::One) && self.capabilities.iter().any(|c| c == capability::SETUP)
    }
}

impl Core {
    async fn ask_setup(&self, link: &Link, ask: Ask) -> Result<ServerMsg, Error> {
        if !link.can_set_up() {
            return Err(Error::Unsupported(format!(
                "update Yori on this machine to {} or later to set it up from here",
                capability::SETUP_SINCE
            )));
        }
        let id = self.id();
        link.ask(id, ClientMsg::Setup { id, ask }).await
    }

    async fn watch_setup(&self, link: &Link) -> Result<(), Error> {
        match self.ask_setup(link, Ask::Watch).await? {
            ServerMsg::Setup { reply: Reply::Steps(steps), .. } => {
                self.setup_told(steps);
                Ok(())
            }
            other => Err(unexpected(other)),
        }
    }

    pub(super) fn setup_told(&self, steps: Vec<Step>) {
        let steps: Vec<Step> = steps.into_iter().map(step_safe_to_show).collect();
        self.news.setup.send_replace(Some(steps.into()));
    }

    /// Whoever watched goes on watching over a new connection.
    pub(super) fn resume_watches(self: &Arc<Self>, link: &Arc<Link>) {
        self.resume_actions(link);
        self.resume_setup(link);
        self.resume_sandbox(link);
    }

    fn resume_setup(self: &Arc<Self>, link: &Arc<Link>) {
        if self.news.setup.receiver_count() == 0 || !link.can_set_up() {
            return;
        }
        let (core, link) = (self.clone(), link.clone());
        tokio::spawn(async move {
            if let Err(e) = core.watch_setup(&link).await {
                tracing::warn!("couldn't watch the machine's setup: {e}");
            }
        });
    }
}

/// Another machine's words are made safe as they come in, ids too: they are
/// shown where nothing better is known.
fn step_safe_to_show(step: Step) -> Step {
    Step {
        id: peer_text(&step.id),
        title: peer_text(&step.title),
        line: peer_text(&step.line),
        items: step.items.into_iter().map(item_safe_to_show).collect(),
        untold: step.untold.iter().map(|item| peer_text(item)).collect(),
        ..step
    }
}

fn item_safe_to_show(mut item: Item) -> Item {
    item.id = peer_text(&item.id);
    item.name = peer_text(&item.name);
    for problem in &mut item.problems {
        problem.part = peer_text(&problem.part);
        problem.file = path_safe_to_show(&problem.file);
        match &mut problem.reason {
            Reason::NeedsProgram(program) => *program = peer_text(program),
            Reason::AddToPath(line) => *line = peer_text(line),
            _ => {}
        }
    }
    item
}

fn plan_safe_to_show(plan: Plan) -> Plan {
    let part = |part: PlannedPart| PlannedPart {
        item: peer_text(&part.item),
        part: peer_text(&part.part),
        file: path_safe_to_show(&part.file),
        // What goes in a file has lines.
        adds: shown_lines(&part.adds),
    };
    Plan {
        parts: plan.parts.into_iter().map(part).collect(),
        left_alone: plan.left_alone.into_iter().map(item_safe_to_show).collect(),
        also: plan.also.into_iter().map(part).collect(),
        ..plan
    }
}

/// On one line, and whole: a path cut short names another file.
fn path_safe_to_show(path: &str) -> String {
    shown_lines(path).replace('\n', " ")
}

fn unexpected(answer: ServerMsg) -> Error {
    match answer {
        ServerMsg::Refused { refusal: Refusal::NotFound, .. } => {
            Error::Refused("this machine has nothing by that name to set up".into())
        }
        ServerMsg::Refused { .. } => Error::Refused("only an owner of a machine can set it up".into()),
        _ => Error::NotAnswered("unexpected answer about setting up".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_proto::setup::{Problem, Standing};

    const EVIL: &str = "a\u{1b}[2J\nforged\u{202e}";
    const SAFE: &str = "a [2J forged ";

    fn item(text: &str) -> Item {
        let problems = vec![
            Problem { part: text.into(), file: text.into(), reason: Reason::NeedsProgram(text.into()) },
            Problem { part: text.into(), file: text.into(), reason: Reason::AddToPath(text.into()) },
        ];
        Item { id: text.into(), name: text.into(), problems }
    }

    fn step(text: &str) -> Step {
        Step {
            id: text.into(),
            revision: 1,
            title: text.into(),
            line: text.into(),
            asks: true,
            standing: Standing::Failed,
            items: vec![item(text)],
            untold: vec![text.into()],
        }
    }

    fn plan(text: &str, adds: &str) -> Plan {
        let part = PlannedPart { item: text.into(), part: text.into(), file: text.into(), adds: adds.into() };
        Plan { revision: 1, parts: vec![part.clone()], left_alone: vec![item(text)], also: vec![part] }
    }

    #[test]
    fn nothing_another_machine_says_of_its_setup_can_act_on_a_terminal() {
        assert_eq!(step_safe_to_show(step(EVIL)), step(SAFE));
        assert_eq!(plan_safe_to_show(plan(EVIL, EVIL)), plan(SAFE, "a [2J\nforged "), "a file's lines stay lines");
    }

    #[test]
    fn a_long_path_stays_whole() {
        let path = format!("/{}", "folder/".repeat(100));
        assert_eq!(path_safe_to_show(&path), path);
    }
}
