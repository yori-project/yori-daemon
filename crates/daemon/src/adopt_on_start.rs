//! On start: every holder in the home adopted with its terminals restored,
//! and the screens of terminals whose holder isn't answering kept until it
//! does.

use crate::adopt::restore_image;
use crate::file_body::say_replaced;
use crate::grant::RecordedStarter;
use crate::link::{Handshake, Introduced, Link, Spoken, Unspoken};
use crate::log::log;
use crate::ports::Taken;
use crate::reaching::FIRST_RETRY;
use crate::state::SavedScreen;
use crate::terminal::{self, FirstScreen, InHolder, Terminal, new_screen};
use crate::{Daemon, holder, state};
use anyhow::{Context as _, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use yori_proto::HolderInfo;
use yori_proto::holder::Hello;

/// What became of a holder found on start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    Adopted,
    /// Nothing listens: it is gone, and so are its programs.
    Gone,
    /// It listens but doesn't answer: tried again once all are seen.
    NotAnswering,
}

impl Daemon {
    /// On start: adopt every holder in `home/holders/` and restore its
    /// terminals' screens.
    pub(crate) async fn adopt_all(&self, home: &Path) -> Result<()> {
        self.load_records(home).await;
        let (had_file, mut saved) = self.load_saved_screens(home).await?;
        // Those that listen but don't answer: tried again once all are seen.
        let mut waiting = Vec::new();
        // The running terminals of the holders that answered.
        let mut holding: BTreeSet<(u64, u64)> = BTreeSet::new();
        for path in holder_sockets(&holder::dir(home))? {
            if self.adopt_at(&path, &mut saved, &mut holding).await == Found::NotAnswering {
                waiting.push(path);
            }
        }
        let kept = self.kept_for_unanswered(home, saved);
        self.keep_unreachable(kept).await;
        if had_file {
            self.write_unreachable_screens(&[]).await;
        }
        self.bring_back().await;
        self.reconcile_records(home, &holding);
        self.prune_kept_chats(home).await;
        self.state_written_at_start().await;
        self.prune_builds();
        self.log_adopted();
        for path in waiting {
            self.start_reaching(path, FIRST_RETRY, true);
        }
        Ok(())
    }

