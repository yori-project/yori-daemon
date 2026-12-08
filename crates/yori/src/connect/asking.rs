//! Asking the person running `yori connect`, at a terminal only, and
//! Ctrl-C, which stops a run at any point.

use super::events::Events;
use super::ssh;
use anyhow::{Result, bail};
use std::future::Future;

/// Ctrl-C, listened for from now on. `tokio::signal::ctrl_c()` listens only
/// once it is first polled, so one made for a wait that begins after a
/// prompt is shown (or work has started) missed a Ctrl-C typed in between,
/// and the wait never ended: it is polled once here, so the signal is
/// caught from this moment. Called in the runtime.
pub(super) fn ctrl_c_now() -> impl Future<Output = ()> {
    let mut stop = Box::pin(tokio::signal::ctrl_c());
    // Pending (nothing has come yet), but listening now. Done already only
    // if it couldn't listen, which ends the wait at once, as before.
    let done = futures_util::FutureExt::now_or_never(stop.as_mut()).is_some();
    async move {
        if !done {
            let _ = stop.await;
        }
    }
}

/// With `--events`, Ctrl-C while `work` runs stops it, so the run still
/// ends with `failed` (the steps that take back what they did catch it
/// themselves). Without, nothing changes: Ctrl-C there ends `yori` as before.
pub(super) async fn stoppable<T>(events: &Events, work: impl Future<Output = Result<T>>) -> Result<T> {
    if !events.on() {
        return work.await;
    }
    let stop = ctrl_c_now();
    tokio::select! {
        r = work => r,
        _ = stop => {
            println!();
            bail!("stopped (Ctrl-C)")
        }
    }
}

/// Asks the person running `yori connect` its questions, as pairing asks
/// (`pair::Typed`).
pub(super) struct Asker {
    lines: crate::pair::Typed,
    /// `--yes`: every question of its own answered yes.
    yes: bool,
}

impl Asker {
    /// Made only once ssh no longer reads the terminal (its own questions
    /// come first).
    pub(super) fn new(yes: bool) -> Asker {
        Asker { lines: crate::pair::typed(), yes }
    }

    /// Ask `question` `[y/N]`: only `y`, typed at a terminal after the
    /// question was shown, is a yes. With no terminal on stdin (a pipe, a
    /// script) nobody can answer, so it is a no; what was typed before the
    /// question is thrown away before it is shown, never after, so an answer
    /// typed the moment it appears counts. Ctrl-C stops everything: an
    /// `Err`. `id` names the question in the events (`go-on`, `linger`).
    pub(super) async fn ask(
        &mut self,
        session: Option<&ssh::Session>,
        events: &Events,
        id: &str,
        question: &str,
    ) -> Result<bool> {
        events.question(id, question);
        if self.yes {
            println!("{question} [y/N] yes (--yes)");
            events.answer(id, true);
            return Ok(true);
        }
        if !crate::pair::at_a_terminal() {
            println!("{question} [y/N] no: stdin isn't a terminal, so nobody is there to say yes");
            events.answer(id, false);
            return Ok(false);
        }
        // The shared connection stays open however long the answer takes.
        let _held = session.and_then(ssh::Session::hold);
        // Listening before the question shows: a Ctrl-C the moment it does stops it.
        let stop = ctrl_c_now();
        self.lines.ask(&format!("{question} [y/N] "));
        tokio::select! {
            answer = self.lines.answer() => {
                let yes = answer.is_some_and(|l| crate::pair::yes(&l));
                events.answer(id, yes);
                Ok(yes)
            }
            _ = stop => {
                println!();
                bail!("stopped (Ctrl-C)")
            }
        }
    }

    /// Ask `Go on?` before anything is changed on `dest`: `Err` unless the
    /// answer is yes.
    pub(super) async fn go_on(&mut self, session: &ssh::Session, events: &Events, dest: &str) -> Result<()> {
        let yes = self
            .ask(Some(session), events, "go-on", "Go on?")
            .await
            .map_err(|e| e.context(format!("nothing was changed on {dest}")))?;
        if !yes {
            bail!("nothing was changed on {dest}");
        }
        Ok(())
    }
}

/// The plan's numbered lines, and the line after them.
pub(super) fn show_plan(items: &[String], note: Option<&str>) {
    for (n, item) in items.iter().enumerate() {
        println!("  {}. {item}", n + 1);
    }
    if let Some(note) = note {
        println!("{note}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn with_no_terminal_on_stdin_every_question_is_a_no() {
        use std::io::IsTerminal as _;
        if std::io::stdin().is_terminal() {
            return; // Run by hand at a terminal: it would wait for an answer.
        }
        assert!(!Asker::new(false).ask(None, &Events::none(), "go-on", "Go on?").await.unwrap());
    }
}
