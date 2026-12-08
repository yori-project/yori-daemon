//! Orchestration: helpers started, typed into and read
//! as an agent does, each answered or refused as a value.

use super::Core;
use super::sessions::find;
use super::terminals::LISTED_WAIT;
use crate::{Error, Feature, TerminalId};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

impl Core {
    /// Orchestration is this daemon's: refused here,
    /// unasked, if it isn't.
    fn orchestrates(&self) -> Result<(), Error> {
        match self.can(Feature::Orchestrate) {
            true => Ok(()),
            false => Err(Error::NotAnswered("this machine's daemon is an older build, which can't do that".into())),
        }
    }

    /// The terminal this connection was made from, as the daemon found it.
    pub async fn caller(&self) -> Result<Option<crate::orchestrate::Placed>, Error> {
        self.orchestrates()?;
        match self.ask(|id| ClientMsg::Caller { id }).await? {
            ServerMsg::Caller { caller, .. } => Ok(caller.map(placed)),
            other => Err(unexpected(&other)),
        }
    }

    /// Start a helper of the terminal this connection was made from;
    /// once it is listed.
    pub async fn run(&self, run: crate::orchestrate::Run) -> Result<Answered<crate::orchestrate::Ran>, Error> {
        self.orchestrates()?;
        let cwd = match run.folder {
            Some(folder) => match folder.into_os_string().into_string() {
                Ok(folder) => Some(folder),
                Err(folder) => return Err(Error::NotAnswered(format!("the folder {folder:?} isn't valid UTF-8"))),
            },
            None => None,
        };
        let (name, command, outlive) = (run.name, run.command, run.outlive);
        let answer = self.ask(|id| ClientMsg::Run { id, name, command, cwd, outlive }).await?;
        let ran = match answer {
            ServerMsg::Ran { helper, parent, .. } => {
                crate::orchestrate::Ran { helper: placed(helper), parent: placed(parent) }
            }
            ServerMsg::Refused { refusal, .. } => return refusal_of(refusal),
            other => return Err(unexpected(&other)),
        };
        // Its listing comes as an event, apart from the answer.
        let helper = ran.helper.id.clone();
        self.until_listed(LISTED_WAIT, |s| find(s, helper.as_str()).is_some()).await;
        Ok(Ok(ran))
    }

    /// Type `text` into `terminal` as an agent does, then Enter if `enter`.
    pub async fn send(&self, terminal: &str, text: String, enter: bool) -> Result<Answered<()>, Error> {
        self.orchestrates()?;
        let answer = self.ask(|id| ClientMsg::Send { id, terminal: terminal.into(), text, enter }).await?;
        done(answer)
    }

    /// Press `keys` in `terminal` as an agent does.
    pub async fn keys(&self, terminal: &str, keys: crate::orchestrate::Keys) -> Result<Answered<()>, Error> {
        self.orchestrates()?;
        let answer = self.ask(|id| ClientMsg::Keys { id, terminal: terminal.into(), keys: keys.0 }).await?;
        done(answer)
    }

    /// `terminal`'s screen as text, with `history` lines before it.
    pub async fn read(&self, terminal: &str, history: u32) -> Result<Answered<crate::orchestrate::ScreenText>, Error> {
        self.orchestrates()?;
        match self.ask(|id| ClientMsg::Read { id, terminal: terminal.into(), history }).await? {
            ServerMsg::Text { text, .. } => Ok(Ok(crate::orchestrate::ScreenText {
                lines: text.lines,
                history: text.history,
                cursor: text.cursor,
                cols: text.cols,
                rows: text.rows,
                title: text.title,
                folder: text.folder,
                alternate: text.alternate,
                agent: text.agent.map(|a| crate::Agent {
                    state: a.state,
                    needs: a.needs,
                    app: a.app,
                    title: a.title,
                    msg: a.msg,
                    progress: a.progress,
                    turn: a.turn,
                    held_when_heard: std::time::Duration::from_secs(a.since),
                    heard: std::time::Instant::now(),
                    // A daemon that reads (25) keeps seen (24).
                    seen: a.seen,
                    asked_at: a.asked_at,
                    moved_since_asked: a.moved_since_asked,
                }),
            })),
            ServerMsg::Refused { refusal, .. } => refusal_of(refusal),
            other => Err(unexpected(&other)),
        }
    }
}

/// What an orchestration request came to: done, or refused as the daemon
/// said (a value).
pub(crate) type Answered<T> = Result<T, crate::orchestrate::Refusal>;

fn placed(p: proto::Placed) -> crate::orchestrate::Placed {
    crate::orchestrate::Placed { id: TerminalId::new(proto::id_address(p.id)), address: p.address }
}

/// A request answered `Done`, or refused.
fn done(answer: ServerMsg) -> Result<Answered<()>, Error> {
    match answer {
        ServerMsg::Done { .. } => Ok(Ok(())),
        ServerMsg::Refused { refusal, .. } => refusal_of(refusal),
        other => Err(unexpected(&other)),
    }
}

fn refusal_of<T>(refusal: proto::Refusal) -> Result<Answered<T>, Error> {
    match crate::orchestrate::Refusal::from_wire(refusal) {
        Some(r) => Ok(Err(r)),
        None => Err(Error::Refused("the daemon refused it".into())),
    }
}

fn unexpected(answer: &ServerMsg) -> Error {
    Error::NotAnswered(format!("the daemon answered something else: {answer:?}"))
}
