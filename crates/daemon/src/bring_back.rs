//! On start, once every holder has been tried: the exited terminals the
//! sessions file kept listed again, and approximate screens nudged to
//! redraw.

use crate::log::log;
use crate::state::TerminalEntry;
use crate::terminal::{Exited, FirstScreen, Terminal, new_screen};
use crate::{Daemon, holder, session, state, test_hooks};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_proto::holder::ToHolder;
use yori_vt::{MAX_COLS, MAX_ROWS};

/// The holders not answering yet as terminals are brought back: their
/// addresses, and whether one of them may have terminals with no record
/// ([`Daemon::may_have_unrecorded`]).
struct Waiting {
    holders: BTreeSet<PathBuf>,
    unrecorded: bool,
}

impl Daemon {
    /// On start, once every holder has been tried: the exited terminals
    /// the sessions file kept are listed again with their last screens, and
    /// each kept terminal whose program is gone without ending by itself (no
    /// holder had it: a reboot, or its holder died) comes back as a resumed
    /// chat or login shell with its id, number and name. Its old
    /// command is never run again. One that may be in a holder that listens but
    /// isn't answering yet, kept or not, is held by its session meanwhile. Any
    /// other is gone.
    pub(crate) async fn bring_back(&self) {
        let left = std::mem::take(&mut *self.kept_terminals.lock().unwrap());
        let holders = self.holders.unanswered.lock().unwrap().keys().cloned().collect();
        let waiting = Waiting { holders, unrecorded: self.may_have_unrecorded() };
        let home = self.config.home.clone().unwrap_or_default();
        for (session, entry) in left.into_values() {
            self.bring_back_one(session, entry, &waiting, &home).await;
        }
        self.trim_exited();
        test_hooks::settings::before_pruning(&self.config);
        self.prune_unlisted_screens(home).await;
        self.save_sessions();
    }

    /// [`Daemon::bring_back`] for terminal `entry` the sessions file kept
    /// in `session`, while `waiting` for holders to answer.
    async fn bring_back_one(&self, session: u64, entry: TerminalEntry, waiting: &Waiting, home: &Path) {
        let Some((rank, session_name)) = self.kept_sessions.lock().unwrap().get(&session).cloned() else {
            return;
        };
        let kept =
            session::Kept { session, session_name, rank, id: entry.id, number: entry.number, name: entry.name.clone() };
        if let Some(ended) = entry.ended.clone() {
            let (reading, id) = (home.to_path_buf(), entry.id);
            let saved = tokio::task::spawn_blocking(move || state::load_screen(&reading, id)).await.ok().flatten();
            self.list_exited(&kept, entry, ended, saved);
            return;
        }
        let record = self
            .records
            .lock()
            .unwrap()
            .values()
            .find(|r| r.session.as_ref().is_some_and(|s| s.id == entry.id))
            .map(|r| r.socket.clone());
        let waits = |socket: &Option<PathBuf>| {
            socket.as_ref().is_some_and(|s| waiting.holders.contains(&holder::dir(home).join(s)))
        };
        // One that may be in a holder that isn't answering yet (its
        // record names that holder, or it has no record while one that
        // may yet answer isn't: [`Daemon::may_have_unrecorded`]) is held
        // by its session, in the sessions file too, so a crash meanwhile
        // keeps it: it comes back as itself when that holder answers
        // (one with no record found by its address,
        // [`Daemon::written_down_at`]). Once no holder may have it, one
        // that isn't kept, or is still pending, goes, and a kept one is
        // listed `lost (kept)` ([`Daemon::release_held`]).
        if record.as_ref().map_or(waiting.unrecorded, waits) {
            self.sessions.lock().unwrap().hold(&kept, entry);
            return;
        }
        // A start written down that was refused, or never finished
        // (the daemon stopped meanwhile), isn't a kept terminal.
        if !entry.keep || entry.pending {
            return;
        }
        if !self.resume_kept_chat(&kept, &entry, home).await {
            self.come_back(kept, entry).await;
        }
    }

    /// At most 32 exited terminals a session, whatever came back.
    fn trim_exited(&self) {
        let mut sessions = self.sessions.lock().unwrap();
        for gone in sessions.trim_all() {
            self.removed_by_daemon(&gone);
            self.forget_put_folder(gone.id());
        }
    }

