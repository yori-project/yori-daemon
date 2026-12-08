//! On start: every holder in the home adopted with its terminals restored,
//! and the screens of terminals whose holder isn't answering kept until it
//! does.

use crate::adopt::restore_image;
use crate::link::{Handshake, Link};
use crate::log::log;
use crate::reaching::FIRST_RETRY;
use crate::state::SavedScreen;
use crate::terminal::{Terminal, new_screen};
use crate::{Daemon, holder, state, version};
use anyhow::{Context as _, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use yori_proto::HolderInfo;
use yori_proto::holder::Hello;

impl Daemon {
    /// On start: adopt every holder in `home/holders/` and restore its
    /// terminals' screens.
    pub(crate) async fn adopt_all(&self, home: &Path) -> Result<()> {
        self.load_records(home).await;
        let mut had_file = false;
        let mut saved: BTreeMap<(u64, u64), SavedScreen> = BTreeMap::new();
        let reading = home.to_path_buf();
        let loaded = tokio::task::spawn_blocking(move || state::load_restart(&reading)).await?;
        match loaded {
            Ok(state::Loaded::None) => {}
            Ok(state::Loaded::Restart(r)) => {
                had_file = true;
                // A planned restart: the same epoch, and seqs after the last
                // daemon's. (After a crash the file carries none.)
                if let Some(c) = r.events {
                    self.events.carry_on(c.epoch, c.seq);
                }
                saved = r.screens.into_iter().map(|s| ((s.instance, s.terminal), s)).collect();
            }
            Ok(state::Loaded::TooNew(format)) => {
                self.state_too_new.store(true, Ordering::SeqCst);
                log!(
                    self.config.log,
                    "yori: {} is in state format {format}, newer than this build reads ({}); \
                     it is left as it is and screens are rebuilt from the holders' output",
                    state::restart_file(home).display(),
                    version::STATE_FORMAT
                )
            }
            Err(e) => log!(self.config.log, "yori: the saved screens can't be read, so screens are rebuilt: {e:#}"),
        }
        let dir = holder::dir(home);
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
        };
        let mut sockets: Vec<PathBuf> =
            entries.into_iter().filter(|p| p.extension().is_some_and(|x| x == "sock")).collect();
        sockets.sort();
        let hello = self.hello();
        // Those that listen but don't answer: tried again once all are seen.
        let mut waiting = Vec::new();
        // The running terminals of the holders that answered.
        let mut holding: BTreeSet<(u64, u64)> = BTreeSet::new();
        for path in sockets {
            let stream = match tokio::net::UnixStream::connect(&path).await {
                Ok(s) => s,
                Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound) => {
                    // Nobody listens: its holder is gone (and so are its programs).
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                Err(e) => {
                    self.not_answering(&path, None, format!("it can't be reached: {e}"), false);
                    waiting.push(path);
                    continue;
                }
            };
            let (r, w) = stream.into_split();
            match Link::connect(r, w, &hello, Some(path.clone()), self.config.holder_hello_wait).await {
                Handshake::Unspoken { hello, why, never } => {
                    self.not_answering(&path, hello, why, never);
                    waiting.push(path);
                }
                Handshake::Spoken(link, held, rd) => {
                    link.delay_watches(self.config.watch_delay);
                    // Its running terminals, shown or not: their records stay.
                    let running = held.iter().filter(|h| h.exited.is_none());
                    holding.extend(running.map(|h| (link.hello.instance, h.id)));
                    self.adopt(link, held, rd, &mut saved).await
                }
            }
        }
        // A saved screen whose holder listens but isn't answering is kept,
        // and its terminal listed as unreachable until the holder answers;
        // one whose holder is gone is a lost terminal.
        let mut kept = Vec::new();
        for s in saved.into_values() {
            let path = s.socket.as_ref().map(|name| holder::dir(home).join(name));
            let waiting = path.filter(|p| {
                self.unanswered.lock().unwrap().get(p).is_some_and(|u| u.instance.is_none_or(|i| i == s.instance))
            });
            match waiting {
                Some(path) => kept.push((path, s)),
                None => {
                    log!(self.config.log, "yori: terminal {} was lost: its holder is gone", s.name);
                    self.lost.lock().unwrap().push(s.name);
                }
            }
        }
        self.keep_unreachable(kept).await;
        if had_file {
            self.write_unreachable_screens(&[]).await;
        }
        self.bring_back().await;
        self.reconcile_records(home, &holding);
        self.save_sessions();
        self.prune_builds();
        let (sessions, terminals) = {
            let s = self.sessions.lock().unwrap();
            (s.iter().count(), s.terminals().len())
        };
        let holders = self.holders.lock().unwrap().len();
        if terminals > 0 || holders > 0 {
            log!(
                self.config.log,
                "yori: adopted {holders} holder(s) with {terminals} terminal(s) in {sessions} session(s)"
            );
        }
        for path in waiting {
            self.start_reaching(path, FIRST_RETRY, true);
        }
        Ok(())
    }

    /// On start: the holder on `path` listens but isn't answering (`hello`:
    /// what it said, if anything; `never`: it answered as no holder this
    /// daemon can speak to). It is left running and tried again.
    fn not_answering(&self, path: &Path, hello: Option<Hello>, why: String, never: bool) {
        log!(self.config.log, "yori: the holder {} isn't answering ({why}); trying it again", path.display());
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let info = HolderInfo {
            build: hello.as_ref().map_or_else(|| "?".into(), |h| h.build.clone()),
            version: hello.as_ref().map_or_else(|| "?".into(), |h| h.version.clone()),
            generation: hello.as_ref().map_or(0, |h| h.generation),
            revision: hello.as_ref().map_or(0, |h| h.revision),
            pid: hello.as_ref().map(|h| h.pid).or_else(|| stem.parse().ok()),
            terminals: 0,
            current: false,
            problem: Some(why),
        };
        let instance = hello.map(|h| h.instance);
        self.unanswered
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
            // Its status records go with the screen they were saved with.
            let agent = if image.is_ok() { s.agent.clone() } else { Default::default() };
            let (screen, from, approximate) = match image {
                Ok(screen) => (screen, s.offset, s.approximate.clone()),
                // Rebuilt from all the output its holder kept, once it answers.
                Err(e) => match new_screen(s.cols, s.rows) {
                    Ok(screen) => (screen, 0, Some(format!("rebuilt from the output its holder kept: {e:#}"))),
                    Err(_) => {
                        log!(
                            self.config.log,
                            "yori: terminal {} can't be shown (no screen could be made for it)",
                            s.name
                        );
                        continue;
                    }
                },
            };
            let link = links.entry(path.clone()).or_insert_with(|| {
                let pid = path.file_stem().and_then(|p| p.to_string_lossy().parse().ok()).unwrap_or(0);
                let hello = Hello { pid, instance: s.instance, ..Hello::new("?", &s.holder) };
                Link::unanswered(hello, path.clone())
            });
            let (place, kept) = self.adopted_place(s.instance, s.terminal, &s.name);
            let starter = kept.as_ref().and_then(|e| e.started_by);
            let t = Terminal::new(place, starter, s.command, link.clone(), s.terminal, screen, from, approximate);
            if let Some(e) = &kept {
                t.set_parent(e.parent, e.outlive);
            }
            t.show_starter(self.starter_shown(starter, kept.as_ref().and_then(|e| e.started_name.clone())));
            self.knows_program_of(&t, s.instance, s.terminal);
            t.restore_agent(agent);
            self.restore_seen_of(&t, s.instance, s.terminal);
            self.restore_conversation_of(&t, s.instance, s.terminal, kept.as_ref());
            self.as_kept(&t, kept);
            t.unreachable();
            log!(
                self.config.log,
                "yori: terminal {} is unreachable: its holder isn't answering; its saved screen is kept",
                t.address()
            );
            self.sessions.lock().unwrap().started(t.clone());
            self.rerecord(std::slice::from_ref(&t));
            if let Some(u) = self.unanswered.lock().unwrap().get_mut(&path) {
                u.terminals.push(t);
                u.instance = Some(s.instance);
                if u.info.build == "?" {
                    u.info.build = s.holder.clone();
                }
            }
        }
    }

    /// Keep the screens of the unreachable terminals in `restart.state`, for
    /// whichever daemon reaches their holders (this one later, or the next
    /// after a crash), leaving out `reached` (whose holder just answered);
    /// with none, the file is done with and removed. Never while handing
    /// over (that writes every screen), never over a newer build's file.
    pub(crate) async fn write_unreachable_screens(&self, reached: &[Arc<Terminal>]) {
        let Some(home) = self.config.home.clone() else { return };
        if self.handing_over.load(Ordering::SeqCst) || self.state_too_new.load(Ordering::SeqCst) {
            return;
        }
        let all = self.sessions.lock().unwrap().terminals();
        let unreachable: Vec<Arc<Terminal>> =
            all.into_iter().filter(|t| t.is_unreachable() && !reached.iter().any(|r| Arc::ptr_eq(r, t))).collect();
        let saved_by = self.config.build.clone();
        let Some(me) = self.me.upgrade() else { return };
        let written = tokio::task::spawn_blocking(move || {
            let Some(_writing) = me.writes.begin() else { return Ok(()) };
            if unreachable.is_empty() {
                state::consumed_restart(&home);
                return Ok(());
            }
            let screens = unreachable.iter().map(|s| s.saved()).collect();
            // Not the events: a daemon that starts after this one crashed
            // starts a new epoch.
            state::save_restart(&home, &state::Restart { saved_by, screens, events: None })
        })
        .await;
        if let Err(e) = written.map_err(anyhow::Error::from).and_then(|r| r) {
            log!(self.config.log, "yori: the screens of unreachable terminals couldn't be kept: {e:#}");
        }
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
