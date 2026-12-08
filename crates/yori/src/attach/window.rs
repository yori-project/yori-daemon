//! Everything of one attached `yori attach` window, and what it does
//! with what the attachment, the person and their machine say.

use super::keys::{Action, Seeing, act, chords, focus_reports, type_in};
use super::shown::Shown;
use super::status::Status;
use super::{FOCUS_REPORTS_OFF, FOCUS_REPORTS_ON, MAX_BATCH, RECONNECT_WAIT, RawTerminal};
use anyhow::Result;
use std::io::Write;
use yori_client::{Attachment, Client, Event, MachineState, MachineStates, Size};

/// Everything of one attached `yori attach` window.
pub(super) struct Window {
    pub(super) client: Client,
    pub(super) attachment: Attachment,
    /// How its machine is doing: another machine that isn't
    /// answering is said in the title.
    pub(super) state: MachineStates,
    pub(super) status: Status,
    pub(super) shown: Shown,
    /// The terminal's size, as its attachment last said.
    pub(super) size: (u16, u16),
    /// A redraw has been shown since attaching.
    pub(super) redrawn: bool,
    /// Bytes of redraws and output shown since their credit was granted
    /// back.
    pub(super) fed: usize,
    /// While this machine's daemon is away, when it is given up on.
    pub(super) gives_up: Option<tokio::time::Instant>,
    /// Its machine isn't answering, as the title says.
    pub(super) quiet: bool,
    /// `^] d`: closed as the daemon counts a detach before it exits.
    pub(super) detaching: bool,
    pub(super) term: RawTerminal,
    pub(super) out: std::io::Stdout,
    /// Ctrl-] was pressed: the next key is yori's.
    pub(super) prefixed: bool,
    /// What it has seen of the terminal's agent.
    pub(super) seeing: Seeing,
}

impl Window {
    pub(super) fn show_status(&mut self) -> Result<()> {
        self.status.show(&mut self.out, &self.shown)
    }

    /// What the dials said, if anything, shown as the title's note
    /// unless another is up ([`Status::dials_said`]).
    pub(super) fn noted(&mut self, said: Option<String>) -> Result<()> {
        let Some(said) = said else { return Ok(()) };
        if !self.status.dials_said(said) {
            return Ok(());
        }
        self.show_status()
    }

    /// Fit the window to the terminal as it is now (D26: only the lead's
    /// window is the terminal's size; another window of the person who
    /// drives fits it, as a watcher does).
    fn refit(&mut self) -> Result<()> {
        let leads = self.status.presence.leads();
        self.shown.refit(&mut self.out, &mut self.term.look, self.size, crate::term_size(), leads)
    }

    /// What the attachment said (`None`: nothing more comes). `Some` says
    /// goodbye.
    fn event(&mut self, event: Option<Event>) -> Result<Option<String>> {
        let Some(event) = event else { return Ok(Some("[detached]".into())) };
        let reconnecting = self.status.reconnecting;
        let mut changed = self.status.hear(&event);
        if let Some(farewell) = goodbye(&event, reconnecting) {
            return Ok(Some(farewell));
        }
        match &event {
            Event::Size { cols, rows } => {
                self.size = (*cols, *rows);
                // Attached again, a redraw at this size comes next: nothing
                // of the old screen is drawn meanwhile.
                if self.redrawn && !self.status.reconnecting {
                    self.refit()?;
                }
            }
            Event::Lead(_) if self.redrawn => self.refit()?,
            Event::Redraw(bytes) => {
                self.fed += bytes.len();
                self.shown.redraw(&mut self.out, &mut self.term.look, self.size, bytes)?;
                self.redrawn = true;
                self.gives_up = None;
                // Preparing the window turned the program's modes off: the
                // window's focus reports back on.
                self.out.write_all(FOCUS_REPORTS_ON)?;
            }
            Event::Output(bytes) => {
                self.fed += bytes.len();
                // The program set the window title: ours goes back on top,
                // with the program's in it.
                changed |= self.shown.output(&mut self.out, &mut self.term.look, bytes)?;
                // The program turned focus reports off: the window's own
                // stay on (it takes those the program didn't ask for).
                if bytes.windows(FOCUS_REPORTS_OFF.len()).any(|w| w == FOCUS_REPORTS_OFF) {
                    self.out.write_all(FOCUS_REPORTS_ON)?;
                }
            }
            // Its agent's turns: one ended while the window
            // has the focus is seen.
            Event::Agent(status) => {
                self.seeing.turns = status.state.map(|_| status.turn);
                self.tell_seen();
            }
            // Never asked for: counted as fed all the same.
            Event::History(bytes) => self.fed += bytes.len(),
            Event::ControlRequested(_) => self.out.write_all(b"\x07")?,
            // This machine's daemon is restarting: given up on if no daemon
            // comes back within 30 s (another machine is dialed until it
            // answers, refuses this one, or the person detaches).
            Event::Reconnecting if self.status.machine.is_none() => {
                self.gives_up = Some(tokio::time::Instant::now() + RECONNECT_WAIT);
            }
            _ => {}
        }
        if changed {
            self.show_status()?;
        }
        Ok(None)
    }

