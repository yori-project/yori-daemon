//! Setting up this machine once an owner of it agrees: what each step's owner
//! wants is kept, and one worker makes the files match it (`worker`).
//!
//! Every answer is kept before it is acknowledged and never refused as busy:
//! the latest stands, and the worker takes it up at once. How the steps stand
//! is told to each owner's client that watches, the latest always.

mod login_shell;
mod steps;
mod telling;
mod worker;

use crate::Daemon;
use crate::conn::Conn;
use crate::log::log;
use crate::state::{self, Loaded, SetupKept, Steps};
use crate::task_guard::TaskGuard;
use anyhow::{Result, bail, ensure};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};
use yori_proto::setup::{self as told, Ask, CallerEnvironment, Reply, StepAnswer};
use yori_proto::{Refusal, ServerMsg, capability};
use yori_setup::{Answer, Environment, Item, Wanted};

/// How long a listing waits for the first look: most login shells say their
/// environment sooner, and what a slower one says is told once it does.
const FIRST_LOOK_WAIT: Duration = Duration::from_secs(6);

/// The longest value a caller may give one of its variables.
const MAX_VARIABLE: usize = 32 << 10;

#[derive(Default)]
pub(crate) struct Setup {
    state: Mutex<State>,
    /// There is something for the worker to do.
    wake: Arc<Notify>,
    /// Counts what there is to tell.
    changed: watch::Sender<u64>,
    looked: watch::Sender<bool>,
    watchers: Mutex<BTreeMap<u64, TaskGuard>>,
    worker: Mutex<Option<TaskGuard>>,
    shells: login_shell::LoginShells,
}

#[derive(Default)]
struct State {
    /// Where the answers are kept; none for a daemon with no home, and while
    /// a file of a later release, or one that can't be read, is left alone.
    home: Option<PathBuf>,
    steps: Steps,
    kept: SetupKept,
    /// What each step covers here, as last looked.
    items: BTreeMap<&'static str, Vec<Item>>,
    working: Option<&'static str>,
    /// How many answers were kept, and how many the worker had taken up by
    /// the end of its last run: between the two, one waits its turn.
    answers: u64,
    taken_up: u64,
    looked_at: Option<Instant>,
    /// A next daemon has the file now.
    sealed: bool,
}

impl State {
    fn is_working_on(&self, step: &str, wanted: &Wanted) -> bool {
        self.working == Some(step) || (wanted.pending.is_some() && self.answers > self.taken_up)
    }

    fn save(&mut self) -> Result<()> {
        match &self.home {
            Some(_) if self.sealed => bail!("the daemon is restarting; try again in a moment"),
            Some(home) => state::save_setup(home, &self.steps, &mut self.kept),
            None => bail!("Yori can't keep what is set up on this machine: the daemon's log says why"),
        }
    }
}

impl Setup {
    pub(crate) fn forget(&self, conn: u64) {
        self.watchers.lock().unwrap().remove(&conn);
    }

    /// From now on the next daemon has the file. What isn't finished is said
    /// in it.
    pub(crate) fn seal(&self) {
        self.state.lock().unwrap().sealed = true;
        self.shells.end();
    }

    /// After [`Setup::seal`]: whether every login shell it was asking has ended.
    pub(crate) async fn login_shells_ended(&self) -> bool {
        self.shells.ended().await
    }

    /// The hand-over failed: this daemon carries on.
    pub(crate) fn unseal(&self) {
        self.shells.carry_on();
        self.state.lock().unwrap().sealed = false;
        self.wake.notify_one();
    }

    fn tell(&self) {
        self.changed.send_modify(|count| *count += 1);
    }
}

impl Daemon {
    /// Read what was agreed to, and start the worker, which first finishes
    /// and refreshes that.
    pub(crate) async fn start_setup(&self, home: &Path) -> Result<()> {
        let reading = home.to_path_buf();
        match tokio::task::spawn_blocking(move || state::load_setup(&reading)).await? {
            Ok(Loaded::LeftAlone(why)) => {
                log!(self.config.log, "yori: what is set up on this machine is left alone: {why:?}");
                return Ok(());
            }
            Err(why) => {
                log!(self.config.log, "yori: what is set up on this machine can't be read, and is left alone: {why:#}");
                return Ok(());
            }
            Ok(loaded) => {
                let mut state = self.setup.state.lock().unwrap();
                state.home = Some(home.to_path_buf());
                if let Loaded::Read { value, kept } = loaded {
                    (state.steps, state.kept) = (value, kept);
                }
            }
        }
        if self.setup.state.lock().unwrap().steps.values().any(Wanted::is_worth_a_look) {
            self.setup.wake.notify_one();
        }
        let me = self.me.clone();
        *self.setup.worker.lock().unwrap() = Some(TaskGuard::spawn(worker::run(me, self.setup.wake.clone())));
        Ok(())
    }

