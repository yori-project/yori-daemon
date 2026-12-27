//! Taking over a running holder's terminals: each restored from its saved
//! screen, placed where the sessions file kept it, and saved again when
//! what it keeps changes.

use crate::grant::RecordedStarter;
use crate::link::Link;
use crate::log::log;
use crate::ports::Taken;
use crate::state::{SavedScreen, TerminalEntry};
use crate::terminal::{FirstScreen, InHolder, Place, Terminal, new_screen};
use crate::{Daemon, agent, session, state, terminal, test_hooks};
use anyhow::{Context as _, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tokio::io::AsyncRead;
use yori_proto::EndedTerminal;
use yori_proto::holder::Held;
use yori_vt::{MAX_COLS, MAX_ROWS};

impl Daemon {
    /// Take over a running holder's terminals.
    pub(crate) async fn adopt<R: AsyncRead + Unpin + Send + 'static>(
        &self,
        link: Arc<Link>,
        held: Vec<Held>,
        rd: yori_proto::holder::Reader<R>,
        saved: &mut BTreeMap<(u64, u64), SavedScreen>,
    ) {
        let held = running_first(held);
        let tokens = self.programs_tokens(&link, &held).await;
        let ids: Vec<u64> = held.iter().map(|h| h.id).collect();
        let jobs: Vec<(Held, Option<SavedScreen>)> =
            held.into_iter().map(|h| (saved.remove(&(link.hello.instance, h.id)), h)).map(|(s, h)| (h, s)).collect();
        // Decoding snapshots takes a while: off the async threads.
        let restoring =
            tokio::task::spawn_blocking(move || jobs.into_iter().map(|(h, s)| (restore(&h, s), h)).collect::<Vec<_>>());
        match restoring.await {
            Ok(restored) => {
                for (screen, h) in restored {
                    let program_token = tokens.get(&h.id).map(String::as_str);
                    self.adopt_one(&link, h, screen, program_token);
                }
            }
            Err(e) => {
                log!(self.config.log, "yori: the screens of holder {} couldn't be restored: {e}", link.hello.pid);
                // None of them is shown: their programs run on at once.
                for id in ids {
                    link.wont_watch(id);
                }
            }
        }
        // Only now, with its terminals' sessions in place: if the holder
        // hangs up at once, they are reached again rather than missed.
        link.start(rd, self.me.clone());
        let current = link.build() == self.config.build.build;
        if link.terminal_count() > 0 || (current && link.is_open()) {
            self.holders.links.lock().unwrap().push(link);
        } else if link.is_open() {
            // An older version's holder with nothing left to drain.
            link.retire();
        }
    }

    /// Take over one terminal of a running holder, with its restored screen
    /// ([`restore`]), and start its output. One whose program ended while no
    /// daemon was there is reported as ended, with its code. `program_token`:
    /// the token its program carries, read from it, if it has no record and
    /// its holder says none ([`Daemon::programs_tokens`]).
    pub(crate) fn adopt_one(&self, link: &Arc<Link>, h: Held, restored: Option<Restored>, program_token: Option<&str>) {
        if self.left_to_a_later_release(link.hello.instance, h.id, &h.name) {
            return;
        }
        let restored = restored.filter(|_| !test_hooks::settings::no_screens(&self.config));
        if let Some(code) = h.exited
            && self.ended_unshown(link, &h, code, restored.is_some())
        {
            return;
        }
        let Some((screen, from, approximate, agent)) = restored else {
            // Not even a blank screen could be made: leave the program
            // running in its holder (never end it for this), released at
            // once rather than held back for a watch that never comes, and say
            // so.
            log!(
                self.config.log,
                "yori: terminal {} can't be shown (no screen could be made for it); it keeps running",
                h.name
            );
            link.wont_watch(h.id);
            return;
        };
        let (place, kept) = self.adopted_place(link.hello.instance, h.id, &h.name);
        let nudge = approximate.is_some() && h.exited.is_none();
        // Who started it (nobody named, from builds before M4).
        let starter = self.adopted_starter(link, &h, kept.as_ref(), program_token);
        let t = Terminal::new(
            place,
            starter,
            h.command.clone(),
            InHolder { link: link.clone(), id: h.id },
            FirstScreen { screen, applied: from, approximate },
        );
        t.restore_agent(agent);
        self.restore_kept(&t, (link.hello.instance, h.id), kept.as_ref(), starter);
        let pending = kept.as_ref().is_some_and(|e| e.pending);
        self.record_adopted_start(&t, pending, link.started_folder(h.id));
        t.answers_from(h.end);
        self.as_kept(&t, kept);
        if h.exited.is_some() {
            t.exits_soon();
        }
        self.sessions.lock().unwrap().started(t.clone());
        if link.watch(h.id, t.clone(), from).is_err() {
            self.remove_terminal(&t);
            self.lost.lock().unwrap().push(t.address());
            return;
        }
        self.watch_ports_of(&t, (link.hello.instance, h.id), Taken::Running { program: h.pid });
        // A terminal of a build from before sessions has a session now: kept.
        self.rerecord(std::slice::from_ref(&t));
        if nudge {
            self.nudge(&t);
        }
    }

    /// Adopted terminal `h` of `link`'s holder ended (with `code`) while no
    /// daemon was running: said, and kept to tell. Whether that is all
    /// there is to it: without a screen to show it on (`shown`), it is
    /// forgotten at once; with one, it is shown as it ended, then listed
    /// as exited until removed (its holder sends its last output, then
    /// the exit).
    fn ended_unshown(&self, link: &Link, h: &Held, code: Option<u32>, shown: bool) -> bool {
        let said = code.map_or_else(|| "with no exit code".to_string(), |c| format!("with exit code {c}"));
        // Its address as its record has it, else as its holder knew it.
        let recorded = self.records.lock().unwrap().get(&(link.hello.instance, h.id)).map(|r| r.name.clone());
        let name = recorded.unwrap_or_else(|| h.name.clone());
        log!(self.config.log, "yori: terminal {name} ended while no daemon was running, {said}");
        self.ended.lock().unwrap().push(EndedTerminal { name, code });
        if shown {
            return false;
        }
        self.unrecord(link.hello.instance, h.id);
        link.forget(h.id);
        true
    }

    /// What is kept of terminal `t`, taken over as `key` (its holder's
    /// instance, and its id there), put back: its token's hash, its parent,
    /// who started it (`starter`, as the sessions entry `kept` names
    /// them), its program, the turns of its agent seen, and its
    /// conversation.
    pub(crate) fn restore_kept(
        &self,
        t: &Terminal,
        key: (u64, u64),
        kept: Option<&TerminalEntry>,
        starter: RecordedStarter,
    ) {
        let (instance, id) = key;
        t.set_token_hash(self.adopted_token_hash(key, kept));
        if let Some(e) = kept {
            t.set_parent(e.parent, e.outlive);
            t.set_mic_ready(e.mic_ready);
        }
        t.show_starter(self.starter_shown(starter, kept.and_then(|e| e.started_name.clone())));
        self.knows_program_of(t, instance, id);
        self.restore_seen_of(t, instance, id);
        self.restore_ending_of(t, instance, id);
        self.restore_conversation_of(t, instance, id, kept);
    }

    /// Whether terminal `id` of holder `instance` is one whose entry in the
    /// sessions file this release keeps whole without understanding it (a
    /// later release's): never adopted, so that entry's id is never taken,
    /// and left running in its holder, untouched, for a release that
    /// understands it. Said in the log.
    pub(crate) fn left_to_a_later_release(&self, instance: u64, id: u64, name: &str) -> bool {
        let entry = self.records.lock().unwrap().get(&(instance, id)).and_then(|r| r.session.as_ref().map(|s| s.id));
        let Some(entry) = entry else { return false };
        if !self.state_files.sessions.kept.lock().unwrap().terminals_kept_whole().contains(&entry) {
            return false;
        }
        log!(
            self.config.log,
            "yori: terminal {name} is a later release's, which this one doesn't understand: it is left running in \
             its holder, untouched"
        );
        true
    }

    /// Where terminal `id` of holder `instance` goes when adopted: back in
    /// the session its record names (as `sessions.state` kept it; a session
    /// missing there is named after the terminal's recorded address), with
    /// its own id, number and name. With no record (the daemon stopped
    /// before it landed, or `terminals.state` was lost), where the sessions
    /// file has it, found by `name`, its holder's name for it
    /// ([`Daemon::written_down_at`]). Otherwise (one from before sessions,
    /// or one the sessions file doesn't have) a session of its own named
    /// after `name`. With it, what the sessions file kept of it (its keep
    /// flag and folder), if it did.
    pub(crate) fn adopted_place(&self, instance: u64, id: u64, name: &str) -> (Place, Option<TerminalEntry>) {
        let record = self.records.lock().unwrap().get(&(instance, id)).cloned();
        let kept = match record {
            Some(r) => r.session.map(|s| {
                let (rank, session_name) = self
                    .kept_sessions
                    .lock()
                    .unwrap()
                    .get(&s.session)
                    .cloned()
                    .unwrap_or_else(|| (u64::MAX, r.name.split('/').next().unwrap_or_default().to_string()));
                session::Kept { session: s.session, session_name, rank, id: s.id, number: s.number, name: s.name }
            }),
            None => self.written_down_at(name),
        };
        let (place, held) = self.sessions.lock().unwrap().begin_adopted(kept.as_ref(), name);
        let entry = kept.and_then(|k| self.kept_terminals.lock().unwrap().remove(&k.id)).map(|(_, e)| e);
        (place, entry.or(held))
    }

    /// The terminal the sessions file has at `address` (`session/terminal`,
    /// by name or number: what its holder was told when it started), for
    /// one its holder has that no record names: among those this daemon
    /// read from the file and those a session holds for a holder that
    /// wasn't answering. Only a running one (pending too: its holder having
    /// it shows it started) that no record claims, and only if exactly one
    /// is there. The address is the one the file has, which is the
    /// holder's unless the terminal came back renamed or renumbered (its
    /// session's name, or its number, taken meanwhile); such a one isn't
    /// found this way.
    fn written_down_at(&self, address: &str) -> Option<session::Kept> {
        let (session_name, which) = address.split_once('/')?;
        let claimed: BTreeSet<u64> =
            self.records.lock().unwrap().values().filter_map(|r| r.session.as_ref().map(|s| s.id)).collect();
        let at = |e: &TerminalEntry| {
            e.ended.is_none()
                && !claimed.contains(&e.id)
                && e.name.as_deref().map_or_else(|| e.number.to_string() == which, |n| n == which)
        };
        let kept = |id: u64, session: u64, session_name: String, rank: u64, e: &TerminalEntry| session::Kept {
            session,
            session_name,
            rank,
            id,
            number: e.number,
            name: e.name.clone(),
        };
        let mut found: Vec<session::Kept> = {
            let sessions = self.kept_sessions.lock().unwrap();
            let terminals = self.kept_terminals.lock().unwrap();
            terminals
                .values()
                .filter(|(session, e)| at(e) && sessions.get(session).is_some_and(|(_, name)| name == session_name))
                .filter_map(|(session, e)| {
                    let (rank, name) = sessions.get(session).cloned()?;
                    Some(kept(e.id, *session, name, rank, e))
                })
                .collect()
        };
        let held = self.sessions.lock().unwrap().held();
        let named = |session: u64, now: &str| {
            now == session_name
                || self.kept_sessions.lock().unwrap().get(&session).is_some_and(|(_, was)| was == session_name)
        };
        found.extend(
            held.into_iter()
                .filter(|(session, now, _, e)| at(e) && named(*session, now))
                .map(|(session, now, rank, e)| kept(e.id, session, now, rank, &e)),
        );
        match found.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// An adopted terminal takes what the sessions file kept of it: its
    /// keep flag, and its last known folder until its program reports one.
    /// From now on the daemon writes the file again when that changes.
    pub(crate) fn as_kept(&self, t: &Arc<Terminal>, kept: Option<TerminalEntry>) {
        if let Some(e) = kept {
            t.started_in(e.folder);
            let _ = t.set_keep(e.keep);
        }
        self.saves(t);
    }

    /// `t` has the daemon write the sessions file again when what it keeps
    /// of it changes on its own (a kept terminal's folder).
    pub(crate) fn saves(&self, t: &Arc<Terminal>) {
        let me = self.me.clone();
        t.set_saver(Arc::new(move || {
            if let Some(d) = me.upgrade() {
                d.save_sessions();
            }
        }));
        let me_mic = self.me.clone();
        t.set_mic_revoked(Arc::new(move |terminal_id| {
            if let Some(d) = me_mic.upgrade() {
                d.mic.on_terminal_mic_revoked(terminal_id);
            }
        }));
    }
}

/// A terminal's screen when a daemon adopts it: the saved screen and the
/// position it reflects if the holder still has every byte after it
/// (exact), otherwise rebuilt from all the output the holder kept
/// (approximate, and why). Returns the screen, where to replay from, and
/// why it is approximate; `None` only if no screen can be made at all.
pub(crate) fn restore(h: &Held, saved: Option<SavedScreen>) -> Option<Restored> {
    let (cols, rows) = (h.cols.clamp(1, MAX_COLS), h.rows.clamp(1, MAX_ROWS));
    let why = match saved {
        None => "rebuilt from the output its holder kept: the daemon stopped without saving its screen".to_string(),
        Some(s) if !(h.start..=h.end).contains(&s.offset) => {
            "rebuilt from the output its holder kept: more was written during the restart than a holder keeps"
                .to_string()
        }
        Some(s) => match restore_image(s.screen, s.cols, s.rows).and_then(|mut screen| {
            if screen.size() != (cols, rows) {
                screen.resize(cols, rows)?;
            }
            Ok(screen)
        }) {
            Ok(screen) => return Some((screen, s.offset, s.approximate, s.agent)),
            Err(e) => format!("rebuilt from the output its holder kept: {e:#}"),
        },
    };
    let screen = new_screen(cols, rows).or_else(|_| new_screen(80, 24)).ok()?;
    // Rebuilt from its holder's output, which says again what it reports.
    Some((screen, h.start, Some(why), agent::SavedRecords::default()))
}

/// A restored screen, the output offset to replay from, why it is
/// approximate, if it is, and its program's status records.
type Restored = (terminal::Screen, u64, Option<String>, agent::SavedRecords);

/// The screen a saved image stands for. A snapshot is decoded only if this
/// build writes the same snapshot format; one from another Ghostty build is
/// tried (the decoder checks every record) and refused if it doesn't decode.
pub(crate) fn restore_image(image: state::SavedImage, cols: u16, rows: u16) -> Result<terminal::Screen> {
    match image {
        state::SavedImage::Snapshot { format, ghostty, bytes } => {
            let ours = snapshot_format_written();
            if Some(format) != ours {
                bail!("the saved screen is in snapshot format {format}, and this build reads {ours:?}");
            }
            yori_vt::Screen::from_snapshot(&bytes).with_context(|| {
                if ghostty == yori_vt::GHOSTTY_COMMIT {
                    "the saved screen couldn't be read (damaged)".to_string()
                } else {
                    format!("the saved screen couldn't be read (written by Ghostty {ghostty})")
                }
            })
        }
        state::SavedImage::Redraw(redraw) => {
            let mut screen = new_screen(cols, rows)?;
            screen.feed(&redraw);
            Ok(screen)
        }
    }
}

/// The snapshot format version this build writes.
fn snapshot_format_written() -> Option<u16> {
    static FORMAT: std::sync::OnceLock<Option<u16>> = std::sync::OnceLock::new();
    *FORMAT.get_or_init(|| {
        let probe = yori_vt::Screen::new(1, 1).ok()?;
        yori_vt::snapshot_format(&probe.snapshot().ok()?)
    })
}

/// A holder's terminals with the running ones first, in its order
/// otherwise: one with no record that is found by its address
/// ([`Daemon::written_down_at`]) is the running one, not one at the same
/// address that ended while no daemon ran.
pub(crate) fn running_first(mut held: Vec<Held>) -> Vec<Held> {
    held.sort_by_key(|h| h.exited.is_some());
    held
}