    /// What the attachment said, and, while the window is cropped, all
    /// else of it that is ready, drawn once for everything rather than once
    /// per event; then the daemon may send as much more as was shown.
    /// `Some` says goodbye.
    pub(super) fn events(&mut self, first: Option<Event>) -> Result<Option<String>> {
        let mut farewell = self.event(first)?;
        let mut taken = 1;
        while farewell.is_none() && self.shown.must_draw() && taken < MAX_BATCH {
            match self.attachment.try_next() {
                Some(event) => farewell = self.event(Some(event))?,
                None => break,
            }
            taken += 1;
        }
        self.shown.draw_now(&mut self.out)?;
        // Shown: the daemon may send that much more.
        self.attachment.fed(std::mem::take(&mut self.fed));
        Ok(farewell)
    }

    /// The listing changed: its terminal's agent state for this person, as the
    /// client crate words it for every client, from what the daemon keeps of
    /// what they have seen. The title shows it.
    pub(super) fn listed(&mut self, sessions: &[yori_client::Session]) -> Result<()> {
        let id = self.attachment.terminal();
        let terminal = sessions.iter().flat_map(|s| &s.terminals).find(|t| t.id == *id);
        let agent = terminal.filter(|t| t.agent.is_some()).and_then(yori_client::agents::State::of_terminal);
        if agent != self.status.agent {
            self.status.agent = agent;
            self.show_status()?;
        }
        Ok(())
    }

    /// How its machine is doing: another that isn't answering is said in
    /// the title (keys typed now may arrive late, up to a bound), and
    /// again once it is heard.
    pub(super) fn hear(&mut self, state: MachineState) -> Result<()> {
        let Some(machine) = self.status.machine.clone() else { return Ok(()) };
        match state {
            MachineState::NotAnswering if !self.quiet => {
                self.quiet = true;
                self.status.note = Some(format!("{machine} isn't answering: keys typed now may arrive late"));
                self.show_status()
            }
            MachineState::Online { .. } if self.quiet => {
                self.quiet = false;
                self.status.note = None;
                self.show_status()
            }
            _ => Ok(()),
        }
    }

    /// Tell the daemon what this window's person has seen of its agent, if
    /// that is more than it was told.
    fn tell_seen(&mut self) {
        if let Some(turn) = self.seeing.next_seen() {
            let _ = self.attachment.seen(turn);
        }
    }

    /// The person's terminal gained (`true`) or lost the focus: seen from
    /// now, or not; and the program told, if it asked and its person
    /// drives.
    fn focus(&mut self, gained: bool) {
        self.seeing.focused = gained;
        self.tell_seen();
        let report = self.shown.focus_report(gained);
        if let Some(report) = report.filter(|_| self.status.presence.is_driving()) {
            let _ = self.attachment.input(report);
        }
    }

    /// The person's keys. `Some` says goodbye.
    pub(super) async fn keys(&mut self, bytes: Vec<u8>) -> Option<String> {
        let (bytes, reports) = focus_reports(&bytes);
        for gained in reports {
            self.focus(gained);
        }
        if bytes.is_empty() {
            return None;
        }
        let (pass, actions) = chords(&bytes, &mut self.prefixed);
        let machine = self.status.machine.clone().unwrap_or_else(|| "the machine".into());
        // Typed for a connection that ended: never sent on the next, but `^] d`
        // still detaches.
        if self.status.reconnecting {
            if actions.contains(&Action::Detach) {
                self.detaching = true;
                return Some("[detached]".into());
            }
            if self.status.machine.is_some() {
                self.status.note = Some(format!("not connected to {machine}: keys not sent (^] d detaches)"));
                let _ = self.show_status();
            }
            return None;
        }
        let mut note = None;
        if !pass.is_empty() {
            if self.status.takes_typing() {
                // Its person drives, or nobody does and this window may: its
                // first key takes it, and is sent (D26).
                note = type_in(&self.attachment, pass, &machine).await;
            } else {
                note = Some(self.status.keys_go_nowhere());
            }
        }
        for action in actions {
            if action == Action::Detach {
                self.detaching = true;
                return Some("[detached]".into());
            }
            if let Some(said) = act(&self.status, &self.attachment, action) {
                note = Some(said);
            }
        }
        if note.is_some() {
            self.status.note = note;
            let _ = self.show_status();
        }
        None
    }

    /// The person resized their window.
    pub(super) fn window_changed(&mut self) -> Result<()> {
        let (cols, rows) = crate::term_size();
        let _ = self.attachment.resize(Size::new(cols, rows));
        // A driver's terminal follows them: the attachment says when. A
        // watcher's doesn't, so whether it fits changes now.
        if !self.status.presence.leads() {
            let size = self.shown.size();
            self.shown.refit(&mut self.out, &mut self.term.look, size, (cols, rows), false)?;
            self.show_status()?;
        }
        Ok(())
    }
}

/// What the window says as it goes, for an event that ends it
/// (`reconnecting`: its connection had ended, and it wasn't attached
/// again yet).
fn goodbye(event: &Event, reconnecting: bool) -> Option<String> {
    match event {
        Event::Exited(Some(code)) if *code != 0 => Some(format!("[terminal ended, exit code {code}]")),
        Event::Exited(_) => Some("[terminal ended]".into()),
        // Not there to attach again: its daemon no longer knows it.
        Event::Lost if reconnecting => Some("[terminal ended]".into()),
        Event::Lost => Some("[terminal lost: its holder stopped]".into()),
        Event::Detached(None) => Some("[detached]".into()),
        Event::Detached(Some(why)) => Some(format!("[detached: {why}]")),
        // Refused as it attached again: nothing more comes.
        Event::Error(why) if reconnecting => Some(format!("[couldn't attach again: {why}]")),
        _ => None,
    }
}
