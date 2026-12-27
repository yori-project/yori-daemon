//! Terminals ending: a program exited, a terminal lost with its holder or
//! released by it, removed from its session, and what was kept of it (its
//! put folder, its last screen) let go.

use crate::link::Link;
use crate::log::log;
use crate::state::TerminalEntry;
use crate::terminal::{Ending, FirstScreen, Terminal, new_screen};
use crate::{Daemon, files, session, state};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use yori_proto as proto;

impl Daemon {
    /// The holder on `path`, which wasn't answering, died or answered (with
    /// none, one turned out to be no holder this daemon can speak to): the
    /// terminals held that no holder may have any more are lost. Those
    /// their record names that holder for, and those no record names once
    /// no holder that may answer is left ([`Daemon::may_have_unrecorded`]).
    /// One not kept, or still pending, is gone; a kept one is listed
    /// `lost (kept)`, as one lost while the daemon runs,
    /// and comes back when the daemon next starts.
    pub(crate) fn release_held(&self, path: Option<&Path>, why: &str) {
        let name = path.map(|p| p.file_name().map(PathBuf::from));
        let others = self.may_have_unrecorded();
        let sockets: BTreeMap<u64, Option<PathBuf>> = self
            .records
            .lock()
            .unwrap()
            .values()
            .filter_map(|r| r.session.as_ref().map(|s| (s.id, r.socket.clone())))
            .collect();
        let no_one_has = |e: &TerminalEntry| match sockets.get(&e.id) {
            Some(socket) => name.as_ref() == Some(socket),
            None => !others,
        };
        let lost_kept: Vec<session::Kept> = self
            .sessions
            .lock()
            .unwrap()
            .held()
            .into_iter()
            .filter(|(_, _, _, e)| e.keep && !e.pending && no_one_has(e))
            .map(|(session, session_name, rank, e)| session::Kept {
                session,
                session_name,
                rank,
                id: e.id,
                number: e.number,
                name: e.name,
            })
            .collect();
        let mut gone = Vec::new();
        for k in &lost_kept {
            if let Some(address) =
                self.list_lost_kept(k, "its holder was never reached after the daemon started, so no screen was kept")
            {
                log!(
                    self.config.log,
                    "yori: kept terminal {address} was lost ({why}): it comes back when the daemon next starts"
                );
                gone.push(address);
            }
        }
        let released = self.sessions.lock().unwrap().release_held(|e| (!e.keep || e.pending) && no_one_has(e));
        for address in &released {
            log!(self.config.log, "yori: terminal {address} was lost: {why}");
        }
        gone.extend(released);
        if !gone.is_empty() {
            self.lost.lock().unwrap().extend(gone);
            self.save_sessions();
        }
    }

    /// Whether a holder that isn't answering may yet have a terminal no
    /// record names: one that is slow, stopped or busy, not one that
    /// answered as no holder this daemon can speak to (another protocol
    /// generation, or a hang-up with no hello).
    pub(crate) fn may_have_unrecorded(&self) -> bool {
        self.holders.unanswered.lock().unwrap().values().any(|u| !u.never)
    }

    /// The kept terminal `k` its session held is lost (no holder that may
    /// have it is left, or it couldn't come back): listed `lost (kept)`
    /// with a blank screen, `blank` saying why, as one lost while the
    /// daemon runs. Returns its address.
    pub(crate) fn list_lost_kept(&self, k: &session::Kept, blank: &str) -> Option<String> {
        let screen = new_screen(80, 24).ok()?;
        let (place, entry) = self.sessions.lock().unwrap().begin_adopted(Some(k), "");
        let Some(entry) = entry else {
            self.sessions.lock().unwrap().abandoned(place.session, place.id);
            return None;
        };
        let last = FirstScreen { screen, applied: 0, approximate: Some(blank.to_string()) };
        let t = Terminal::lost_kept_at(place, entry.started_by, entry.command, last);
        t.show_starter(self.starter_shown(entry.started_by, entry.started_name));
        t.started_in(entry.folder);
        self.saves(&t);
        let address = t.address();
        // Its holder never answered this daemon: lost.
        let lost = proto::Happened::TerminalLost { terminal: t.id(), address: t.address() };
        self.sessions.lock().unwrap().started(t.clone());
        self.history.record(t.session(), &t.session_name(), lost);
        Some(address)
    }

    /// The terminal was lost: it leaves the list (a kept one is held by
    /// its session, and comes back when the daemon next starts).
    pub(crate) fn lose(&self, s: &Arc<Terminal>) {
        s.lost();
        self.unregister_mic(s.id());
        let lost = proto::Happened::TerminalLost { terminal: s.id(), address: s.address() };
        self.history.record(s.session(), &s.session_name(), lost);
        // Its helpers end with it.
        self.end_helpers_of(s);
        self.sessions.lock().unwrap().lost(s);
        self.forget_put_folder(s.id());
        self.save_sessions();
        self.lost.lock().unwrap().push(s.address());
    }

    /// The program in terminal `id` of `link` ended.
    /// Its holder has already ended everything the program started.
    pub(crate) fn terminal_exited(&self, link: &Arc<Link>, id: u64, code: Option<u32>) {
        // Handed over (its last write for the next daemon is done): the
        // terminal is the next daemon's. Its record isn't dropped and its
        // holder isn't told to forget it, so the holder keeps how it ended,
        // and the next daemon lists it exited as one that ended while no
        // daemon ran.
        if self.state_files.sessions.sealed.load(Ordering::SeqCst) {
            log!(self.config.log, "yori: a terminal ended as this daemon handed over: the next daemon lists it");
            return;
        }
        let terminal = link.terminal(id);
        if let Some(t) = &terminal {
            self.program_exited(t, code);
        }
        self.stops.before_removing();
        self.unrecord(link.hello.instance, id);
        if link.forget(id) {
            // Its last terminal: the holder exits now, and once no holder
            // of its build is left, the build's copy goes.
            self.holders.links.lock().unwrap().retain(|l| !Arc::ptr_eq(l, link));
            self.prune_builds();
        }
        // Last, so its session has it as exited only once all that is done.
        if let Some(t) = terminal {
            self.exited_terminal(&t);
        }
    }