    /// Adopt the holder listening at `path`, its terminals' screens taken
    /// from `saved` and its running terminals added to `holding`. One that
    /// listens but doesn't answer is said to.
    async fn adopt_at(
        &self,
        path: &Path,
        saved: &mut BTreeMap<(u64, u64), SavedScreen>,
        holding: &mut BTreeSet<(u64, u64)>,
    ) -> Found {
        let stream = match tokio::net::UnixStream::connect(path).await {
            Ok(s) => s,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound) => {
                // Nobody listens: its holder is gone (and so are its programs).
                holder::remove_dead(path);
                return Found::Gone;
            }
            Err(e) => {
                self.not_answering(path, None, format!("it can't be reached: {e}"), false);
                return Found::NotAnswering;
            }
        };
        match self.connect_holder(path, stream).await {
            Handshake::Unspoken(Unspoken { introduced, why, never }) => {
                self.not_answering(path, introduced, why, never);
                Found::NotAnswering
            }
            Handshake::Spoken(Spoken { link, held, rd }) => {
                link.delay_watches(self.config.watch_delay);
                // Its running terminals, shown or not: their records stay.
                let running = held.iter().filter(|h| h.exited.is_none());
                holding.extend(running.map(|h| (link.hello.instance, h.id)));
                self.adopt(link, held, rd, saved).await;
                Found::Adopted
            }
        }
    }

    /// Of the screens `saved` that no holder took: one whose holder in
    /// `home` listens but isn't answering is kept, with that holder's
    /// socket, and its terminal listed as unreachable until the holder
    /// answers; one whose holder is gone is a lost terminal.
    fn kept_for_unanswered(
        &self,
        home: &Path,
        saved: BTreeMap<(u64, u64), SavedScreen>,
    ) -> Vec<(PathBuf, SavedScreen)> {
        let mut kept = Vec::new();
        for s in saved.into_values() {
            let path = s.socket.as_ref().map(|name| holder::dir(home).join(name));
            let waiting = path.filter(|p| {
                self.holders
                    .unanswered
                    .lock()
                    .unwrap()
                    .get(p)
                    .is_some_and(|u| u.instance.is_none_or(|i| i == s.instance))
            });
            match waiting {
                Some(path) => kept.push((path, s)),
                None => {
                    log!(self.config.log, "yori: terminal {} was lost: its holder is gone", s.name);
                    self.lost.lock().unwrap().push(s.name);
                }
            }
        }
        kept
    }

    fn log_adopted(&self) {
        let (sessions, terminals) = {
            let s = self.sessions.lock().unwrap();
            (s.iter().count(), s.terminals().len())
        };
        let holders = self.holders.links.lock().unwrap().len();
        if terminals > 0 || holders > 0 {
            log!(
                self.config.log,
                "yori: adopted {holders} holder(s) with {terminals} terminal(s) in {sessions} session(s)"
            );
        }
    }

    /// On start: the screens the last daemon saved, by holder instance and
    /// terminal, and whether it left a file of them.
    async fn load_saved_screens(&self, home: &Path) -> Result<(bool, BTreeMap<(u64, u64), SavedScreen>)> {
        let reading = home.to_path_buf();
        let loaded = tokio::task::spawn_blocking(move || state::load_restart(&reading)).await?;
        let r = match loaded {
            Ok(state::Loaded::None) => return Ok((false, BTreeMap::new())),
            Ok(state::Loaded::Read { value, kept, .. }) => {
                self.say_not_understood(&state::restart_file(home), kept.not_understood());
                *self.state_files.restart.kept.lock().unwrap() = kept;
                value
            }
            Ok(state::Loaded::LeftAlone(file)) => {
                self.state_files.restart.left_alone.store(true, Ordering::SeqCst);
                let why = self.note_left_alone(file);
                let path = state::restart_file(home);
                let rebuilt = "screens are rebuilt from the holders' output";
                log!(self.config.log, "yori: {} is left as it is ({why}), and {rebuilt}", path.display());
                return Ok((false, BTreeMap::new()));
            }
            Err(e) => {
                log!(self.config.log, "yori: the saved screens can't be read, so screens are rebuilt: {e:#}");
                return Ok((false, BTreeMap::new()));
            }
        };
        // A planned restart: the same epoch, and seqs after the last
        // daemon's. (After a crash the file carries none.)
        if let Some(c) = r.events {
            self.events.carry_on(c.epoch, c.seq);
        }
        self.reopen_forwards(r.forwards);
        Ok((true, r.screens.into_iter().map(|s| ((s.instance, s.terminal), s)).collect()))
    }

    /// On start, once the terminals are back: the terminals' records and
    /// the sessions written, before the daemon answers anyone, so a file
    /// read in a legacy format is in its file major from then on.
    async fn state_written_at_start(&self) {
        // Each write says in the log why it failed, and the daemon carries
        // on: what it couldn't write is written with the next change.
        let _ = self.records_written().await;
        let Some(me) = self.me.upgrade() else { return };
        let _ = tokio::task::spawn_blocking(move || me.save_sessions_now()).await;
    }

    /// On start: the holder on `path` listens but isn't answering (`introduced`:
    /// what it said, if anything; `never`: it answered as no holder this
    /// daemon can speak to). It is left running and tried again.
    fn not_answering(&self, path: &Path, introduced: Option<Introduced>, why: String, never: bool) {
        log!(self.config.log, "yori: the holder {} isn't answering ({why}); trying it again", path.display());
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let info = HolderInfo {
            build: introduced.as_ref().map_or_else(|| "?".into(), |h| h.hello.build.clone()),
            version: introduced.as_ref().map_or_else(|| "?".into(), |h| h.hello.release.clone()),
            generation: introduced.as_ref().map_or(0, |h| h.generation),
            revision: introduced.as_ref().map_or(0, |h| h.revision),
            pid: introduced.as_ref().map(|h| h.hello.pid).or_else(|| stem.parse().ok()),
            terminals: 0,
            current: false,
            problem: Some(why),
        };
        let instance = introduced.map(|h| h.hello.instance);
        self.holders
            .unanswered
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), Unanswered { info, terminals: Vec::new(), instance, never });
    }

    /// On start: terminals for saved screens whose holder (on the path given
    /// with each) isn't answering. They are unreachable until it does, and
    /// then carry on from the saved screen, exactly.
    async fn keep_unreachable(&self, kept: Vec<(PathBuf, SavedScreen)>) {
        // Decoding snapshots takes a while: off the async threads.
        let restored = tokio::task::spawn_blocking(move || {
            kept.into_iter()
                .map(|(path, s)| {
                    let image = restore_image(s.screen.clone(), s.cols, s.rows);
                    (path, s, image)
                })
                .collect::<Vec<_>>()
        })
        .await;
        let restored = match restored {
            Ok(r) => r,
            Err(e) => {
                log!(self.config.log, "yori: the saved screens of unreachable terminals couldn't be restored: {e}");
                return;
            }
        };
        let mut links: BTreeMap<PathBuf, Arc<Link>> = BTreeMap::new();
        for (path, s, image) in restored {
            if self.left_to_a_later_release(s.instance, s.terminal, &s.name) {
                continue;
            }
            // Its status records go with the screen they were saved with.
            let agent = if image.is_ok() { s.agent.clone() } else { Default::default() };
            let Some((screen, from, approximate)) = self.unreachable_screen(&s, image) else { continue };
            let link = links.entry(path.clone()).or_insert_with(|| unanswered_link(&path, &s));
            let (place, kept) = self.adopted_place(s.instance, s.terminal, &s.name);
            // Until its holder answers, as the sessions file says, or nobody
            // known with no entry; then its holder's word on its token
            // checks it ([`Daemon::adopted_starter`]).
            let starter = kept.as_ref().map_or(RecordedStarter::Unknown, |e| e.started_by);
            let t = Terminal::new(
                place,
                starter,
                s.command,
                InHolder { link: link.clone(), id: s.terminal },
                FirstScreen { screen, applied: from, approximate },
            );
            t.restore_agent(agent);
            self.restore_kept(&t, (s.instance, s.terminal), kept.as_ref(), starter);
            self.as_kept(&t, kept);
            t.unreachable();
            log!(
                self.config.log,
                "yori: terminal {} is unreachable: its holder isn't answering; its saved screen is kept",
                t.address()
            );
            self.sessions.lock().unwrap().started(t.clone());
            self.watch_ports_of(&t, (s.instance, s.terminal), Taken::Unreachable);
            self.rerecord(std::slice::from_ref(&t));
            self.waits_for_its_holder(&path, t, (s.instance, &s.holder));
        }
    }

    /// Unreachable terminal `t` waits for its holder on `path` to answer,
    /// which then says what it is: the holder its saved screen names (its
    /// instance, and its build).
    fn waits_for_its_holder(&self, path: &Path, t: Arc<Terminal>, (instance, build): (u64, &str)) {
        if let Some(u) = self.holders.unanswered.lock().unwrap().get_mut(path) {
            u.terminals.push(t);
            u.instance = Some(instance);
            if u.info.build == "?" {
                u.info.build = build.to_string();
            }
        }
    }

    /// The screen an unreachable terminal shows, from its saved screen `s`
    /// restored as `image`: with the output offset it reflects, and why it
    /// is approximate, if it is. One that couldn't be restored is rebuilt
    /// from all the output its holder kept, once it answers. `None`: no
    /// screen could be made, said in the log.
    fn unreachable_screen(
        &self,
        s: &SavedScreen,
        image: Result<terminal::Screen>,
    ) -> Option<(terminal::Screen, u64, Option<String>)> {
        let e = match image {
            Ok(screen) => return Some((screen, s.offset, s.approximate.clone())),
            Err(e) => e,
        };
        let Ok(screen) = new_screen(s.cols, s.rows) else {
            log!(self.config.log, "yori: terminal {} can't be shown (no screen could be made for it)", s.name);
            return None;
        };
        Some((screen, 0, Some(format!("rebuilt from the output its holder kept: {e:#}"))))
    }

    /// Keep the screens of the unreachable terminals in `restart.state`, for
    /// whichever daemon reaches their holders (this one later, or the next
    /// after a crash), leaving out `reached` (whose holder just answered);
    /// with none, the file is done with and removed. Never while handing
    /// over (that writes every screen), never over a file left alone. Only
    /// this write carries what the file read had that this release doesn't
    /// understand: its screens are the ones read.
    pub(crate) async fn write_unreachable_screens(&self, reached: &[Arc<Terminal>]) {
        let Some(home) = self.config.home.clone() else { return };
        if self.handover.under_way.load(Ordering::SeqCst) || self.state_files.restart.left_alone.load(Ordering::SeqCst)
        {
            return;
        }
        let all = self.sessions.lock().unwrap().terminals();
        let unreachable: Vec<Arc<Terminal>> =
            all.into_iter().filter(|t| t.is_unreachable() && !reached.iter().any(|r| Arc::ptr_eq(r, t))).collect();
        let saved_by = state::SavedBy::from(&self.config.build);
        let Some(me) = self.me.upgrade() else { return };
        let written = tokio::task::spawn_blocking(move || {
            let Some(_writing) = me.writes.begin() else { return Ok(()) };
            if unreachable.is_empty() {
                state::consumed_restart(&home);
                // Gone with the file: the next one is a new file.
                *me.state_files.restart.kept.lock().unwrap() = state::RestartKept::default();
                return Ok(());
            }
            let screens = unreachable.iter().map(|s| s.saved()).collect();
            // Not the events: a daemon that starts after this one crashed
            // starts a new epoch.
            me.save_restart(&home, &state::Restart { saved_by, screens, events: None, forwards: Vec::new() })
        })
        .await;
        if let Err(e) = written.map_err(anyhow::Error::from).and_then(|r| r) {
            log!(self.config.log, "yori: the screens of unreachable terminals couldn't be kept: {e:#}");
        }
    }

    /// Save `restart` in `home`, carrying what the file read held, and say
    /// each item kept whole that one of this release's replaced.
    fn save_restart(&self, home: &Path, restart: &state::Restart) -> Result<()> {
        let replaced = state::save_restart(home, restart, &mut self.state_files.restart.kept.lock().unwrap())?;
        say_replaced(&self.config.log, "the restart file", &replaced);
        Ok(())
    }
}

