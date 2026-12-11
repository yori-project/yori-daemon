//! Reaching holders again: one that isn't answering tried until it answers
//! or dies, and one whose connection broke reached again, its terminals
//! carrying on.

use crate::Daemon;
use crate::adopt::{restore, running_first};
use crate::adopt_on_start::Unanswered;
use crate::link::{Handshake, Introduced, Link, Unspoken};
use crate::log::log;
use crate::ports::Taken;
use crate::task_guard::TaskGuard;
use crate::terminal::Terminal;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::io::AsyncRead;
use yori_proto::holder::Held;
use yori_proto::{self as proto, HolderInfo};

/// The first wait before trying a holder again; each try that fails
/// doubles it, up to `holder_retry_most` ([`proto::timers`], 5 s).
pub(crate) const FIRST_RETRY: Duration = Duration::from_millis(100);

/// A holder connection that lasted this long was working: if it breaks,
/// the holder is tried again at once rather than after the last wait. 30 s
/// ([`proto::timers`]).
fn stable() -> Duration {
    proto::timers::get().holder_stable
}

/// The wait after `wait` when reaching a holder.
fn next_retry(wait: Duration) -> Duration {
    if wait.is_zero() { FIRST_RETRY } else { (wait * 2).min(proto::timers::get().holder_retry_most) }
}

impl Daemon {
    /// Keep trying the holder on `path` until it answers (its terminals
    /// carry on) or its socket no longer accepts (it died: they are lost).
    /// Waits `wait` first, then doubles the wait after each try, up to
    /// `holder_retry_most` ([`proto::timers`]). `failed`: a try has failed already, so its terminals
    /// are unreachable and that has been said.
    pub(crate) fn start_reaching(&self, path: PathBuf, wait: Duration, failed: bool) {
        let daemon = self.me.clone();
        let mut reaching = self.holders.reaching.lock().unwrap();
        reaching.retain(|_, t| !t.is_finished());
        let task = TaskGuard::spawn(Self::reach(daemon, path.clone(), wait, failed));
        // Never two at one holder: a task still there is finishing (its
        // holder answered, and the new connection broke already).
        reaching.insert(path, task);
    }

