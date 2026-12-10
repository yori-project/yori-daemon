//! How a runner starts: the chat is watched by the session's name or id
//! as the caller gave it, and kept by the id the machine resolved it to
//! (`ChatWatching`), never by the caller's spelling; then what was kept
//! before is told, as much as the caller asked for. Named by its id, a
//! session's kept chat is told before the machine answers: one whose
//! session ended (kept 30 days), or whose machine is away, is still read.

use super::{Command, Heard, Runner, Stop};
use crate::chat::Event;
use crate::session_chat::Backlog;
use crate::session_chat::events::ChatEvent;
use crate::session_chat::folder::clients::ClientMark;
use crate::session_chat::folder::kept_chat::retention::DialedMachine;
use crate::session_chat::work::step::Place;
use crate::v17::Core;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use yori_chat::Clock;

/// How many events a chat's watch holds for its runner.
const WATCH_QUEUE: usize = 64;

/// What a runner starts from.
pub(crate) struct Start {
    pub(crate) core: Arc<Core>,
    /// The home whose chat folder holds the keys.
    pub(crate) home: PathBuf,
    /// The device key of the session's machine.
    pub(crate) machine: [u8; 32],
    /// The session as the caller named it.
    pub(crate) asked: String,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) events: mpsc::Sender<ChatEvent>,
    pub(crate) backlog: Backlog,
}

/// Runs a session's chat from its first status until its caller drops it
/// or its watch ends.
pub(crate) async fn start(start: Start, commands: mpsc::Receiver<Command>) {
    let Start { core, home, machine, asked, clock, events, backlog } = start;
    let mut watch = watch(&core, &asked);
    // Named by its id, what was kept is told at once, the machine
    // answering or not; named otherwise, once the machine says its id.
    let (session, first) = match by_id(&asked) {
        Some(session) => (session, None),
        None => match watch.recv().await {
            Some(Event::Watching { session, status, held }) => (session.as_str().to_string(), Some((status, held))),
            Some(Event::Ended(end)) => {
                // Its first event: the queue has room.
                let _ = events.send(ChatEvent::Ended(end)).await;
                return;
            }
            _ => return,
        },
    };
    // The folder's lock may be another client's for a moment.
    let taken = tokio::task::spawn_blocking({
        let home = home.clone();
        move || ClientMark::take(&home)
    });
    let Some(taken) = joined(taken.await) else { return };
    let mark = match taken {
        Ok(mark) => mark,
        Err(failure) => {
            // Its first event: the queue has room.
            let _ = events.send(ChatEvent::Failed(failure)).await;
            return;
        }
    };
    let place = Place { home, machine, session, client: mark.id(), began: clock.now() };
    // Held until the mark is gone: the caller hears the runner's end (its
    // events closing) only once nothing of it writes to the folder.
    let ending = events.clone();
    let runner = Runner::new(core, place, clock, events);
    runner.begin(backlog, first, Heard { watch, commands }).await;
    // Its mark goes as it ends, under the folder's lock (which may be
    // another client's for a moment), off the async threads.
    joined(tokio::task::spawn_blocking(move || mark.end()).await);
    drop(ending);
}

/// What a blocking task gave back: nothing if the runtime shut down
/// before it ran (what it held dropped unrun). A panic in it goes on in
/// this task.
fn joined<T>(joined: Result<T, tokio::task::JoinError>) -> Option<T> {
    match joined {
        Ok(value) => Some(value),
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(_) => None,
    }
}

impl Runner {
    /// Tells what `backlog` asks for, then what the machine said `first`
    /// (when it answered before the chat could be read), then runs.
    async fn begin(mut self, backlog: Backlog, first: Option<(crate::chat::Status, u64)>, heard: Heard) {
        if self.tell_backlog(backlog).await.is_err() {
            return;
        }
        let going = match first {
            Some((status, held)) => self.on_watching(status, held).await,
            None => Ok(()),
        };
        if going.is_ok() {
            self.run(heard).await;
        }
    }
}

/// `asked`, when it names a session by its id as the machine writes one:
/// what its chat is kept by.
fn by_id(asked: &str) -> Option<String> {
    let id = yori_proto::parse_id(asked)?;
    (yori_proto::id_address(id) == asked).then(|| asked.to_string())
}

/// The watch of `session`'s chat. Its task ends once what it tells is
/// dropped.
pub(super) fn watch(core: &Arc<Core>, session: &str) -> mpsc::Receiver<Event> {
    let (told, events) = mpsc::channel(WATCH_QUEUE);
    tokio::spawn(crate::v17::chat::run(core.clone(), session.to_string(), told));
    events
}

impl Runner {
    /// Tells what was kept before this chat was opened, as much as
    /// `backlog` asks for; the rest is read, and never told. All of it is
    /// told from the kept chat as the caller reads; the last few are held
    /// for it; none is read past, a few files at a time.
    async fn tell_backlog(&mut self, backlog: Backlog) -> Result<(), Stop> {
        let dialed = self.dialed().await;
        self.step(move |step| step.delete_old(dialed.as_deref())).await?;
        let last = match backlog {
            Backlog::All => {
                self.tell_kept();
                return Ok(());
            }
            Backlog::Last(last) => last,
            Backlog::Nothing => 0,
        };
        let mut kept = VecDeque::new();
        loop {
            let (entries, more) = self.read_kept().await?;
            kept.extend(entries);
            kept.drain(..kept.len().saturating_sub(last));
            if !more {
                break;
            }
        }
        kept.into_iter().try_for_each(|entry| self.tell(ChatEvent::Kept(entry)))
    }
}

impl Runner {
    /// The machines this home's daemon dials, as it says now, asked before
    /// each step that deletes what is due: `None` when it can't be
    /// asked, so nothing is deleted by what it would say.
    pub(super) async fn dialed(&self) -> Option<Vec<DialedMachine>> {
        let machines = self.core.machines_dialed_now().await?;
        let reached_ago = |seen_ago: Option<u64>| seen_ago.map(std::time::Duration::from_secs);
        Some(machines.iter().map(|m| DialedMachine { key: m.key, reached_ago: reached_ago(m.seen_ago) }).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::joined;

    #[tokio::test]
    async fn a_task_cancelled_as_the_runtime_shuts_down_is_nothing_and_no_panic() {
        let task = tokio::spawn(std::future::pending::<()>());
        task.abort();
        assert_eq!(joined(task.await), None);
    }

    #[tokio::test]
    #[should_panic(expected = "the step broke")]
    async fn a_panic_in_a_blocking_task_goes_on_in_the_task_that_waited() {
        joined(tokio::task::spawn_blocking(|| panic!("the step broke")).await);
    }
}