    /// `t`'s program exited with `code`: its session's history says so
    /// while it is still listed as running, so nothing that takes it off
    /// the list once it shows exited (a `Remove`) comes before its end is
    /// recorded; then it shows exited.
    pub(crate) fn program_exited(&self, t: &Arc<Terminal>, code: Option<u32>) {
        if self.is_listed(t) {
            let by = t.ended_by().map(|b| b.shown);
            let ended = proto::Happened::TerminalEnded { terminal: t.id(), address: t.address(), code, by };
            self.history.record(t.session(), &t.session_name(), ended);
        }
        t.exited(code);
        self.unregister_mic(t.id());
    }

    fn unregister_mic(&self, terminal_id: u64) {
        let mic = self.mic.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                mic.unregister_terminal(terminal_id).await;
            });
        }
    }

    /// The terminal's program exited and its holder let it go: it stays
    /// listed, exited, with its last screen, until it is removed; a session
    /// with too many exited terminals lets go of those that exited first.
    pub(crate) fn exited_terminal(&self, t: &Arc<Terminal>) {
        t.relink(Link::ended());
        // Its helpers end with it.
        self.end_helpers_of(t);
        let gone = self.sessions.lock().unwrap().exited(t);
        for g in &gone {
            self.removed_by_daemon(g);
            self.forget_put_folder(g.id());
        }
        let Some(home) = self.config.home.clone() else { return };
        // Its last screen in a file of its own, written once; then the sessions
        // file, which names it.
        let (me, log, t) = (self.me.clone(), self.config.log.clone(), t.clone());
        tokio::task::spawn_blocking(move || {
            let Some(d) = me.upgrade() else { return };
            let Some(_writing) = d.writes.begin() else { return };
            {
                // Under the sessions file's lock, and only while it is still
                // listed: a `Remove` (made in memory under this lock) that
                // came first leaves no screen behind, and a start's pruning
                // (under it too) sees this one listed.
                let _one = d.state_files.sessions.writing.lock().unwrap();
                if d.is_listed(&t) {
                    match t.last_screen() {
                        Some(redraw) => {
                            if let Err(e) = state::save_screen(&home, t.id(), &redraw) {
                                log!(log, "yori: the last screen of {} couldn't be kept: {e:#}", t.address());
                            }
                        }
                        None => {
                            log!(log, "yori: the last screen of {} is too big to keep across a restart", t.address())
                        }
                    }
                }
            }
            d.save_sessions_now();
            for g in &gone {
                state::remove_screen(&home, g.id());
            }
            d.stops.last_screen_settled();
        });
    }

    /// Record `what` in session `session`'s history, by the
    /// name it has: only for a session the daemon has, since a removed
    /// one's history takes nothing more and one it never had starts none.
    pub(crate) fn record_in(&self, session: u64, what: proto::Happened) {
        let name = self.sessions.lock().unwrap().get(session).map(|s| s.name().to_string());
        if let Some(name) = name {
            self.history.record(session, &name, what);
        }
    }

    /// Exited terminal `t` left its session's list, the oldest of too many
    /// exited ones there: its history says so.
    pub(crate) fn removed_by_daemon(&self, t: &Arc<Terminal>) {
        let removed = proto::Happened::TerminalRemoved { terminal: t.id(), address: t.address(), by: None };
        self.history.record(t.session(), &t.session_name(), removed);
    }

    /// The terminal leaves its session (and the list); a session left with
    /// no terminals is removed.
    pub(crate) fn remove_terminal(&self, t: &Arc<Terminal>) {
        self.sessions.lock().unwrap().remove(t);
        self.save_sessions();
        if matches!(t.ending(), Some(Ending::Exited(_))) {
            self.forget_screen(t.id());
        }
        self.forget_put_folder(t.id());
    }

    /// Terminal `id` left the list (removed, the first of too many exited
    /// ones to go, or lost): its put folder goes with it,
    /// off the async threads. An exited terminal still listed keeps it.
    pub(crate) fn forget_put_folder(&self, id: u64) {
        let base = self.config.places.put.clone();
        tokio::task::spawn_blocking(move || files::remove_put_folder(&base, id));
    }

    /// An exec of `link` ended: a holder left with nothing to run (no
    /// terminal, no exec) exits, as after its last terminal.
    pub(crate) fn exec_ended(&self, link: &Arc<Link>) {
        if link.retire_if_idle() {
            self.holders.links.lock().unwrap().retain(|l| !Arc::ptr_eq(l, link));
            self.prune_builds();
        }
    }

    /// Exited terminal `id` was removed: its saved screen goes too (off the
    /// async threads, after the sessions file no longer names it). One left
    /// behind by a daemon that stopped first goes when the next starts.
    /// `t` is in its session's list.
    fn is_listed(&self, t: &Arc<Terminal>) -> bool {
        self.sessions.lock().unwrap().terminals().iter().any(|l| Arc::ptr_eq(l, t))
    }

    pub(crate) fn forget_screen(&self, id: u64) {
        let Some(home) = self.config.home.clone() else { return };
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(d) = me.upgrade() {
                d.save_sessions_now();
            }
            state::remove_screen(&home, id);
        });
    }
}
