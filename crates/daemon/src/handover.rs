//! Handing over to the next daemon: every screen saved and the state
//! sealed, in place by exec where its service restarts it, and carrying on
//! when that exec fails.

use crate::config::Launch;
use crate::link::Link;
use crate::log::log;
use crate::reaching::FIRST_RETRY;
use crate::{Daemon, holder, state, version};
use anyhow::{Context as _, Result, bail};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use yori_proto::{self as proto, BuildInfo};

/// A handover in place in progress: the successor's copy to exec, its
/// build, and which round it is.
pub(crate) struct InPlace {
    copy: PathBuf,
    pub(crate) successor: BuildInfo,
    pub(crate) round: u64,
}

/// How long a daemon restarting in place waits, after answering, for the
/// connection that asked to close before it execs anyway: `yori restart` closes
/// it at once. 5 s ([`proto::timers`]).
pub fn in_place_wait() -> Duration {
    proto::timers::get().in_place_wait
}

impl Daemon {
    /// Resolves once this daemon has handed its terminals over and the
    /// connection that asked has closed: time to exit.
    pub async fn handed_over(&self) {
        let mut rx = self.handed_over.subscribe();
        let _ = rx.wait_for(|done| *done).await;
    }

    /// Save every screen for the next daemon, let go of the holders and the
    /// socket. With `check`, only say whether it would. `in_place`: the
    /// next daemon is this process after an exec, so the socket is kept
    /// (connections wait in its backlog) and the holders let go are kept
    /// too, to reach again if the exec fails; its caller has claimed the
    /// handover already ([`Daemon::hand_over_in_place`]). Returns how many
    /// terminals are handed over.
    pub(crate) async fn hand_over(
        &self,
        successor: &BuildInfo,
        force: bool,
        check: bool,
        in_place: bool,
    ) -> Result<u32> {
        let Some(home) = self.config.home.clone() else { bail!("this daemon has no home to save its screens in") };
        if !force && let Some(refused) = version::refused(&self.config.build, successor) {
            bail!(refused);
        }
        // Those in holders: exited ones are kept in the sessions file.
        let terminals = u32::try_from(self.sessions.lock().unwrap().running().len()).unwrap_or(u32::MAX);
        if check {
            return Ok(terminals);
        }
        if !in_place && self.handing_over.swap(true, Ordering::SeqCst) {
            bail!("the daemon is already handing over");
        }
        // No holder that answered again is half adopted while this saves.
        let _one = self.adopting.lock().await;
        // Each screen with the output position it reflects; the holders
        // keep everything after it for the next daemon to replay.
        let all = self.sessions.lock().unwrap().running();
        let saved_by = state::SavedBy::from(&self.config.build);
        // The next daemon carries the events on from here:
        // sealed, so this one numbers and sends no event past it (they
        // would be numbered again by the next), unless the handover fails.
        let (epoch, seq) = self.events.seal();
        let events = Some(state::Carried { epoch, seq });
        let Some(me) = self.me.upgrade() else {
            self.events.unseal();
            self.history.unseal();
            self.handing_over.store(false, Ordering::SeqCst);
            bail!("the daemon is stopping");
        };
        // Snapshots (whole scrollbacks) and fsync take a while: off the async threads.
        let written = tokio::task::spawn_blocking(move || {
            let _writing = me.writes.begin().context("the daemon has stopped writing its state")?;
            let screens = all.iter().map(|t| t.saved()).collect();
            // A new file: it describes the terminals running now, so
            // nothing of a file read at start is carried, and a file left
            // alone then is written over. Until it is written, the file
            // read stays as it was, and so does what is kept of it.
            let restart = state::Restart { saved_by, screens, events };
            state::save_restart(&home, &restart, &mut state::RestartKept::default())?;
            *me.restart_kept.lock().unwrap() = state::RestartKept::default();
            me.restart_left_alone.store(false, Ordering::SeqCst);
            Ok(())
        })
        .await;
        if let Err(e) = written.map_err(anyhow::Error::from).and_then(|r| r) {
            // The file may be in place with this epoch and seq even so (a
            // write renamed in, then its folder's sync failed): carrying on
            // in this epoch could number those seqs twice if a daemon later
            // starts from it.
            self.events.unseal_in_new_epoch();
            self.history.unseal();
            self.handing_over.store(false, Ordering::SeqCst);
            return Err(e.context("saving the screens"));
        }
        // And the terminals' records, as they are now, for the next daemon:
        // the last write of each file here.
        if let Some(me) = self.me.upgrade() {
            let _ = tokio::task::spawn_blocking(move || {
                me.seal_records();
                me.seal_sessions();
                me.seal_structure();
            })
            .await;
        }
        // Nor records anything more in a session's history, once what
        // happens to its terminals is the next daemon's (an exit from here
        // on is listed by it): what it has is on disk, whole, before the
        // next daemon may read it.
        self.history.seal().await;
        // Nor relays a chat: what it holds is the next daemon's, whole on
        // disk (each change was written before it was answered).
        let chat_relays = self.chat_relays.clone();
        let _ = tokio::task::spawn_blocking(move || chat_relays.seal()).await;
        self.stops.after_sealing();
        // Stop trying unanswered holders: the next daemon does that, with
        // the screens of their terminals (unreachable ones are saved too).
        self.reaching.lock().unwrap().clear();
        let links: Vec<Arc<Link>> = self.holders.lock().unwrap().drain(..).collect();
        for link in &links {
            link.release();
        }
        // The next daemon listens on the network instead: every other
        // machine is told this one is restarting, before it execs or
        // exits, so none says it is offline meanwhile.
        self.let_go_of_the_network_to_restart().await;
        if in_place {
            // The socket crosses the exec: nobody new is taken here, and
            // whoever connects waits for the next image.
            self.accepting.send_replace(false);
            *self.released.lock().unwrap() = links;
        } else if let Some(socket) = &self.config.socket {
            // The next daemon binds a fresh socket at this path; this one
            // must not be reachable (or remove it) after this point.
            let _ = std::fs::remove_file(socket);
        }
        let how = if in_place { " in place" } else { "" };
        log!(self.config.log, "yori: handed {terminals} terminal(s) over to {successor}{how}");
        Ok(terminals)
    }