    /// See [`Daemon::start_reaching`]. Holds the daemon only while trying,
    /// so a daemon that is dropped stops trying.
    async fn reach(daemon: Weak<Daemon>, path: PathBuf, mut wait: Duration, mut failed: bool) {
        loop {
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            let Some(d) = daemon.upgrade() else { return };
            if !d.handover.under_way.load(Ordering::SeqCst) {
                let (introduced, why, never) = match tokio::net::UnixStream::connect(&path).await {
                    Err(e)
                        if matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound) =>
                    {
                        return d.holder_died(&path, &e.to_string()).await;
                    }
                    Err(e) => (None, format!("it can't be reached: {e}"), false),
                    Ok(stream) => {
                        match d.connect_holder(&path, stream).await {
                            Handshake::Spoken(link, held, rd) => {
                                link.set_backoff(next_retry(wait));
                                link.delay_watches(d.config.watch_delay);
                                if d.answered(&path, link, held, rd, failed).await {
                                    return;
                                }
                                // Handing over meanwhile: not the holder's
                                // doing, so nothing to say; tried again
                                // only if the handover fails.
                                drop(d);
                                wait = next_retry(wait);
                                continue;
                            }
                            Handshake::Unspoken(Unspoken { introduced, why, never }) => (introduced, why, never),
                        }
                    }
                };
                if d.still_not_answering(&path, introduced, why, never, !failed) {
                    d.never_answers().await;
                }
                failed = true;
            }
            drop(d);
            wait = next_retry(wait);
        }
    }

    /// A try at the holder on `path` failed: say so the first time, and
    /// then its terminals are unreachable. Once it answers as no holder
    /// this daemon can speak to (`never`), the terminals no record names,
    /// held for whichever holder may have them, aren't held for it: true
    /// when that has just become so ([`Daemon::never_answers`]).
    fn still_not_answering(
        &self,
        path: &Path,
        introduced: Option<Introduced>,
        why: String,
        never: bool,
        first: bool,
    ) -> bool {
        let mut unanswered = self.holders.unanswered.lock().unwrap();
        let Some(u) = unanswered.get_mut(path) else { return false };
        let now_never = never && !u.never;
        u.never = never;
        if let Some(h) = introduced {
            u.info.build = h.hello.build;
            u.info.version = h.hello.release;
            u.info.generation = h.generation;
            u.info.revision = h.revision;
            u.info.pid = Some(h.hello.pid);
        }
        u.info.problem = Some(why.clone());
        if first {
            let pid = u.info.pid.map_or_else(|| path.display().to_string(), |p| p.to_string());
            log!(
                self.config.log,
                "yori: holder {pid} isn't answering ({why}); its {} terminal(s) are unreachable, and the daemon \
                 keeps trying to reach it",
                u.terminals.len()
            );
            for s in &u.terminals {
                s.unreachable();
            }
        }
        now_never
    }

    /// A holder turned out to be one this daemon can't ever speak to: the
    /// terminals no record names aren't held for it ([`Daemon::release_held`]).
    /// Under the adopting lock, as a holder's answer is adopted: a holder
    /// that answered meanwhile is out of `unanswered` only while it holds
    /// that lock, until its terminals (those no record names among them)
    /// are back, so none of them is let go here.
    async fn never_answers(&self) {
        let _one = self.holders.adopting.lock().await;
        self.release_held(None, "no holder that may have it is left");
    }

    /// The holder on `path` answered: its terminals carry on through `link`
    /// (or, if it is another holder than the one they ran in, they are lost
    /// and its own terminals adopted). False if the daemon is handing over
    /// meanwhile: the link is let go, and it is tried again only if the
    /// handover fails.
    async fn answered<R: AsyncRead + Unpin + Send + 'static>(
        &self,
        path: &Path,
        link: Arc<Link>,
        held: Vec<Held>,
        rd: yori_proto::holder::Reader<R>,
        failed: bool,
    ) -> bool {
        let _one = self.holders.adopting.lock().await;
        if self.handover.under_way.load(Ordering::SeqCst) {
            link.release();
            return false;
        }
        let Some(u) = self.holders.unanswered.lock().unwrap().remove(path) else {
            link.release();
            return true;
        };
        let mut terminals = u.terminals;
        if u.instance.is_some_and(|i| i != link.hello.instance) {
            for s in std::mem::take(&mut terminals) {
                log!(
                    self.config.log,
                    "yori: terminal {} was lost: another holder answers on its holder's socket",
                    s.address()
                );
                self.lose(&s);
            }
        }
        if failed {
            log!(
                self.config.log,
                "yori: holder {} answers again; its {} terminal(s) carry on",
                link.hello.pid,
                terminals.len()
            );
        }
        // Another holder on its socket: the one it replaced is gone.
        let (name, instance) = (path.file_name().map(PathBuf::from), link.hello.instance);
        self.sweep_records(|r| r.socket == name && r.instance != instance);
        // Before they carry on, so their screens aren't kept once they do.
        self.write_unreachable_screens(&terminals).await;
        self.readopt(link, held, rd, terminals).await;
        self.release_held(Some(path), "no holder had it");
        self.prune_builds();
        true
    }

    /// The holder on `path` no longer accepts connections: it died, and its
    /// terminals (with it) are lost.
    async fn holder_died(&self, path: &Path, why: &str) {
        let _one = self.holders.adopting.lock().await;
        let Some(u) = self.holders.unanswered.lock().unwrap().remove(path) else { return };
        crate::holder::remove_dead(path);
        for s in &u.terminals {
            log!(self.config.log, "yori: terminal {} was lost: its holder is gone ({why})", s.address());
            self.lose(s);
        }
        self.release_held(Some(path), "its holder is gone");
        let name = path.file_name().map(PathBuf::from);
        self.sweep_records(|r| r.socket == name);
        self.write_unreachable_screens(&[]).await;
        self.prune_builds();
    }

    /// A holder's connection ended without the daemon letting go. The
    /// daemon reaches it again ([`Daemon::start_reaching`]): at once if the
    /// connection had been working, otherwise after a wait that grows each
    /// time it breaks again. If it answers, its terminals carry on (members
    /// notice nothing but a pause); while it listens but isn't answering,
    /// they are **unreachable** (still listed, the program may still run);
    /// only if nothing listens any more did the holder die, and its
    /// terminals are **lost**.
    pub(crate) fn holder_gone(&self, link: &Arc<Link>, why: &str) {
        let terminals = link.gone();
        // So the holder sees this connection end and takes the next one.
        link.close_writer();
        self.holders.links.lock().unwrap().retain(|l| !Arc::ptr_eq(l, link));
        if terminals.is_empty() {
            return;
        }
        let Some(path) = link.socket.clone() else {
            // An in-memory holder: nothing to reach it by. It is gone, and
            // what its programs started ends.
            let instance = link.hello.instance;
            for s in &terminals {
                log!(self.config.log, "yori: terminal {} was lost: its holder stopped ({why})", s.address());
                self.lose(s);
            }
            self.sweep_records(|r| r.instance == instance);
            return;
        };
        let wait = if link.age() >= stable() { Duration::ZERO } else { link.backoff() };
        // Said when it starts breaking, not each time it breaks again.
        if wait.is_zero() {
            log!(self.config.log, "yori: the connection to holder {} broke ({why}); reaching it again", link.hello.pid);
        } else if wait == FIRST_RETRY {
            log!(
                self.config.log,
                "yori: the connection to holder {} keeps breaking ({why}); reaching it again, waiting up to {} s \
                 between tries",
                link.hello.pid,
                proto::timers::get().holder_retry_most.as_secs_f64()
            );
        }
        self.reach_later(link, path, terminals, wait, format!("its connection broke ({why}); reaching it again"));
    }

    /// Reach the holder of `link` (on `path`) again after `wait`, for
    /// `terminals`, saying `problem` until it answers.
    pub(crate) fn reach_later(
        &self,
        link: &Arc<Link>,
        path: PathBuf,
        terminals: Vec<Arc<Terminal>>,
        wait: Duration,
        problem: String,
    ) {
        let info = HolderInfo { terminals: 0, problem: Some(problem), ..link.holder_info() };
        let mut unanswered = self.holders.unanswered.lock().unwrap();
        let u = unanswered.entry(path.clone()).or_insert(Unanswered {
            info,
            terminals: Vec::new(),
            instance: Some(link.hello.instance),
            never: false,
        });
        u.terminals.extend(terminals);
        drop(unanswered);
        self.start_reaching(path, wait, false);
    }

    /// A new connection to a holder whose old one broke: its terminals
    /// carry on through it, from the output each had applied.
    async fn readopt<R: AsyncRead + Unpin + Send + 'static>(
        &self,
        link: Arc<Link>,
        held: Vec<Held>,
        rd: yori_proto::holder::Reader<R>,
        terminals: Vec<Arc<Terminal>>,
    ) {
        let mut by_id: BTreeMap<u64, Arc<Terminal>> = terminals.into_iter().map(|s| (s.holder_id(), s)).collect();
        let tokens = self.programs_tokens(&link, &held).await;
        for h in running_first(held) {
            let program_token = tokens.get(&h.id).map(String::as_str);
            let Some(s) = by_id.remove(&h.id) else {
                let restored = restore(&h, None);
                self.adopt_one(&link, h, restored, program_token);
                continue;
            };
            if let Some(code) = h.exited {
                self.program_exited(&s, code);
                self.unrecord(link.hello.instance, h.id);
                link.forget(h.id);
                self.exited_terminal(&s);
                continue;
            }
            self.reached_starter(&link, &h, &s, program_token);
            s.answers_from(h.end);
            // The keys held for it meanwhile go first (Terminal::carry_on).
            if s.carry_on(&link).is_err() {
                self.lose(&s);
            } else {
                s.reached();
                // Its record may only now be made again.
                self.watch_ports_of(&s, (link.hello.instance, h.id), Taken::Running { program: h.pid });
            }
        }
        // Not in the holder any more: gone with no exit status.
        for s in by_id.into_values() {
            log!(self.config.log, "yori: terminal {} was lost: its holder no longer has it", s.address());
            // Its holder dropped it once it ended, and ended what it started.
            self.unrecord(link.hello.instance, s.holder_id());
            self.lose(&s);
        }
        // Any terminal adopted here has its session in its record now.
        self.save_records();
        self.save_sessions();
        // Only now, as in `adopt`.
        link.start(rd, self.me.clone());
        let current = link.build() == self.config.build.build;
        if link.terminal_count() > 0 || (current && link.is_open()) {
            self.holders.links.lock().unwrap().push(link);
        } else if link.is_open() {
            link.retire();
        }
    }
}