    /// Only the listed ones' screens are kept, unless the sessions file
    /// couldn't be read: a later release's (left alone, its screens with
    /// it) or a damaged one set aside name screens this one can't know.
    async fn prune_unlisted_screens(&self, home: PathBuf) {
        if self.sessions_there().is_some()
            && !self.sessions_set_aside()
            && let Some(me) = self.me.upgrade()
        {
            // Which are listed is decided under the sessions file's lock, as
            // the screens are written: one that exited meanwhile keeps its.
            let _ = tokio::task::spawn_blocking(move || {
                let Some(_writing) = me.writes.begin() else { return };
                let _one = me.state_files.sessions.writing.lock().unwrap();
                let mut listed: BTreeSet<u64> = me
                    .sessions
                    .lock()
                    .unwrap()
                    .terminals()
                    .iter()
                    .filter(|t| t.ending().is_some())
                    .map(|t| t.id())
                    .collect();
                // A later release's entries this one keeps whole may be of
                // exited terminals: their screens are that release's.
                listed.extend(me.state_files.sessions.kept.lock().unwrap().terminals_kept_whole());
                state::prune_screens(&home, &listed);
            })
            .await;
        }
    }

    /// Kept terminal `entry`, whose program is gone without ending by
    /// itself, comes back at `kept` as a fresh login shell in its last
    /// known folder. If it can't, it is listed `lost (kept)`, its entry
    /// kept in the sessions file as it was, and tried again when the daemon
    /// next starts.
    async fn come_back(&self, kept: session::Kept, entry: TerminalEntry) {
        let (place, _) = self.sessions.lock().unwrap().begin_adopted(Some(&kept), "");
        let address = place.address();
        let starter = (entry.started_by, entry.started_name.clone());
        let folder = entry.folder.clone();
        let Err(e) = self.spawn_terminal(place, starter, None, None, folder.clone(), 80, 24, true).await else {
            let folder = folder.as_deref().unwrap_or("its home");
            log!(self.config.log, "yori: kept terminal {address} came back as a fresh shell in {folder}");
            return;
        };
        log!(
            self.config.log,
            "yori: kept terminal {address} couldn't come back ({e:#}): it is listed lost (kept), and tried again \
             when the daemon next starts"
        );
        self.sessions.lock().unwrap().hold(&kept, entry);
        self.list_lost_kept(&kept, "it couldn't come back as a fresh shell when the daemon started");
    }

    /// An exited terminal the sessions file kept, listed again at `kept`
    /// with its last screen (blank if that wasn't kept).
    fn list_exited(
        &self,
        kept: &session::Kept,
        entry: TerminalEntry,
        ended: state::ExitedEntry,
        saved: Option<Vec<u8>>,
    ) {
        let (cols, rows) = (ended.cols.clamp(1, MAX_COLS), ended.rows.clamp(1, MAX_ROWS));
        let Ok(mut screen) = new_screen(cols, rows) else { return };
        let approximate = match &saved {
            Some(redraw) => {
                screen.feed(redraw);
                ended.approximate.then(|| "its screen was approximate when it exited".to_string())
            }
            None => Some("its last screen wasn't kept across the restart (too big, or its file is gone)".to_string()),
        };
        let (place, _) = self.sessions.lock().unwrap().begin_adopted(Some(kept), "");
        let last = FirstScreen { screen, applied: 0, approximate };
        let exited = Exited { code: ended.code, order: ended.order };
        let t = Terminal::exited_at(place, entry.started_by, entry.command, last, exited);
        t.set_parent(entry.parent, entry.outlive);
        t.show_starter(self.starter_shown(entry.started_by, entry.started_name));
        if let Some(by) = ended.ended_by.and_then(|ender| self.ended_by_of(ender)) {
            t.restore_ended_by(by);
        }
        t.started_in(entry.folder);
        let mut sessions = self.sessions.lock().unwrap();
        sessions.exits_after(ended.order);
        sessions.started(t);
    }

    /// An approximate screen was just restored: resize the terminal one
    /// row smaller and back (after [`holder::NUDGE_PAUSE`]), so a
    /// full-screen program redraws itself and the screen is usually exact
    /// again. It ends at the terminal's size then (its driver's, if one
    /// came meanwhile). Skipped for a terminal one row high. The screen
    /// stays marked approximate: the daemon can't know the redraw made it
    /// exact. The holder does it all itself (`Nudge`), so it is finished
    /// even if this daemon crashes or hands over meanwhile; one of legacy
    /// before revision 2 is sent both resizes.
    pub(crate) fn nudge(&self, terminal: &Arc<Terminal>) {
        let (cols, rows) = terminal.size();
        if rows <= 1 {
            return;
        }
        let (link, id) = (terminal.link(), terminal.holder_id());
        if link.speaks.has(2) {
            link.send(ToHolder::Nudge { id });
            return;
        }
        link.send(ToHolder::Resize { id, cols, rows: rows - 1 });
        let terminal = terminal.clone();
        tokio::spawn(async move {
            tokio::time::sleep(holder::NUDGE_PAUSE).await;
            let (cols, rows) = terminal.size();
            terminal.link().send(ToHolder::Resize { id, cols, rows });
        });
    }
}