    pub(crate) async fn setup_request(&self, conn: &Conn, id: u64, ask: Ask) -> Result<ServerMsg> {
        if !conn.grant.owns_machine() || !conn.listed(capability::SETUP) {
            return Ok(ServerMsg::Refused { id, refusal: Refusal::NotAllowed });
        }
        match ask {
            Ask::Watch => {
                self.look_for_setup().await;
                self.watch_setup(conn);
                Ok(ServerMsg::Setup { id, reply: Reply::Steps(self.setup_steps()) })
            }
            Ask::Plan { step, environment } => self.setup_plan(id, step, said_by(conn, environment)?).await,
            Ask::Answer { answers, environment } => {
                self.not_handing_over()?;
                self.answer_setup(id, answers, said_by(conn, environment)?).await
            }
        }
    }

    /// Have the worker look again, waiting for it only the first time.
    async fn look_for_setup(&self) {
        self.setup.wake.notify_one();
        if self.setup.state.lock().unwrap().home.is_none() {
            return;
        }
        let mut looked = self.setup.looked.subscribe();
        let _ = tokio::time::timeout(FIRST_LOOK_WAIT, looked.wait_for(|looked| *looked)).await;
    }

    async fn answer_setup(&self, id: u64, answers: Vec<StepAnswer>, caller: Environment) -> Result<ServerMsg> {
        for answer in &answers {
            match steps::facts(&answer.step) {
                None => return Ok(ServerMsg::Refused { id, refusal: Refusal::NotFound }),
                Some(facts) if facts.revision != answer.revision => {
                    return Ok(ServerMsg::Setup { id, reply: Reply::StepChanged });
                }
                Some(_) => {}
            }
        }
        let me = self.me.upgrade().expect("a daemon answering is there");
        tokio::task::spawn_blocking(move || me.keep_answers(answers, caller)).await??;
        self.setup.wake.notify_one();
        self.setup.tell();
        Ok(ServerMsg::Done { id })
    }

    /// All of them, or none if they can't be written.
    fn keep_answers(self: Arc<Self>, answers: Vec<StepAnswer>, caller: Environment) -> Result<()> {
        let mut state = self.setup.state.lock().unwrap();
        let before = state.steps.clone();
        for StepAnswer { step, revision, answer } in answers {
            state.steps.entry(step).or_default().answer(wanted_answer(answer), revision, caller.clone());
        }
        if let Err(why) = state.save() {
            state.steps = before;
            return Err(why);
        }
        state.answers += 1;
        Ok(())
    }
}

fn wanted_answer(answer: told::Answer) -> Answer {
    match answer {
        told::Answer::SetUp => Answer::SetUp,
        told::Answer::NotNow => Answer::NotNow,
        told::Answer::Remove => Answer::Remove,
        told::Answer::Retry => Answer::Retry,
        told::Answer::Undo(items) => Answer::Undo(items.into_iter().collect()),
        told::Answer::Told(items) => Answer::Told(items.into_iter().collect()),
    }
}

/// Of what a caller says of its environment, what a step looks at. Heeded only
/// from this machine: another one's folders mean nothing here.
fn said_by(conn: &Conn, environment: CallerEnvironment) -> Result<Environment> {
    if conn.peer.is_network() {
        return Ok(Environment::new());
    }
    let known = yori_setup::agents::variables();
    let mut heeded = Environment::new();
    for (name, value) in environment.into_iter().filter(|(name, _)| known.contains(name)) {
        ensure!(value.len() <= MAX_VARIABLE, "{name} is longer than {MAX_VARIABLE} bytes");
        heeded.insert(name, OsString::from_vec(value));
    }
    Ok(heeded)
}