    /// `HandoverInPlace` to a daemon its service manager started: make
    /// `successor`'s private copy from the binary this daemon was installed
    /// as and started from (`Launch::Process`'s `exe`, never a path a
    /// client names: the request's build only checks that file), refused,
    /// changing nothing, unless it is that build; then hand over as
    /// [`Daemon::hand_over`] does, keeping the socket. Once the asking
    /// connection closes, or [`in_place_wait`] after the answer if it
    /// doesn't, `yori daemon` execs that copy in this process
    /// ([`Daemon::in_place`]). The handover is claimed first, so of two
    /// requests at once one is refused and changes nothing.
    pub(crate) async fn hand_over_in_place(&self, successor: &BuildInfo, force: bool) -> Result<(u32, u64)> {
        let (Launch::Process { exe }, Some(home)) = (&self.config.launch, self.config.home.clone()) else {
            bail!("only a daemon process with a home restarts in place");
        };
        if !force && let Some(refused) = version::refused(&self.config.build, successor) {
            bail!(refused);
        }
        if self.handing_over.swap(true, Ordering::SeqCst) {
            bail!("the daemon is already handing over");
        }
        // Spared by pruning from now on, until this is done with.
        let copy = holder::builds::binary(&home, &successor.build);
        let round = {
            let _one = self.pruning.lock().unwrap();
            // The round goes in with the copy, under one lock: an asker of
            // an earlier round never matches this one, even meanwhile.
            let round = self.in_place_round.fetch_add(1, Ordering::SeqCst) + 1;
            *self.in_place.lock().unwrap() = Some(InPlace { copy: copy.clone(), successor: successor.clone(), round });
            round
        };
        // Hashing and copying a whole binary: off the async threads.
        let binary = exe.clone();
        let from = binary.clone();
        let prepared = tokio::task::spawn_blocking(move || holder::builds::prepare(&home, &from)).await;
        let checked = match prepared.map_err(anyhow::Error::from).and_then(|r| r) {
            Ok(b) if b.build == successor.build => Ok(()),
            Ok(b) => Err(anyhow::anyhow!(
                "{} (the binary this daemon starts from) is build {}, not {}: install that build there first; \
                 nothing changed",
                binary.display(),
                b.build,
                successor.build
            )),
            Err(e) => Err(e.context(format!("copying {} for a restart in place: nothing changed", binary.display()))),
        };
        let handed = match checked {
            Ok(()) => self.hand_over(successor, force, false, true).await,
            Err(e) => {
                self.handing_over.store(false, Ordering::SeqCst);
                Err(e)
            }
        };
        let terminals = match handed {
            Ok(n) => n,
            Err(e) => {
                *self.in_place.lock().unwrap() = None;
                return Err(e);
            }
        };
        // An asker that never hangs up doesn't hold the restart (and the
        // clients waiting in the backlog) up for ever.
        let me = self.me.clone();
        tokio::spawn(async move {
            tokio::time::sleep(in_place_wait()).await;
            if let Some(d) = me.upgrade()
                && d.in_place.lock().unwrap().as_ref().is_some_and(|p| p.round == round)
                && !*d.handed_over.borrow()
            {
                log!(d.config.log, "yori: the restart in place didn't hear its asker hang up; restarting anyway");
                d.handed_over.send_replace(true);
            }
        });
        Ok((terminals, round))
    }

