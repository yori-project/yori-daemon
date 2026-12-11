//! One terminal's ports, kept current while its program runs: a task that
//! sleeps until something says they may have changed, then looks them up
//! (off the async threads) and tells the terminal. A lookup that fails
//! tells nothing: what was told, and the ends watched, stand until one
//! works.

use super::due::{Why, next_look};
use super::exits::Exits;
use super::listening::{self, Held};
use super::{Lookups, Processes};
use crate::TaskGuard;
use crate::terminal::Terminal;
use std::sync::{Arc, Weak};
use std::time::Instant;
use tokio::sync::Notify;

/// A terminal's ports being kept current: stops when dropped (its program
/// ended, or the terminal is gone).
pub(crate) struct Watch {
    output: Arc<Notify>,
    _task: TaskGuard,
}

impl Watch {
    /// Keep `terminal`'s ports current, as its `processes` listen: looked
    /// up first as `first` says, then as the module docs say.
    pub(crate) fn start(terminal: Weak<Terminal>, processes: Processes, lookups: Arc<Lookups>, first: Why) -> Watch {
        let output = Arc::new(Notify::new());
        let task = TaskGuard::spawn(keep_current(terminal, processes, first, lookups, output.clone()));
        Watch { output, _task: task }
    }

    /// Its program wrote output. Cheap: called for every write.
    pub(crate) fn output(&self) {
        self.output.notify_one();
    }
}

/// Look up the terminal's ports whenever they are due, until it is gone:
/// `processes`, first looked at as `first` says.
async fn keep_current(
    terminal: Weak<Terminal>,
    processes: Processes,
    first: Why,
    lookups: Arc<Lookups>,
    output: Arc<Notify>,
) {
    let after = yori_proto::timers::get().ports_look_after;
    let mut last: Option<Instant> = None;
    let mut due = Some(next_look(first, Instant::now(), None, None, after));
    let mut exits: Option<Exits> = None;
    loop {
        tokio::select! {
            () = sleep_until(due) => {
                (due, last) = (None, Some(Instant::now()));
                let Some(looked) = look_up(&lookups, &processes).await else { return };
                let Some(t) = terminal.upgrade() else { return };
                match looked {
                    Ok(held) => {
                        t.set_ports(listening::told(&held));
                        exits = watch_exits(&held, &lookups).unwrap_or(exits);
                    }
                    Err(e) => lookups.said(&e),
                }
            }
            () = output.notified() => due = Some(next_look(Why::Output, Instant::now(), last, due, after)),
            heard = ended(exits.as_ref()) => {
                exits = None;
                match heard {
                    Ok(()) => due = Some(next_look(Why::Ended, Instant::now(), last, due, after)),
                    Err(e) => lookups.said(&e),
                }
            }
        }
    }
}

/// Returns at `due`, never if nothing is due.
async fn sleep_until(due: Option<Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due.into()).await,
        None => std::future::pending().await,
    }
}

/// Returns once a watched process has ended, or their ends can no longer
/// be waited for; never if none is watched.
async fn ended(exits: Option<&Exits>) -> std::io::Result<()> {
    match exits {
        Some(exits) => exits.ended().await,
        None => std::future::pending().await,
    }
}

/// The ports `processes` hold now; `None` if the runtime is stopping.
async fn look_up(lookups: &Arc<Lookups>, processes: &Processes) -> Option<std::io::Result<Vec<Held>>> {
    let (lookups, processes) = (lookups.clone(), processes.clone());
    tokio::task::spawn_blocking(move || lookups.of_terminal(&processes)).await.ok()
}

/// The processes whose end may close a port told, watched: `Some(None)`
/// if nothing is told, `None` if they can't be watched (said in the log),
/// so the ends watched before stand.
fn watch_exits(held: &[Held], lookups: &Lookups) -> Option<Option<Exits>> {
    let watched = listening::watched(held);
    if watched.is_empty() {
        return Some(None);
    }
    Exits::of(&watched).map(Some).map_err(|e| lookups.said(&e)).ok()
}

#[cfg(test)]
mod tests;