/// A holder that listens but isn't answering this daemon.
pub(crate) struct Unanswered {
    /// What `Status` says about it.
    pub(crate) info: HolderInfo,
    /// Its terminals, listed as unreachable meanwhile.
    pub(crate) terminals: Vec<Arc<Terminal>>,
    /// The holder instance those terminals run in, if known: if another
    /// answers on the socket, theirs is gone.
    pub(crate) instance: Option<u64>,
    /// It answered as no holder this daemon can speak to ever could
    /// (`Handshake::Unspoken`'s `never`): it can't be the one that has a
    /// terminal no record names.
    pub(crate) never: bool,
}

impl Unanswered {
    /// The holder of `link`, which ran `terminals`, saying `problem` until
    /// it answers.
    pub(crate) fn of(link: &Link, terminals: Vec<Arc<Terminal>>, problem: String) -> Unanswered {
        let info = HolderInfo { terminals: 0, problem: Some(problem), ..link.holder_info() };
        Unanswered { info, terminals, instance: Some(link.hello.instance), never: false }
    }
}

/// The link to a holder on `path` that isn't answering, as saved screen
/// `s` knew it, its pid from its socket's name.
fn unanswered_link(path: &Path, s: &SavedScreen) -> Arc<Link> {
    let pid = path.file_stem().and_then(|p| p.to_string_lossy().parse().ok()).unwrap_or(0);
    let hello = Hello { pid, instance: s.instance, ..Hello::new("?", &s.holder) };
    Link::unanswered(hello, path.to_path_buf())
}

/// The holder sockets in `dir`, in order. A major file with no socket
/// beside it is a holder's that is gone, and is removed.
fn holder_sockets(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(e) => e.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    holder::remove_strays(&entries);
    let mut sockets: Vec<PathBuf> =
        entries.into_iter().filter(|p| p.extension().is_some_and(|x| x == "sock")).collect();
    sockets.sort();
    Ok(sockets)
}
