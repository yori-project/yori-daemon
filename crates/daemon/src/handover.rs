//! Handing over to the next daemon: checked first, so nothing is lost to
//! a successor that can't speak or read it, then every screen saved and
//! the state sealed, in place by exec where its service restarts it, and
//! carrying on when that exec fails.

mod check;
mod checking;
mod files_found;
pub(crate) mod handover_state;
pub(crate) mod successor;

use crate::adopt_on_start::Unanswered;
use crate::config::Launch;
use crate::link::Link;
use crate::log::log;
use crate::reaching::FIRST_RETRY;
use crate::{Daemon, holder, state};
use anyhow::{Context as _, Result, bail};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use yori_proto::{self as proto, Build, Successor};

/// A handover in place in progress: the successor's copy to exec, its
/// build, and which round it is.
pub(crate) struct InPlace {
    copy: PathBuf,
    pub(crate) successor: Build,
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
        let mut rx = self.handover.handed_over.subscribe();
        let _ = rx.wait_for(|done| *done).await;
    }

    /// `Handover`: claim the hand-over (a second meanwhile is refused),
    /// check `successor` ([`Daemon::check_successor`]: refused, naming what
    /// blocks it, unless it speaks every running holder's major and reads
    /// every file this build reads that is left), then save every screen
    /// for the next daemon and let go of the holders and the socket. With
    /// `check`, only say whether it would, claiming nothing. Returns how
    /// many terminals are (or would be) handed over.
    pub(crate) async fn hand_over(&self, successor: &Successor, check: bool) -> Result<u32> {
        let Some(home) = self.config.home.clone() else { bail!("this daemon has no home to save its screens in") };
        if check {
            self.check_sandbox_idle_for_handover()?;
            let _one = self.holders.adopting.lock().await;
            return Ok(screens_in(&self.checked(successor, &home).await?));
        }
        self.claim_hand_over()?;
        self.drain_sandbox_for_handover().await.inspect_err(|_| self.give_up_hand_over())?;
        // No holder that answered again is adopted while this checks and
        // saves.
        let _one = self.holders.adopting.lock().await;
        let restart = self.checked(successor, &home).await.inspect_err(|_| self.give_up_hand_over())?;
        self.hand_over_checked(home, restart, successor, false).await
    }

    /// Claim the hand-over: refused while another is under way. From here
    /// no terminal starts, so none can start while the successor is checked.
    fn claim_hand_over(&self) -> Result<()> {
        if self.handover.under_way.swap(true, Ordering::SeqCst) {
            bail!("the daemon is already handing over");
        }
        self.setup.seal();
        Ok(())
    }

    /// The hand-over claimed is refused or failed, having changed nothing:
    /// terminals start again.
    fn give_up_hand_over(&self) {
        self.handover.under_way.store(false, Ordering::SeqCst);
        self.setup.unseal();
        self.sandbox.unseal();
        self.resume_sandbox_observer_if_watched();
    }

    /// Hand over to `successor`, claimed and checked, `restart` being the
    /// restart file with every screen: seal, write it, let go. `in_place`:
    /// the next daemon is this process after an exec, so the socket is
    /// kept (connections wait in its backlog) and the holders let go are
    /// kept too, to reach again if the exec fails. Its caller holds the
    /// adopting lock.
    async fn hand_over_checked(
        &self,
        home: PathBuf,
        restart: state::Restart,
        successor: &Successor,
        in_place: bool,
    ) -> Result<u32> {
        let terminals = screens_in(&restart);
        self.save_for_the_successor(home, restart).await?;
        // And the terminals' records, as they are now, for the next daemon:
        // the last write of each file here.
        self.seal_state_files().await;
        if !self.setup.login_shells_ended().await {
            log!(self.config.log, "yori: handing over with a login shell that was told to end still there");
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
        self.let_go_for_the_successor(in_place).await;
        let how = if in_place { " in place" } else { "" };
        log!(self.config.log, "yori: handed {terminals} terminal(s) over to {successor}{how}");
        Ok(terminals)
    }

    /// The restart file, written for the next daemon with the events
    /// sealed where it carries them on: this one numbers and sends no
    /// event past them (they would be numbered again by the next), unless
    /// the handover fails, which unseals them and gives the handover up.
    async fn save_for_the_successor(&self, home: PathBuf, mut restart: state::Restart) -> Result<()> {
        let (epoch, seq) = self.events.seal();
        restart.events = Some(state::Carried { epoch, seq });
        let Some(me) = self.me.upgrade() else {
            self.events.unseal();
            self.history.unseal();
            self.give_up_hand_over();
            bail!("the daemon is stopping");
        };
        // Whole scrollbacks written and synced take a while: off the async threads.
        let written = tokio::task::spawn_blocking(move || {
            let _writing = me.writes.begin().context("the daemon has stopped writing its state")?;
            // A new file: it describes the terminals running now, so
            // nothing of a file read at start is carried, and a file left
            // alone then is written over. Until it is written, the file
            // read stays as it was, and so does what is kept of it.
            state::save_restart(&home, &restart, &mut state::RestartKept::default())?;
            *me.state_files.restart.kept.lock().unwrap() = state::RestartKept::default();
            me.state_files.restart.left_alone.store(false, Ordering::SeqCst);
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
            self.give_up_hand_over();
            return Err(e.context("saving the screens"));
        }
        Ok(())
    }

    /// Everything the next daemon takes on, let go of: the holders, the
    /// network and the forwards, and the socket, which crosses the exec
    /// `in_place` and is removed otherwise.
    async fn let_go_for_the_successor(&self, in_place: bool) {
        // Stop trying unanswered holders: the next daemon does that, with
        // the screens of their terminals (unreachable ones are saved too).
        self.holders.reaching.lock().unwrap().clear();
        let links: Vec<Arc<Link>> = self.holders.links.lock().unwrap().drain(..).collect();
        for link in &links {
            link.release();
        }
        // The next daemon listens on the network instead: every other
        // machine is told this one is restarting, before it execs or
        // exits, so none says it is offline meanwhile.
        self.let_go_of_the_network_to_restart().await;
        // And its forwards: the next daemon listens at their ports.
        self.forwards.let_go();
        // Detach from `yori mic` without shutting it down so open PulseAudio
        // recordings survive `yori restart` handovers (M10i Q2).
        self.mic.detach_for_handover().await;
        if in_place {
            // The socket crosses the exec: nobody new is taken here, and
            // whoever connects waits for the next image.
            self.handover.accepting.send_replace(false);
            *self.handover.released.lock().unwrap() = links;
        } else if let Some(socket) = &self.config.socket {
            // The next daemon binds a fresh socket at this path; this one
            // must not be reachable (or remove it) after this point.
            let _ = std::fs::remove_file(socket);
        }
    }

    /// Write the terminals' records, the sessions file and the structure
    /// for the last time, for the next daemon. A start in flight settles
    /// first, so it isn't cut in half (no new one begins now); one that
    /// doesn't settle in time is covered by its record, written before its
    /// program started.
    async fn seal_state_files(&self) {
        if !self.starts_settled().await {
            log!(self.config.log, "yori: handing over with a terminal still starting: the next daemon adopts it");
        }
        let Some(me) = self.me.upgrade() else { return };
        let _ = tokio::task::spawn_blocking(move || {
            me.seal_records();
            me.seal_sessions();
            me.seal_structure();
        })
        .await;
    }

    /// `HandoverInPlace` to a daemon its service manager started: make
    /// `successor`'s private copy from the binary this daemon was installed
    /// as and started from (`Launch::Process`'s `exe`, never a path a
    /// client names: the request's build only checks that file), refused,
    /// changing nothing, unless it is that build; then hand over as
    /// [`Daemon::hand_over`] does, keeping the socket. Once the asking
    /// connection closes, or [`in_place_wait`] after the answer if it
    /// doesn't, `yori daemon` execs that copy in this process
    /// ([`HandoverState::in_place`](handover_state::HandoverState::in_place)). The handover is claimed first, so of two
    /// requests at once one is refused and changes nothing, and the
    /// successor checked before anything is copied.
    pub(crate) async fn hand_over_in_place(&self, successor: &Successor) -> Result<(u32, u64)> {
        let (Launch::Process { exe }, Some(home)) = (&self.config.launch, self.config.home.clone()) else {
            bail!("only a daemon process with a home restarts in place");
        };
        self.claim_hand_over()?;
        self.drain_sandbox_for_handover().await.inspect_err(|_| self.give_up_hand_over())?;
        // No holder that answered again is adopted until this is done with.
        let _one = self.holders.adopting.lock().await;
        let restart = self.checked(successor, &home).await.inspect_err(|_| self.give_up_hand_over())?;
        // Spared by pruning from now on, until this is done with.
        let copy = holder::builds::binary(&home, &successor.build);
        let round = self.begin_in_place(copy, successor);
        let checked = installed_is(exe, &home, &successor.build).await;
        let handed = match checked {
            Ok(()) => self.hand_over_checked(home, restart, successor, true).await,
            Err(e) => {
                self.give_up_hand_over();
                Err(e)
            }
        };
        let terminals = match handed {
            Ok(n) => n,
            Err(e) => {
                *self.handover.in_place.lock().unwrap() = None;
                return Err(e);
            }
        };
        self.restart_anyway_after_wait(round);
        Ok((terminals, round))
    }

    /// A round of a handover in place begins, to exec `copy`, which is
    /// `successor`: spared by pruning from now on, until it is done with.
    /// The round goes in with the copy, under one lock: an asker of an
    /// earlier round never matches this one, even meanwhile.
    fn begin_in_place(&self, copy: PathBuf, successor: &Successor) -> u64 {
        let _one = self.handover.pruning.lock().unwrap();
        let round = self.handover.in_place_round.fetch_add(1, Ordering::SeqCst) + 1;
        // Recorded before the successor runs: no commit, which only its own stamp says.
        let (release, build) = (successor.release.clone(), successor.build.clone());
        let build = Build { release, build, made: yori_proto::Made::Unsaid };
        *self.handover.in_place.lock().unwrap() = Some(InPlace { copy, successor: build, round });
        round
    }

    /// An asker of round `round` that never hangs up doesn't hold the
    /// restart (and the clients waiting in the backlog) up for ever.
    fn restart_anyway_after_wait(&self, round: u64) {
        let me = self.me.clone();
        tokio::spawn(async move {
            tokio::time::sleep(in_place_wait()).await;
            if let Some(d) = me.upgrade()
                && d.handover.in_place.lock().unwrap().as_ref().is_some_and(|p| p.round == round)
                && !*d.handover.handed_over.borrow()
            {
                log!(d.config.log, "yori: the restart in place didn't hear its asker hang up; restarting anyway");
                d.handover.handed_over.send_replace(true);
            }
        });
    }

    /// Once [`HandoverState::handed_over`](handover_state::HandoverState::handed_over) resolves: the copy of the successor to
    /// exec in this process, and its build, if the handover was in place.
    pub fn in_place(&self) -> Option<(PathBuf, Build)> {
        if !*self.handover.handed_over.borrow() {
            return None;
        }
        self.handover.in_place.lock().unwrap().as_ref().map(|p| (p.copy.clone(), p.successor.clone()))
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
        let one = self.holders.adopting.lock().await;
        *self.handover.in_place.lock().unwrap() = None;
        self.events.unseal_in_new_epoch();
        self.history.unseal();
        self.state_files.sessions.sealed.store(false, Ordering::SeqCst);
        self.state_files.records.sealed.store(false, Ordering::SeqCst);
        self.unseal_structure();
        self.give_up_hand_over();
        self.handover.handed_over.send_replace(false);
        drop(one);
        self.carry_on_relaying_chats().await;
        self.write_unreachable_screens(&[]).await;
        self.save_records();
        self.save_sessions();
        let released = std::mem::take(&mut *self.handover.released.lock().unwrap());
        let mut again = BTreeSet::new();
        for link in released {
            let terminals = link.taken_back();
            match link.socket.clone() {
                Some(path) if !terminals.is_empty() => {
                    again.insert(path.clone());
                    let why = format!("the daemon let go of it to restart in place, which failed ({why})");
                    self.reach_later(path, Unanswered::of(&link, terminals, why), Duration::ZERO);
                }
                // A holder with nothing to run exits by itself; an
                // in-process one isn't let go of in place.
                _ => {}
            }
        }
        let waiting: Vec<PathBuf> = self.holders.unanswered.lock().unwrap().keys().cloned().collect();
        for path in waiting.into_iter().filter(|p| !again.contains(p)) {
            self.start_reaching(path, FIRST_RETRY, true);
        }
        self.listen_again();
        self.reopen_forwards(self.forwards.taken_back());
        self.sync_adopted_mics().await;
        self.handover.accepting.send_replace(true);
        log!(self.config.log, "yori: carrying on as {}, with every terminal", self.config.build);
    }
}

/// How many terminals `restart` saves the screens of: those handed over.
fn screens_in(restart: &state::Restart) -> u32 {
    u32::try_from(restart.screens.len()).unwrap_or(u32::MAX)
}

/// Whether `exe`, the binary this daemon starts from, is `build`, its
/// copy for `home` made: hashing and copying a whole binary, off the
/// async threads. Refused, saying nothing changed, if not.
async fn installed_is(exe: &Path, home: &Path, build: &str) -> Result<()> {
    let (from, copying) = (exe.to_path_buf(), home.to_path_buf());
    let prepared = tokio::task::spawn_blocking(move || holder::builds::prepare(&copying, &from)).await;
    match prepared.map_err(anyhow::Error::from).and_then(|r| r) {
        Ok(b) if b.build == build => Ok(()),
        Ok(b) => Err(anyhow::anyhow!(
            "{} (the binary this daemon starts from) is build {}, not {build}: install that build there first; \
             nothing changed",
            exe.display(),
            b.build,
        )),
        Err(e) => Err(e.context(format!("copying {} for a restart in place: nothing changed", exe.display()))),
    }
}