    /// Once [`Daemon::handed_over`] resolves: the copy of the successor to
    /// exec in this process, and its build, if the handover was in place.
    pub fn in_place(&self) -> Option<(PathBuf, BuildInfo)> {
        if !*self.handed_over.borrow() {
            return None;
        }
        self.in_place.lock().unwrap().as_ref().map(|p| (p.copy.clone(), p.successor.clone()))
    }

    /// The exec of a handover in place failed: this daemon carries on as
    /// the build it is, as if the handover had failed after its state was
    /// written. Its events go on in a new
    /// epoch (every subscriber is sent `Missed` and a snapshot), its
    /// sessions are written again, `restart.state` keeps only what an
    /// unreachable terminal needs (else it goes), it reaches the holders it
    /// let go of again (their terminals carry on from the output they had
    /// applied, exactly), listens on the network again and takes
    /// connections again, those that waited first.
    pub async fn carry_on_after_failed_exec(&self, why: &str) {
        let one = self.adopting.lock().await;
        *self.in_place.lock().unwrap() = None;
        self.events.unseal_in_new_epoch();
        self.history.unseal();
        self.sessions_sealed.store(false, Ordering::SeqCst);
        self.records_sealed.store(false, Ordering::SeqCst);
        self.unseal_structure();
        self.handing_over.store(false, Ordering::SeqCst);
        self.handed_over.send_replace(false);
        drop(one);
        self.carry_on_relaying_chats().await;
        self.write_unreachable_screens(&[]).await;
        self.save_records();
        self.save_sessions();
        let released = std::mem::take(&mut *self.released.lock().unwrap());
        let mut again = BTreeSet::new();
        for link in released {
            let terminals = link.taken_back();
            match link.socket.clone() {
                Some(path) if !terminals.is_empty() => {
                    again.insert(path.clone());
                    let why = format!("the daemon let go of it to restart in place, which failed ({why})");
                    self.reach_later(&link, path, terminals, Duration::ZERO, why);
                }
                // A holder with nothing to run exits by itself; an
                // in-process one isn't let go of in place.
                _ => {}
            }
        }
        let waiting: Vec<PathBuf> = self.unanswered.lock().unwrap().keys().cloned().collect();
        for path in waiting.into_iter().filter(|p| !again.contains(p)) {
            self.start_reaching(path, FIRST_RETRY, true);
        }
        self.listen_again();
        self.accepting.send_replace(true);
        log!(self.config.log, "yori: carrying on as {}, with every terminal", self.config.build);
    }
}
