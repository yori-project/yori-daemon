//! Its program and its holder: output applied to the screen, the program's
//! foreground and status, how it ended, its holder unreachable, reached
//! again or carried on, ending it, and a move into a private session.

use super::asks::take_asks;
use super::control::{How, driving_who};
use super::event::{Ending, Event, Notice, Told};
use super::people::{Person, Watcher, Who};
use super::watching::presence;
use super::{REACHING_AGAIN, Seat, State, Terminal, unreachable_why};
use crate::link::{InputTaken, Link};
use crate::state::MAX_SAVED_SCREEN;
use anyhow::{Result, bail};
use bytes::Bytes;
use std::collections::BTreeMap;
use std::sync::Arc;
use yori_proto::AskOutcome;
use yori_proto::holder::ToHolder;

impl Terminal {
    /// Its last screen as its own file keeps it once it has exited (a
    /// redraw: the visible screen), if it isn't too big to keep. Its screen
    /// no longer changes, so this is the redraw anyone attaching is sent.
    pub fn last_screen(&self) -> Option<Vec<u8>> {
        let mut state = self.state.lock().unwrap();
        state.redraw().ok().filter(|b| b.len() <= MAX_SAVED_SCREEN).map(|b| b.to_vec())
    }

    /// Its holder's connection broke (or a restart in place failed) and
    /// the daemon reached it again through `link`: watch it there, and from
    /// now on speak to the program through it. A size the screen took
    /// meanwhile reaches its PTY first, the driver's latest; then the keys
    /// held for it, in order ([`Link::input`]: the latch rules apply as
    /// they are sent), then whatever is typed after, all under its lock,
    /// so nothing lands between or is reordered. An error, with nothing
    /// changed, if `link` is gone already.
    pub fn carry_on(self: &Arc<Self>, link: &Arc<Link>) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        link.watch(self.holder_id, self.clone(), state.applied)?;
        let old = std::mem::replace(&mut *self.link.lock().unwrap(), link.clone());
        if std::mem::take(&mut state.size_owed) {
            let (cols, rows) = state.screen.size();
            link.send(ToHolder::Resize { id: self.holder_id, cols, rows });
        }
        let Some(held) = old.take_held(self.holder_id) else { return Ok(()) };
        for (from, bytes) in held.keys {
            let refused = match link.input(self.holder_id, from, &bytes) {
                InputTaken::Sent | InputTaken::StillRefused => continue,
                InputTaken::Refused => Told::InputStopped { address: self.address() },
                InputTaken::RefusedOnce => Told::InputRefusedOnce { address: self.address() },
            };
            let _ = self.events.send(Event::Notice { to: from, notice: Notice::HeldRefused(refused) });
        }
        // Whoever the bound refused meanwhile: their input is taken again.
        self.input_taken_again(&link.taken_again_after_held(self.holder_id, held.told));
        drop(state);
        Ok(())
    }

    /// The keys held for it while its holder was reached again are dropped,
    /// and whoever typed them (or was refused meanwhile) is told `why`.
    /// Under its lock, from the link they were held by.
    fn drop_held(&self, why: impl FnOnce() -> String) {
        let Some(held) = self.link().take_held(self.holder_id) else { return };
        let why = why();
        for to in held.typists() {
            let _ = self.events.send(Event::Notice { to, notice: Notice::HeldDropped(why.clone()) });
        }
    }

    /// Output from the holder, starting at offset `at`. Bytes already
    /// applied are skipped; a gap means output was missed. The screen gets
    /// every byte; members get them without clipboard reads
    /// ([`clipboard`]), filtered here under the lock so a redraw and the
    /// output after it always agree.
    pub fn output(&self, at: u64, bytes: &[u8]) {
        let mut state = self.state.lock().unwrap();
        let end = at.saturating_add(bytes.len() as u64);
        if end <= state.applied {
            return;
        }
        if at > state.applied && state.approximate.is_none() {
            state.approximate = Some("output was missed: its holder no longer had it".into());
            self.publish(&state);
            let _ = self.events.send(Event::Approximate);
        }
        let skip = usize::try_from(state.applied.saturating_sub(at)).unwrap_or(bytes.len()).min(bytes.len());
        let fresh = &bytes[skip..];
        state.screen.feed(fresh);
        state.applied = end;
        if let Some(watch) = &state.ports_watch {
            watch.output();
        }
        state.redraw = None;
        state.histories.clear();
        let told = state.screen.take_events();
        if told.iter().any(|e| matches!(e, yori_vt::Event::Title(_) | yori_vt::Event::Cwd(_))) {
            self.relist(&mut state);
        }
        let reported = Terminal::agent_reports(&mut state, &told);
        // Its words may have changed with no change of its status: the
        // listing looks.
        if !reported.is_empty() || told.iter().any(|e| matches!(e, yori_vt::Event::Status(_))) {
            self.relist(&mut state);
        }
        self.answer_status_query(&mut state, at);
        let sent = state.clipboard.filter(fresh);
        if !sent.is_empty() {
            let _ = self.events.send(Event::Output(Bytes::from(sent)));
        }
        // After the output that carried the reports.
        for status in reported {
            let _ = self.events.send(Event::Agent(status));
        }
    }

    /// The agent's status after each report in `told`, one output's
    /// events, and after its writer is found gone: every change, in order,
    /// since one output can carry several reports (working, then blocked),
    /// and a client sounds on each step.
    fn agent_reports(state: &mut State, told: &[yori_vt::Event]) -> Vec<yori_proto::AgentStatus> {
        let mut reported = Vec::new();
        let now = crate::identity::now();
        let mut foreground = None;
        for event in told {
            let yori_vt::Event::Status(report) = event else { continue };
            // Which program wrote it: what leads the
            // foreground as it is read, once per output.
            let own = report.id.is_empty() && report.state != yori_vt::ReportState::Clear;
            let fg = match own {
                true => *foreground.get_or_insert_with(|| Terminal::foreground(state)),
                false => crate::agent::Foreground::Unknown,
            };
            if state.agent.report(report, now, fg, crate::holder::program::still_runs) {
                reported.push(state.agent.status(true));
            }
        }
        // The program that wrote them may have gone since: the shell's
        // prompt after it is output too. Only whether its process is still
        // there, for each output (a signal of none, no file read); whether
        // it is the same process is read as the next report is, and as its
        // holder says the foreground program changed.
        if state.agent.writer_gone(now, crate::holder::program::still_there) {
            reported.push(state.agent.status(true));
        }
        reported
    }

    /// The only answer a daemon's screen gives: to the status query, as the
    /// program's input, from no member, for output from offset `at`. One
    /// refused (the program isn't reading its input) is dropped.
    fn answer_status_query(&self, state: &mut State, at: u64) {
        let (answer, _) = state.screen.take_replies();
        if !answer.is_empty() && at >= state.answers_from && state.ended.is_none() && !state.unreachable {
            let _ = self.link().input(self.holder_id, 0, &answer);
        }
    }

    /// What leads its foreground now, as the system says.
    fn foreground(state: &State) -> crate::agent::Foreground {
        match state.program_pid {
            Some(pid) => crate::holder::program::foreground(pid),
            None => crate::agent::Foreground::Unknown,
        }
    }

    /// Its program's own status now, if it reports one: what a channel
    /// opening (or catching up) is told first.
    pub(super) fn agent_status(state: &State) -> Option<yori_proto::AgentStatus> {
        state.agent.reports().then(|| state.agent.status(false))
    }

    /// Its holder replays output up to `end` that was written before this
    /// daemon had the terminal: status queries in it go unanswered (see
    /// `State::answers_from`).
    pub fn answers_from(&self, end: u64) {
        let mut state = self.state.lock().unwrap();
        state.answers_from = state.answers_from.max(end);
    }

    /// The records a daemon before this one kept for it (a planned
    /// restart).
    pub fn restore_agent(&self, saved: crate::agent::SavedRecords) {
        let mut state = self.state.lock().unwrap();
        state.agent = crate::agent::Records::restored(saved);
        state.listed_agent = state.agent.info();
    }

    /// The program ended: tell the members.
    pub fn exited(&self, code: Option<u32>) {
        self.ended(Ending::Exited(code));
    }

    /// The holder died without saying how the program ended: tell the members.
    pub fn lost(&self) {
        self.ended(Ending::Lost);
    }

    /// Kept and sent under the lock, so a member redrawn after falling
    /// behind is told by [`Terminal::resync`] if it missed the event.
    /// Nobody drives it from now on: an exited terminal stays listed with
    /// its last screen, which its watchers (and anyone who attaches it)
    /// only watch.
    fn ended(&self, how: Ending) {
        let mut state = self.state.lock().unwrap();
        if state.ended.is_none() {
            let drove = state.drivers();
            let from = driving_who(&state);
            state.ended = Some(how);
            state.driver = None;
            // Ports are told only while its program runs.
            state.ports_watch = None;
            state.ports.clear();
            // Nothing reports for it any more, at once in
            // its listing too.
            state.agent.clear(crate::identity::now());
            state.listed_agent = None;
            // An exited terminal never comes back, so it isn't kept any
            // more; a lost one still is, and comes back.
            if let Ending::Exited(_) = how {
                state.keep = false;
            }
            // Its listing says so before its watchers are told: first that
            // nobody drives it, then how it ended. Every ask ends with it, said
            // before how it ended: nothing is sent on a channel after that.
            let asks = take_asks(&mut state, |_| true);
            state.ended_at = self.publish(&state);
            let _ = self.events.send(Event::Presence(Arc::new(presence(&state))));
            self.moved(&mut state, from, How::Ended);
            self.tell_ended(&state, asks.iter().map(|a| a.by), AskOutcome::Ended);
            self.withdrawn_from(&drove, asks.iter().map(|a| a.by), AskOutcome::Ended);
            // Keys held for it while its holder was being reached again
            // never reach it: dropped, saying so, before how it ended
            // (nothing is sent on a channel after that).
            self.drop_held(|| {
                format!(
                    "{} ended while the daemon was connecting to its holder again; your input wasn't delivered",
                    self.address()
                )
            });
            let _ = self.events.send(how.event());
            self.schedule_asks(&mut state);
        }
    }

    /// `by` (connection `mover`), an Owner of its session, takes it into
    /// private session `session`, called `name`, in one
    /// step under its lock: every watcher who may not see that session
    /// stops watching it (this machine's owners, and a keyed grant that
    /// gives it, stay; so does the mover), and its channel's forwarder
    /// passes nothing more on ([`Event::TakenPrivate`]), so they are never
    /// told who moved it; control of it ends, whoever drove (said to those
    /// who stay only, and recorded nowhere: the owner, 2026-11-13); its
    /// roster is those who stay; then it is in that session, and `listed`
    /// is called, given who stayed (by connection), to tell the events.
    /// Returns the connections that no longer watch it, whose channels the
    /// daemon closes. Nothing of its program is touched.
    pub fn move_to_private(
        &self,
        (session, name): (u64, &str),
        by: &Who,
        mover: u64,
        listed: impl FnOnce(&BTreeMap<u64, Who>),
    ) -> Vec<u64> {
        let mut state = self.state.lock().unwrap();
        let stays = |id: u64, w: &Watcher| {
            id == mover || w.person == Person::Owner || w.keyed.as_ref().is_some_and(|k| k.grant.sees(session))
        };
        let gone: Vec<u64> = state.watchers.iter().filter(|(id, w)| !stays(**id, w)).map(|(id, _)| *id).collect();
        // Those who leave hear nothing from here on, not even control
        // ending, which would say who moved it (the owner, 2026-11-13:
        // silent): their forwarders end at this, before anything else.
        let stay: Arc<std::collections::BTreeSet<u64>> =
            Arc::new(state.watchers.keys().copied().filter(|id| !gone.contains(id)).collect());
        let _ = self.events.send(Event::TakenPrivate { stay });
        if state.driver.is_some() {
            self.release(&mut state, How::TakenPrivate { by: by.clone() });
        }
        for id in &gone {
            state.watchers.remove(id);
            // Told nothing more of their input (lock order: terminal, then link).
            self.link().forget_member(self.holder_id, *id);
            state.looking.remove(id);
            state.nowhere.remove(id);
        }
        // Nobody who leaves asks any more: control ended above, with
        // every ask, if anyone drove; and nobody asks a terminal nobody
        // drives.
        take_asks(&mut state, |a| gone.contains(&a.by));
        let stayed: BTreeMap<u64, Who> = state.watchers.iter().map(|(id, w)| (*id, w.who.clone())).collect();
        state.roster = stayed.clone();
        *self.seat.lock().unwrap() = Seat { session, name: name.to_string() };
        self.announce_locked(&mut state);
        listed(&stayed);
        gone
    }

    /// Its holder still listens but isn't answering: tell the members, and
    /// refuse what can't reach the program now (input, ending it).
    pub fn unreachable(&self) {
        let mut state = self.state.lock().unwrap();
        if !state.unreachable {
            state.unreachable = true;
            self.publish(&state);
            // Under the lock, so a member joining now is told exactly once.
            let _ = self.events.send(Event::Unreachable);
            // Keys held for it while it was being reached can't reach it
            // now: dropped, saying so, as its input is refused from now on.
            self.drop_held(|| format!("{}; your input wasn't delivered", unreachable_why(&self.address())));
        }
    }

    /// Its holder answers again (through the link it was just given).
    pub fn reached(&self) {
        let mut state = self.state.lock().unwrap();
        if std::mem::take(&mut state.unreachable) {
            // A driver's size given while it was unreachable couldn't reach
            // the PTY (or the screen): it does now.
            if let Some((cols, rows)) = state.driver.and_then(|d| state.watchers.get(&d)).map(|m| (m.cols, m.rows)) {
                self.apply_size(&mut state, cols, rows);
            }
            // A fresh presence also clears what clients showed about it.
            self.announce_locked(&mut state);
        }
    }

    /// End the program (its holder hangs it up). Its exit arrives as an event.
    /// Refused, never silently dropped, while the program can't be told:
    /// unreachable, or while the daemon reaches its holder again (its
    /// connection broke, or a restart in place failed), until it has.
    pub fn kill(&self) -> Result<()> {
        if !self.is_running() {
            bail!("{} has already ended; remove it to take it off the list", self.address());
        }
        self.may_be_ended_now()?;
        if !self.link().send_while_connected(ToHolder::Kill { id: self.holder_id }) {
            bail!("{} can't be ended now: {}", self.address(), REACHING_AGAIN);
        }
        Ok(())
    }

    /// Refused while its program can't be told to end ([`Terminal::kill`]).
    pub fn may_be_ended_now(&self) -> Result<()> {
        if self.is_unreachable() {
            bail!("{} can't be ended now: {}", self.address(), unreachable_why(&self.address()));
        }
        if self.link().is_cut() {
            bail!("{} can't be ended now: {}", self.address(), REACHING_AGAIN);
        }
        Ok(())
    }
}
