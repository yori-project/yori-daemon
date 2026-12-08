//! What a CLI person's windows showed: each window's screen, log and titles as
//! the person saw them, and the view of all of them that waits read.

use super::status::Status;
use std::time::Duration;

/// What a window is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// `yori new` or `yori attach`: the window shows this terminal.
    Shows(String),
    /// A command that prints and exits (`yori ls`, `yori kill`).
    Command,
    /// A command that asks the person things and waits for their answers
    /// (`yori pair`): the window is called this.
    Asks(String),
}

/// One window as the person saw it.
pub(crate) struct Window {
    pub purpose: Purpose,
    /// The command line, `yori attach pair`.
    pub command: String,
    /// When it opened, from the start of the run.
    pub opened: Duration,
    pub screen: yori_vt::Screen,
    /// Every byte it showed, for "never saw".
    pub log: Vec<u8>,
    /// Every window title, with when it was set.
    pub titles: Vec<(Duration, String)>,
    /// How the command ended, once it has (`exit code 0`, `signal SIGKILL`).
    pub exited: Option<String>,
    /// With an answering terminal: answers asked for and not sent yet.
    pub answers_pending: usize,
    /// With an answering terminal: it has been asked for the device
    /// attributes, the last thing `yori attach` asks.
    pub asked_last: bool,
}

impl Window {
    pub fn running(&self) -> bool {
        self.exited.is_none()
    }

    /// An answering terminal has sent every answer `yori` asked for.
    pub fn answered(&self) -> bool {
        self.asked_last && self.answers_pending == 0
    }

    pub fn shows(&self, terminal: &str) -> bool {
        matches!(&self.purpose, Purpose::Shows(t) if t == terminal)
    }

    /// It is the window called `label` that asks the person things.
    pub fn asks(&self, label: &str) -> bool {
        matches!(&self.purpose, Purpose::Asks(l) if l == label)
    }

    /// The window title now.
    pub fn title(&self) -> Option<String> {
        self.screen.title()
    }

    /// The CLI's status line, if the title is one.
    pub fn status(&self) -> Option<Status> {
        Status::parse(&self.title()?)
    }

    /// Everything it printed that is still on screen or scrolled off: for
    /// commands like `yori ls`.
    pub fn printed(&self) -> String {
        let mut lines = self.screen.scrollback();
        lines.extend(self.screen.rows());
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// Everything it printed, as the program wrote its lines: a line the
    /// window wrapped at its edge reads as one, the space at the wrap
    /// kept (rows read one by one lose it, trimmed at the edge).
    pub fn written(&self) -> anyhow::Result<String> {
        let plain = self.screen.plain(usize::MAX)?;
        Ok(plain.history.into_iter().chain(plain.lines).collect::<Vec<_>>().join("\n"))
    }

    /// Everything it printed as one line: [`Window::written`]'s lines run
    /// together, so words are found wherever the window wrapped them.
    pub fn said(&self) -> anyhow::Result<String> {
        Ok(self.written()?.replace('\n', ""))
    }

    /// `Some(code)` once the CLI said the terminal's program ended.
    pub fn ended(&self) -> Option<Option<u32>> {
        ended(&self.printed())
    }

    fn feed(&mut self, bytes: &[u8], at: Duration) {
        self.screen.feed(bytes);
        self.log.extend_from_slice(bytes);
        for event in self.screen.take_events() {
            if let yori_vt::Event::Title(title) = event {
                self.titles.push((at, title));
            }
        }
    }
}

/// Everything one CLI person's windows have shown.
pub(crate) struct View {
    pub windows: Vec<Window>,
    /// Counts what windows showing a terminal printed, and their exits:
    /// a re-check that waits for this to move never spins on its own
    /// commands (`yori ls`).
    pub changes: u64,
}

impl View {
    /// The latest window that shows `terminal`, running or not.
    pub fn window(&self, terminal: &str) -> Option<&Window> {
        self.windows.iter().rev().find(|w| w.shows(terminal))
    }

    /// The window that shows `terminal` now, if one is running.
    pub fn running(&self, terminal: &str) -> Option<&Window> {
        self.window(terminal).filter(|w| w.running())
    }

    pub(super) fn fed(&mut self, index: usize, bytes: &[u8], at: Duration) {
        let w = &mut self.windows[index];
        w.feed(bytes, at);
        if matches!(w.purpose, Purpose::Shows(_) | Purpose::Asks(_)) {
            self.changes += 1;
        }
    }

    pub(super) fn exited(&mut self, index: usize, how: String) {
        let w = &mut self.windows[index];
        w.exited = Some(how);
        if matches!(w.purpose, Purpose::Shows(_) | Purpose::Asks(_)) {
            self.changes += 1;
        }
    }

    /// Every window that ever showed `terminal`, oldest first.
    pub fn windows_of<'a>(&'a self, terminal: &'a str) -> impl Iterator<Item = &'a Window> {
        self.windows.iter().filter(move |w| w.shows(terminal))
    }
}

/// `[terminal ended]` or `[terminal ended, exit code 2]` in what the CLI
/// printed when the program ended.
fn ended(printed: &str) -> Option<Option<u32>> {
    let line = printed.lines().rev().find(|l| l.starts_with("[terminal ended"))?;
    Some(line.strip_prefix("[terminal ended, exit code ").and_then(|r| r.trim_end_matches(']').parse().ok()))
}

#[cfg(test)]
mod tests;
