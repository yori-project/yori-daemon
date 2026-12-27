//! The sessions file as the daemon keeps it: a terminal written down before
//! it starts, every change persisted one write at a time, sealed for a
//! handover, and loaded on start; and which sessions it says are there, so
//! which have ended.

use crate::file_body::say_replaced;
use crate::grant::{RecordedStarter, Starter};
use crate::log::log;
use crate::start_terminal::shown;
use crate::state::TerminalEntry;
use crate::terminal::Place;
use crate::{Daemon, state, test_hooks};
use anyhow::{Context as _, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

impl Daemon {
    /// Before terminal `place` starts: write the sessions file with it in
    /// (its command, folder and keep flag), so a kept one is on disk before
    /// anything runs. If that fails, its session no longer waits for it and
    /// it is refused with nothing started. Its session keeps the entry for
    /// as long as the [`Written`] returned is held: the start holds it
    /// until it is listed or refused.
    pub(crate) async fn write_down(
        &self,
        place: &Place,
        command: &Option<Vec<String>>,
        cwd: &Option<String>,
        keep: bool,
        started: &StartedAs,
    ) -> Result<Arc<Written>> {
        let entry = TerminalEntry {
            id: place.id,
            number: place.number,
            name: place.name.clone(),
            command: shown(command),
            keep,
            folder: cwd.clone(),
            ended: None,
            pending: true,
            started_by: RecordedStarter::Named(started.by),
            token_hash: None,
            started_name: Some(started.name.clone()),
            parent: started.parent,
            outlive: started.outlive,
            conversation: started.conversation.clone(),
            mic_ready: false,
        };
        let session = place.session;
        let kept = entry.clone();
        let written = Arc::new(Written { daemon: self.me.clone(), id: place.id });
        let alive = Arc::downgrade(&written);
        let patch = move |file: &mut state::SessionsFile| {
            if let Some(s) = file.sessions.iter_mut().find(|s| s.id == session) {
                s.terminals.retain(|e| e.id != entry.id);
                s.terminals.push(entry);
                s.terminals.sort_by_key(|e| e.number);
            }
        };
        // Its session keeps it too, so every later write keeps it pending
        // until its start is listed or refused, or the request is dropped
        // (its [`Written`] goes): not if that happened while this wrote.
        let keep_it = move || {
            if let Some(written) = alive.upgrade()
                && let Some(d) = written.daemon.upgrade()
            {
                d.sessions.lock().unwrap().written_down(session, kept);
            }
            Ok(())
        };
        if let Err(e) = self.persist(patch, keep_it).await {
            self.sessions.lock().unwrap().abandoned(session, place.id);
            // The write may have landed before what failed (its folder's sync).
            self.unwrite(place.id).await;
            return Err(e.context("it wasn't started"));
        }
        Ok(written)
    }

    /// Terminal `id`, written down by [`Daemon::write_down`], wasn't started
    /// and its session no longer waits for it: the sessions file says so
    /// now, not at some later change. If
    /// even that can't be written, the entry left behind is pending, so no
    /// daemon brings it back; it goes with the next write, as its session
    /// keeps it no longer once its start's [`Written`] is dropped.
    pub(crate) async fn unwrite(&self, id: u64) {
        let patch = move |file: &mut state::SessionsFile| {
            for s in &mut file.sessions {
                s.terminals.retain(|e| e.id != id);
            }
        };
        if let Err(e) = self.persist(patch, || Ok(())).await {
            log!(
                self.config.log,
                "yori: a terminal that wasn't started is still in the sessions file (pending: it never comes back): {e:#}"
            );
        }
    }

    /// Write the sessions file with `patch` applied to what it says now,
    /// and only once that is on disk make the same change in memory
    /// (`apply`), under the one write lock, so no other write lands between
    /// the two. If it can't be written, nothing changes and this says why.
    /// Off the async threads.
    pub(crate) async fn persist<T: Send + 'static>(
        &self,
        patch: impl FnOnce(&mut state::SessionsFile) + Send + 'static,
        apply: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        if self.config.home.is_none() {
            return apply();
        }
        let me = self.me.upgrade().context("the daemon is stopping")?;
        tokio::task::spawn_blocking(move || {
            let _writing = me.writes.begin().context("the daemon has stopped writing its state")?;
            let _one = me.state_files.sessions.writing.lock().unwrap();
            me.stops.before_writing();
            me.write_sessions(patch)?;
            me.stops.before_applying();
            let applied = apply();
            if applied.is_err() {
                // Refused after all (the terminal changed meanwhile): the
                // file is written again as memory is, once this lock goes.
                me.save_sessions();
            }
            applied
        })
        .await?
    }

    /// Write the sessions as they are, with `patch` applied; the caller
    /// holds the write lock. Refused once this daemon has handed over, or
    /// when the file is a later release's (or couldn't be moved aside).
    fn write_sessions(&self, patch: impl FnOnce(&mut state::SessionsFile)) -> Result<()> {
        let Some(home) = &self.config.home else { return Ok(()) };
        if self.state_files.sessions.sealed.load(Ordering::SeqCst) {
            bail!("this daemon has handed over to the next one, which keeps the sessions now");
        }
        if self.state_files.sessions.left_alone.load(Ordering::SeqCst) {
            bail!(
                "{} is left as it is (a later release wrote it, or it couldn't be read), so sessions can't change now",
                state::sessions_file(home).display()
            );
        }
        let mut file = state::SessionsFile { sessions: self.sessions.lock().unwrap().records() };
        patch(&mut file);
        // After the patch: one that drops a session with its own last
        // terminal never drops a later release's entries kept whole in it.
        self.hold_later_releases_sessions(&mut file);
        let left_out = file.bound(state::MAX_SESSIONS_WRITTEN)?;
        if left_out > 0 {
            log!(self.config.log, "yori: the sessions file is full: {left_out} terminal(s) aren't kept in it");
        }
        let replaced = state::save_sessions(home, &file, &mut self.state_files.sessions.kept.lock().unwrap())
            .context("the sessions couldn't be written down")?;
        say_replaced(&self.config.log, "the sessions file", &replaced);
        Ok(())
    }

    /// Every session the file read holds a later release's entry in,
    /// which this release keeps whole, written into `file` if this daemon
    /// has no terminal of it: after the others, in the order read, with
    /// its name, and none of this release's terminals.
    fn hold_later_releases_sessions(&self, file: &mut state::SessionsFile) {
        let holding = self.state_files.sessions.kept.lock().unwrap().sessions_holding_kept_whole().clone();
        let read = self.kept_sessions.lock().unwrap();
        let mut held: Vec<_> = holding
            .into_iter()
            .filter(|id| !file.sessions.iter().any(|s| s.id == *id))
            .filter_map(|id| read.get(&id).map(|(rank, name)| (*rank, id, name.clone())))
            .collect();
        held.sort();
        let records = held.into_iter().map(|(_, id, name)| state::SessionRecord { id, name, terminals: Vec::new() });
        file.sessions.extend(records);
    }

    /// A handing-over daemon writes the sessions for the last time: from
    /// now on the next daemon owns the file, and nothing more is written to
    /// it here (a kept terminal's folder, a late request). Only once the
    /// screens are saved, so a handover that fails before this writes on.
    pub(crate) fn seal_sessions(&self) {
        let Some(_writing) = self.writes.begin() else { return };
        let _one = self.state_files.sessions.writing.lock().unwrap();
        if !self.state_files.sessions.left_alone.load(Ordering::SeqCst)
            && let Err(e) = self.write_sessions(|_| {})
        {
            log!(self.config.log, "yori: the sessions couldn't be kept: {e:#}");
        }
        self.state_files.sessions.sealed.store(true, Ordering::SeqCst);
    }

    /// Write the sessions (off the async threads), unless this daemon has
    /// no home or the file is a later release's. Changes that come while a
    /// write is waiting to start need none of their own: it writes the
    /// newest.
    pub(crate) fn save_sessions(&self) {
        if self.config.home.is_none()
            || self.state_files.sessions.left_alone.load(Ordering::SeqCst)
            || !test_hooks::settings::background_writes(&self.config)
        {
            return;
        }
        if self.state_files.sessions.due.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(d) = me.upgrade() {
                d.state_files.sessions.due.store(false, Ordering::SeqCst);
                d.save_sessions_now();
            }
        });
    }

    /// [`Daemon::save_sessions`], now: the newest sessions, one write at a
    /// time. Nothing is written once handed over, to a later release's file,
    /// or once the daemon has stopped writing.
    pub(crate) fn save_sessions_now(&self) {
        if self.config.home.is_none()
            || self.state_files.sessions.left_alone.load(Ordering::SeqCst)
            || self.state_files.sessions.sealed.load(Ordering::SeqCst)
        {
            return;
        }
        let Some(_writing) = self.writes.begin() else { return };
        let _one = self.state_files.sessions.writing.lock().unwrap();
        if self.state_files.sessions.sealed.load(Ordering::SeqCst) {
            return;
        }
        if let Err(e) = self.write_sessions(|_| {}) {
            log!(self.config.log, "yori: the sessions couldn't be kept: {e:#}");
        }
    }

    /// Every session that is there, as far as this daemon can know: those
    /// it holds, and those the sessions file keeps for a later release's
    /// terminals, though it holds none of them. `None` while the sessions
    /// file is a later release's, left alone: which sessions are there
    /// isn't known then, so none is taken for ended by its absence, and
    /// nothing of one (its chat, history, tabs, members or invites) is let
    /// go for it. A damaged file is no such case: the sessions it held,
    /// which no release can read again, ended as this daemon started, but
    /// those whose terminals still run, which came back through their
    /// records.
    pub(crate) fn sessions_there(&self) -> Option<BTreeSet<u64>> {
        if self.state_files.sessions.of_a_later_release.load(Ordering::SeqCst) {
            return None;
        }
        let mut there: BTreeSet<u64> = self.sessions.lock().unwrap().iter().map(|s| s.id).collect();
        there.extend(self.state_files.sessions.kept.lock().unwrap().sessions_holding_kept_whole());
        Some(there)
    }

    /// Session `id` left the list, its last terminal gone. It ended only
    /// if which sessions are there is known and it isn't among them: then
    /// its history says so, its tabs go, and its chat, invites and members'
    /// roles with it ([`Daemon::session_gone`]). One that may still be
    /// there (a later release's terminals kept whole in it, or any while
    /// the sessions file is a later release's) lets go of none of them.
    pub(crate) async fn session_removed(&self, id: u64) {
        if !self.sessions_there().is_some_and(|there| !there.contains(&id)) {
            return;
        }
        self.history.session_ended(id);
        self.sessions.lock().unwrap().forget_waiting_tabs(id);
        self.session_gone(id).await;
    }

    /// On start: the sessions the last daemon kept (`migrated`: those a
    /// format 4 `terminals.state` held, used when there is no
    /// `sessions.state` yet).
    pub(crate) async fn load_sessions(&self, home: &Path, migrated: Vec<state::SessionRecord>) {
        let reading = home.to_path_buf();
        let loaded = tokio::task::spawn_blocking(move || state::load_sessions(&reading)).await;
        let sessions = match loaded.map_err(anyhow::Error::from).and_then(|r| r) {
            Ok(state::Loaded::None) => migrated,
            Ok(state::Loaded::Read { value, kept, .. }) => {
                self.say_not_understood(&state::sessions_file(home), kept.not_understood());
                *self.state_files.sessions.kept.lock().unwrap() = kept;
                if value.sessions.is_empty() { migrated } else { value.sessions }
            }
            Ok(state::Loaded::LeftAlone(file)) => {
                self.state_files.sessions.left_alone.store(true, Ordering::SeqCst);
                self.state_files.sessions.of_a_later_release.store(true, Ordering::SeqCst);
                let why = self.note_left_alone(file);
                log!(
                    self.config.log,
                    "yori: {} is left as it is ({why}), and terminals come back in sessions named after them",
                    state::sessions_file(home).display()
                );
                Vec::new()
            }
            Err(e) => {
                self.set_damaged_sessions_aside(home, &e);
                Vec::new()
            }
        };
        let ids = sessions.iter().flat_map(|s| std::iter::once(s.id).chain(s.terminals.iter().map(|t| t.id)));
        self.sessions.lock().unwrap().reserve(ids.collect::<Vec<_>>());
        let mut kept_terminals = BTreeMap::new();
        let mut kept_sessions = BTreeMap::new();
        for (rank, s) in sessions.into_iter().enumerate() {
            for t in s.terminals {
                kept_terminals.insert(t.id, (s.id, t));
            }
            kept_sessions.insert(s.id, (rank as u64, s.name));
        }
        // A program that ends now (one that ended while no daemon ran, as
        // its holder says) exits after every one the file has.
        if let Some(last) = kept_terminals.values().filter_map(|(_, t)| t.ended.as_ref()).map(|e| e.order).max() {
            self.sessions.lock().unwrap().exits_after(last);
        }
        *self.kept_sessions.lock().unwrap() = kept_sessions;
        *self.kept_terminals.lock().unwrap() = kept_terminals;
    }

    /// The sessions file, damaged (`e` says how), is moved aside, its copy
    /// kept for whoever wants to look; or left as it is, and never
    /// written, if it can't be moved. The sessions it held have ended,
    /// and this start lets go of what they had: only those whose
    /// terminals still run come back, in sessions named after them.
    fn set_damaged_sessions_aside(&self, home: &Path, e: &anyhow::Error) {
        let file = state::sessions_file(home);
        let ended = "the sessions it held have ended, but those whose terminals still run";
        match state::set_aside(&file) {
            Ok(aside) => {
                log!(
                    self.config.log,
                    "yori: {} is damaged ({e:#}); moved it to {}: {ended}",
                    file.display(),
                    aside.display()
                );
                self.note_set_aside(state::sessions_kind(), Some(&aside));
            }
            Err(moving) => {
                self.state_files.sessions.left_alone.store(true, Ordering::SeqCst);
                log!(
                    self.config.log,
                    "yori: {} is damaged ({e:#}) and can't be moved aside ({moving:#}), so it is left as it is and \
                     not written: {ended}",
                    file.display()
                );
                self.note_set_aside(state::sessions_kind(), None);
            }
        }
    }
}

/// Who a terminal is started by, as the sessions file writes it down, and
/// the terminal it is a helper of, if it is one.
pub(crate) struct StartedAs {
    pub(crate) by: Starter,
    /// The name they are known by here.
    pub(crate) name: String,
    pub(crate) parent: Option<u64>,
    pub(crate) outlive: bool,
    /// The agent's conversation its program runs.
    pub(crate) conversation: Option<yori_proto::Conversation>,
}

/// A start's entry, written down before it starts ([`Daemon::write_down`]):
/// its session keeps it, pending, while this is held, and no longer once it
/// is dropped (the start was listed, refused or dropped with its request),
/// whatever the sessions file's writes did meanwhile.
pub(crate) struct Written {
    daemon: Weak<Daemon>,
    id: u64,
}

impl Drop for Written {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.upgrade() {
            d.sessions.lock().unwrap().unwritten(self.id);
        }
    }
}
