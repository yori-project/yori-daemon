//! Its listing: the facts it tells the events under its own lock, its
//! session's roster, its title, folder and program, its status, and its
//! whole screen saved for the next daemon.

use super::asks::take_asks;
use super::control::{How, driving_who};
use super::event::{Ending, Event};
use super::people::Who;
use super::watching::presence;
use super::{State, Terminal};
use crate::events::{Events, TerminalFacts};
use crate::state::{SavedImage, SavedScreen};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;
use yori_proto::{AskOutcome, TITLE_EVERY, TerminalInfo, TerminalState, TerminalStatus};

impl Terminal {
    /// What its listing says now, and who watches and drives it.
    fn facts(&self, state: &State) -> TerminalFacts {
        let starter = self.starter.lock().unwrap().clone();
        let (cols, rows) = state.screen.size();
        let listed = match state.ended {
            Some(Ending::Exited(code)) => {
                // As the log keeps it: each subscriber is told its own (`events`).
                let ended_by = state.end_sent.as_ref().map(|e| e.by().shown.clone());
                TerminalState::Exited { code, ended_by }
            }
            Some(Ending::Lost) if state.keep => TerminalState::LostKept,
            Some(Ending::Lost) => TerminalState::Lost,
            None if state.unreachable => TerminalState::Unreachable,
            None => TerminalState::Running,
        };
        let info = TerminalInfo {
            id: self.id,
            number: self.number,
            name: self.name(),
            command: self.command.clone(),
            folder: state.folder.clone(),
            title: state.title.clone(),
            cols,
            rows,
            state: listed,
            approximate: state.approximate.is_some(),
            cap_hit: state.cap_hit,
            keep: state.keep,
            // Only while it runs: an ended program runs nothing.
            program: state.ended.is_none().then(|| state.program.clone()).flatten(),
            started_by: starter.as_ref().map(|s| yori_proto::Person {
                name: s.name.clone(),
                fingerprint: s.fingerprint,
                // Each subscriber's own (`events`).
                you: false,
                this_device: false,
            }),
            agent: state.listed_agent.clone(),
            parent: state.parent,
            conversation: state.running_conversation(),
            // The machine's Owners' alone: each subscriber's as it is sent
            // (`events`), from `TerminalFacts::ports`.
            ports: Vec::new(),
            mic_ready: state.mic_ready,
        };
        TerminalFacts {
            info,
            watching: state.watchers.keys().copied().collect(),
            driving: state.drivers(),
            starter: starter.map(|s| s.person),
            seen: state.seen_told(),
            ports: state.ports.clone(),
        }
    }

    /// Tell the events what it is now, if it is listed. Under its lock,
    /// so they hear of its changes in order. Returns the seq the listing
    /// is at then.
    pub(super) fn publish(&self, state: &State) -> Option<u64> {
        state.log.as_ref().map(|log| log.terminal(self.session(), self.facts(state)))
    }

    /// The seq its listing was at once it said how the program ended, if
    /// it has and it was listed.
    pub fn ended_at(&self) -> Option<u64> {
        self.state.lock().unwrap().ended_at
    }

    /// It is in its session from now on: tell `events` what it is, now
    /// and after every change. (Its session lists it next.)
    pub fn publish_to(&self, events: Arc<Events>, history: Option<Arc<crate::history::History>>) {
        let mut state = self.state.lock().unwrap();
        state.log = Some(events);
        state.history = history;
        self.publish(&state);
    }

    /// It has left its session: tell the events nothing more, nor its
    /// history.
    pub fn unpublish(&self) {
        let mut state = self.state.lock().unwrap();
        state.log = None;
        state.history = None;
    }

    /// Its session's members are now `roster` (someone joined or left the
    /// session, or a member's grant gives them another role there). Each
    /// watcher takes the role the roster gives them, so control is decided
    /// by their role now, not the one they attached with: a driver who may
    /// no longer drive (now a Viewer) stops driving it. Its watchers are
    /// told if that changes what its `Presence` says, and the events if it
    /// changes who drives it, and the watchers that control moved, by
    /// `lowered_by` where an Owner's `MemberRole` did it.
    /// Called under the sessions lock, which is taken before this
    /// terminal's (and this before the events').
    pub fn set_roster(&self, roster: &BTreeMap<u64, Who>, lowered_by: Option<&Who>) {
        let mut state = self.state.lock().unwrap();
        if state.roster == *roster {
            return;
        }
        let before = presence(&state);
        let drove = state.drivers();
        let from = driving_who(&state);
        self.apply_roster_roles(&mut state, roster);
        self.sync_lead(&mut state);
        // An asker who may no longer drive asks no more; nobody driving
        // now, nobody is left to ask.
        let ended = if state.driver.is_some() {
            self.drop_asks_of_those_who_may_not_drive(&mut state)
        } else {
            take_asks(&mut state, |_| true).iter().map(|a| a.by).collect()
        };
        let after = presence(&state);
        if before != after {
            let _ = self.events.send(Event::Presence(Arc::new(after)));
        }
        if state.driver.is_none() && from.is_some() {
            // Named only if that Owner's device is in the session, as its
            // presence names it to every watcher; else "an owner", no
            // device a member wasn't shown.
            let by = lowered_by.and_then(|by| {
                let here = |w: &&Who| w.role.is_owner() && w.fingerprint == by.fingerprint;
                state.roster.values().find(here).cloned()
            });
            self.moved(&mut state, from, How::Lowered { by, owner: lowered_by.is_some() });
        }
        self.tell_ended(&state, ended.iter().copied(), AskOutcome::Ended);
        self.withdrawn_from(&drove, ended, AskOutcome::Ended);
        self.schedule_asks(&mut state);
    }

    fn apply_roster_roles(&self, state: &mut State, roster: &BTreeMap<u64, Who>) {
        state.roster = roster.clone();
        for (id, watcher) in state.watchers.iter_mut() {
            if let Some(who) = roster.get(id) {
                watcher.who = who.clone();
            }
        }
        if let Some(d) = state.driver
            && state.watchers.get(&d).is_some_and(|w| !w.who.role.can_drive())
        {
            state.driver = None;
            self.publish(state);
        }
        if state.mic_holder.is_some_and(|h| !state.drives(h)) {
            self.revoke_mic_locked(state, yori_proto::mic::MicStopReason::RoleChanged);
        }
    }

    /// It was started in `folder`: its folder until the program reports one
    /// or its holder reads one ([`Terminal::set_folder_read`]).
    pub fn started_in(&self, folder: Option<String>) {
        let mut state = self.state.lock().unwrap();
        if state.folder.is_none() {
            state.folder.clone_from(&folder);
        }
        state.started_in = folder;
        self.publish(&state);
    }

    /// Its holder says a process in it failed to start at its cap.
    pub fn hit_cap(&self) {
        let mut state = self.state.lock().unwrap();
        if !state.cap_hit {
            state.cap_hit = true;
            self.publish(&state);
        }
    }

    /// Its holder says its foreground program is now `program`: the
    /// listing says so, if that changes it.
    pub fn set_program(&self, program: Option<yori_proto::Program>) {
        let mut state = self.state.lock().unwrap();
        if state.program != program {
            state.program = program;
            if state.ended.is_none() {
                self.publish(&state);
            }
            // The one that wrote its records may be what left.
            if state.agent.writer_gone(crate::identity::now(), crate::holder::program::still_runs) {
                let _ = self.events.send(Event::Agent(state.agent.status(true)));
                self.relist(&mut state);
            }
        }
    }

    /// Its holder says its foreground process is now in `folder` (none: it
    /// can't be told): the listing says so as it says a folder the program
    /// reported (at most once per [`TITLE_EVERY`]), unless the program has
    /// reported one (OSC 7), which wins.
    pub fn set_folder_read(&self, folder: Option<String>) {
        let mut state = self.state.lock().unwrap();
        if state.folder_read != folder {
            state.folder_read = folder;
            self.relist(&mut state);
        }
    }

    /// The program set its title, reported its folder or changed its own
    /// status record: the listing says so now, or (if one of
    /// them changed it less than [`TITLE_EVERY`] ago) once that has passed,
    /// saying whatever is latest then. So a program changing them in a
    /// loop changes the listing ten times a second at most, and its timer
    /// runs only while a change waits.
    pub(super) fn relist(&self, state: &mut State) {
        if state.title_due {
            return;
        }
        let now = Instant::now();
        let due = state.titled_at.map(|at| at + TITLE_EVERY).filter(|due| *due > now);
        let (Some(due), Ok(runtime)) = (due, tokio::runtime::Handle::try_current()) else {
            return self.show_title(state, now);
        };
        state.title_due = true;
        let me = self.me.clone();
        state.title_timer = Some(crate::TaskGuard::on(&runtime, async move {
            tokio::time::sleep_until(tokio::time::Instant::from_std(due)).await;
            if let Some(t) = me.upgrade() {
                let mut state = t.state.lock().unwrap();
                state.title_due = false;
                t.show_title(&mut state, Instant::now());
            }
        }));
    }

    /// The listing takes the screen's title and folder, and the program's
    /// own status record, if they changed: the folder the program reported
    /// (OSC 7), else the one its holder read, else the one it was started
    /// in.
    fn show_title(&self, state: &mut State, now: Instant) {
        let title = state.screen.title();
        let folder = state.screen.cwd().or_else(|| state.folder_read.clone()).or_else(|| state.started_in.clone());
        let agent = state.agent.info();
        if title == state.title && folder == state.folder && agent == state.listed_agent {
            return;
        }
        let moved = folder != state.folder;
        (state.title, state.folder, state.titled_at) = (title, folder, Some(now));
        state.listed_agent = agent;
        self.publish(state);
        // A kept terminal comes back in its last known folder: kept.
        if moved && state.keep {
            let saver = self.saver.lock().unwrap().clone();
            if let Some(save) = saver {
                save();
            }
        }
    }

    /// What `Status` says about it.
    pub fn status(&self) -> TerminalStatus {
        let state = self.state.lock().unwrap();
        TerminalStatus {
            name: self.address(),
            holder: self.link().build().into(),
            approximate: state.approximate.clone(),
            unreachable: state.unreachable,
        }
    }

    /// The whole screen and the output position it reflects, for the next
    /// daemon (a planned restart): libghostty-vt's snapshot, scrollback
    /// included. If a
    /// snapshot can't be taken (the screen was lost after a library
    /// failure), a redraw: the visible screen only. Takes a while for a big
    /// scrollback: call it off the async threads.
    pub fn saved(&self) -> SavedScreen {
        let state = self.state.lock().unwrap();
        let (cols, rows) = state.screen.size();
        let link = self.link();
        let screen = match state.screen.snapshot() {
            Ok(bytes) => SavedImage::Snapshot {
                format: yori_vt::snapshot_format(&bytes).unwrap_or(0),
                ghostty: yori_vt::GHOSTTY_COMMIT.into(),
                bytes,
            },
            Err(_) => SavedImage::Redraw(state.screen.redraw()),
        };
        SavedScreen {
            holder: link.build().into(),
            instance: link.hello.instance,
            terminal: self.holder_id,
            name: self.address(),
            cols,
            rows,
            offset: state.applied,
            screen,
            approximate: state.approximate.clone(),
            command: self.command.clone(),
            socket: link.socket_name(),
            agent: state.agent.saved(),
        }
    }
}
