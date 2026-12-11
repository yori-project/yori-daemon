//! Starting a daemon: made from its config, its holders adopted and its
//! state brought back, the slice's memory guard given, and what it says of
//! its limits once it listens.

use crate::config::{self, Config, Launch};
use crate::events::Events;
use crate::identity::Identity;
use crate::key_changing::ChangingKeys;
use crate::log::log;
use crate::session::Sessions;
use crate::state_writes::Writes;
use crate::terminal_token::TokenKey;
use crate::{
    Daemon, chat_relay, history, invites, network, pairing, platform, release_check, state, version, worktrees,
};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::watch;
use yori_proto::MemoryGuard;

impl Daemon {
    /// A daemon with no home: its holders run in this process and nothing
    /// outlives it. For tests and the scenario harness's in-process machines.
    pub fn new() -> Arc<Self> {
        Self::with(Config::new(None, None, version::info("in-process"), Launch::InProcess, Vec::new()))
    }

    /// Start a daemon: adopt the holders in its home and restore their
    /// terminals' screens (see the crate docs).
    pub async fn start(config: Config) -> Result<Arc<Self>> {
        let daemon = Self::with(config);
        if let Launch::Process { .. } = daemon.config.launch {
            daemon.guard_memory().await;
        }
        // Which sessions are shared, before their tabs come back: only
        // those keep theirs.
        daemon.reshare();
        if let Some(home) = daemon.config.home.clone() {
            // Made here, once: the state files written in the background as
            // things change never make it (or the home) again.
            state::make_dir(&home)?;
            // What a write left behind when its daemon stopped mid-way.
            state::clean_temps(&home.join("state"));
            state::clean_temps(&state::screens_dir(&home));
            state::clean_temps(&history::dir(&home));
            // Every last screen in its file major before anyone is answered.
            let screens = home.clone();
            let left = tokio::task::spawn_blocking(move || state::write_legacy_screens_again(&screens)).await?;
            daemon.say_screens_left(left);
            // Each session takes its tabs back as it comes back.
            daemon.load_structure(&home).await;
            // Each session's history, before any comes back.
            let history = daemon.history.clone();
            tokio::task::spawn_blocking(move || history.load()).await?;
            daemon.adopt_all(&home).await?;
            // Every terminal that comes back has: a pane of one that didn't
            // leaves its tab now, and a session that isn't there ended
            // while no daemon ran.
            let there = daemon.sessions_there();
            daemon.sessions.lock().unwrap().settle_structure(there.as_ref());
            // Solo sessions' tabs are gone from the file, nothing copied.
            let dropped = daemon.sessions.lock().unwrap().take_dropped_solo();
            if dropped > 0 {
                log!(
                    daemon.config.log,
                    "yori: dropped the tabs of {dropped} solo session{}: a session nobody else is in keeps its \
                     layout on each device now",
                    if dropped == 1 { "" } else { "s" }
                );
            }
            // A session that isn't there: its history says it ended, and
            // its chat goes.
            if let Some(there) = &there {
                daemon.history.settle(there);
            }
            daemon.read_chats(there).await;
            // A helper whose parent ended while no daemon ran ends now.
            daemon.end_orphaned_helpers();
        }
        // Invites and members of sessions that are gone go too.
        daemon.forget_gone_sessions().await;
        daemon.keep_chats_tended().await;
        // Clients resume from here on, never from before what it adopted.
        daemon.events.settle();
        Ok(daemon)
    }

    pub(crate) fn with(config: Config) -> Arc<Self> {
        let events = Events::new();
        let history =
            history::History::new(config.home.as_deref(), events.clone(), config.log.clone(), history::wall_clock());
        // Said once the daemon listens ([`Daemon::limits_said`]).
        let (identity, mut said) = Identity::load(config.home.as_deref().or(config.identity.as_deref()));
        said.extend(config::for_tests_said(&config));
        let (token_key, token_said) = TokenKey::of_home(config.home.as_deref());
        said.extend(token_said);
        // A later release's trust store, left as it is from the start.
        let left_alone = identity.left_alone().into_iter().collect();
        let join_log = config.log.clone();
        let join_refusals = yori_net::quic::Said::new(Arc::new(move |line| log!(join_log, "{line}")));
        let repositories = worktrees::Repositories::new(
            config.places.home.clone(),
            config.home.clone(),
            worktrees::Bounds::REAL,
            config.log.clone(),
        );
        let worktree_generations = worktrees::Generations::new(config.home.clone(), config.log.clone());
        let worktree_sizes = worktrees::Sizes::new(config.home.clone(), config.log.clone());
        let relay_device_key = identity.device_key();
        Arc::new_cyclic(|me: &Weak<Daemon>| Daemon {
            me: me.clone(),
            sessions: Mutex::new(
                Sessions::with_events(events.clone())
                    .with_history(history.clone())
                    .on_removed({
                        // Whether it ended is decided off the sessions'
                        // lock, and what it had goes with it only then.
                        let me = me.clone();
                        Arc::new(move |id| {
                            if let (Some(d), Ok(runtime)) = (me.upgrade(), tokio::runtime::Handle::try_current()) {
                                runtime.spawn(async move { d.session_removed(id).await });
                            }
                        })
                    })
                    .on_structure({
                        // Written off the sessions' lock, the newest each time.
                        let me = me.clone();
                        Arc::new(move || {
                            if let Some(d) = me.upgrade() {
                                d.save_structure();
                            }
                        })
                    }),
            ),
            events,
            history,
            identity: Arc::new(identity),
            trusted: Mutex::new(BTreeMap::new()),
            keyed: Mutex::new(BTreeMap::new()),
            helpers_starting: tokio::sync::Mutex::new(()),
            ended_tokens: Mutex::new(std::collections::VecDeque::new()),
            unknown_programs: Mutex::new(BTreeMap::new()),
            token_key,
            starts_in_flight: Default::default(),
            conns: Mutex::new(BTreeMap::new()),
            moving: tokio::sync::Mutex::new(()),
            member_ids: Mutex::new(BTreeSet::new()),
            changing_keys: ChangingKeys::default(),
            changing_trust: tokio::sync::Mutex::new(()),
            trust_changed: watch::channel(0).0,
            listened_as_of: watch::channel(0).0,
            listening: Mutex::new(network::Listening::default()),
            forwards: crate::forwards::Forwards::new(config.forward_addresses.clone()),
            pairings: Mutex::new(pairing::Pairings::default()),
            invites: invites::Invites::default(),
            join_refusals,
            member_starts: Mutex::new(BTreeMap::new()),
            conversation_starts: Default::default(),
            holders: Mutex::new(Vec::new()),
            unanswered: Mutex::new(BTreeMap::new()),
            reaching: Mutex::new(BTreeMap::new()),
            adopting: tokio::sync::Mutex::new(()),
            chat_relays: chat_relay::ChatRelays::of(
                me.clone(),
                config.home.as_deref(),
                config.chat_bounds,
                relay_device_key,
                config.log.clone(),
            ),
            chat_tending: Mutex::new(None),
            repositories,
            worktree_generations,
            worktree_sizes,
            left_alone: Mutex::new(left_alone),
            set_aside: Mutex::new(Vec::new()),
            restart_left_alone: AtomicBool::new(false),
            restart_kept: Mutex::new(state::RestartKept::default()),
            lost: Mutex::new(Vec::new()),
            ended: Mutex::new(Vec::new()),
            records: Mutex::new(BTreeMap::new()),
            port_lookups: Arc::new(crate::ports::Lookups::new(config.log.clone())),
            writing_records: Mutex::new(()),
            seen_owed: AtomicBool::new(false),
            seen_writing: AtomicBool::new(false),
            records_left_alone: AtomicBool::new(false),
            records_kept: Mutex::new(state::TerminalsKept::default()),
            records_sealed: AtomicBool::new(false),
            kept_sessions: Mutex::new(BTreeMap::new()),
            kept_terminals: Mutex::new(BTreeMap::new()),
            writing_sessions: Mutex::new(()),
            sessions_due: AtomicBool::new(false),
            sessions_sealed: AtomicBool::new(false),
            sessions_left_alone: AtomicBool::new(false),
            sessions_kept: Mutex::new(state::SessionsKept::default()),
            sessions_of_a_later_release: AtomicBool::new(false),
            writing_structure: Mutex::new(None),
            structure_due: AtomicBool::new(false),
            structure_sealed: AtomicBool::new(false),
            structure_left_alone: AtomicBool::new(false),
            in_process_holders: Mutex::new(Vec::new()),
            launching: tokio::sync::Mutex::new(()),
            reapers: Mutex::new(Vec::new()),
            handing_over: AtomicBool::new(false),
            handed_over: watch::channel(false).0,
            in_place: Mutex::new(None),
            in_place_round: AtomicU64::new(0),
            pruning: Mutex::new(()),
            released: Mutex::new(Vec::new()),
            accepting: watch::channel(true).0,
            memory_set: Mutex::new(Ok(())),
            said: Mutex::new(said),
            latest_release: release_check::Latest::default(),
            networks_bound: watch::channel(0).0,
            stops: Default::default(),
            writes: Writes::default(),
            config,
        })
    }

    /// Give the slice its memory guard (unless it has one) and say which
    /// limits are in force. Moves this daemon out of a terminal's cgroup
    /// first, if it was started in one, so ending that terminal never ends it.
    /// Say each last screen left as it was at start: one a later release
    /// wrote is noted for the status, too.
    fn say_screens_left(&self, left: Vec<state::ScreenLeft>) {
        for screen in left {
            match screen {
                state::ScreenLeft::Unwritten(words) => log!(self.config.log, "yori: {words}"),
                state::ScreenLeft::Newer(path, file) => {
                    let why = self.note_left_alone(file);
                    log!(self.config.log, "yori: the last screen {} is left as it is: {why}", path.display());
                }
            }
        }
    }

    async fn guard_memory(&self) {
        match platform::limits::leave_terminal_cgroup() {
            Ok(None) => {}
            Ok(Some(to)) => {
                self.said.lock().unwrap().push(format!("started inside a terminal's cgroup; moved to {}", to.display()))
            }
            Err(why) => self.said.lock().unwrap().push(format!(
                "started inside a terminal's cgroup and couldn't leave it ({why}): ending that terminal ends this daemon"
            )),
        }
        let systemd = self.config.limits.systemd.clone();
        let set = match systemd {
            Ok(systemd) => tokio::task::spawn_blocking(move || systemd.guard_memory())
                .await
                .unwrap_or_else(|e| Err(format!("setting it failed: {e}"))),
            Err(why) => Err(why),
        };
        *self.memory_set.lock().unwrap() = set;
    }

    /// The memory guard in force now, read from the slice's cgroup (never
    /// what systemd was asked), or why there is none.
    pub(crate) async fn memory_guard(&self) -> MemoryGuard {
        if let Launch::InProcess = self.config.launch {
            return MemoryGuard::None { why: IN_PROCESS_MEMORY.into() };
        }
        let systemd = match &self.config.limits.systemd {
            Ok(s) => s.clone(),
            Err(why) => return MemoryGuard::None { why: why.clone() },
        };
        let now = tokio::task::spawn_blocking(move || systemd.memory_guard())
            .await
            .unwrap_or_else(|e| MemoryGuard::None { why: format!("reading it failed: {e}") });
        match (now, self.memory_set.lock().unwrap().clone()) {
            // Setting it failed: that is why there is none.
            (MemoryGuard::None { .. }, Err(why)) => MemoryGuard::None { why },
            (now, _) => now,
        }
    }

    /// What to log once the daemon listens: who this machine is and what
    /// it couldn't use of its key, trust store and settings, then the limits in
    /// force.
    pub async fn limits_said(&self) -> Vec<String> {
        let cap = platform::limits::checked_cap(self.config.limits.process_cap);
        let memory = self.memory_guard().await;
        let mut said = std::mem::take(&mut *self.said.lock().unwrap());
        said.push(match (&memory, &self.config.limits.systemd) {
            (MemoryGuard::Slice { slice, max, .. }, _) => format!(
                "limits: each terminal at most {cap} processes and threads, in a cgroup of its own; \
                 everything in {slice} at most {} of memory",
                bytes(*max)
            ),
            (MemoryGuard::None { why }, Ok(systemd)) => format!(
                "limits: each terminal at most {cap} processes and threads, in a cgroup of its own; \
                 no memory guard for {} ({why})",
                systemd.slice()
            ),
            (MemoryGuard::None { why }, Err(_)) => {
                // Counting reads every process's status: off the async threads.
                let tasks = tokio::task::spawn_blocking(self.config.limits.user_tasks).await.ok().flatten();
                match platform::limits::blocked(cap, tasks) {
                    // Their own lower limit still applies: said as such.
                    Some(b) if b.own.is_some() => format!("limits: no cgroups ({why}): {}; no memory guard", b.why()),
                    Some(b) => {
                        format!("limits: no cgroups ({why}) and no process cap: {}; no memory guard", b.why())
                    }
                    None => format!(
                        "limits: no cgroups ({why}): each program gets RLIMIT_NPROC (at most {cap}), \
                         which counts all of this user's processes, not only the terminal's; no memory guard"
                    ),
                }
            }
        });
        said
    }
}

/// Why an in-process daemon has no memory guard.
const IN_PROCESS_MEMORY: &str = "the daemon runs inside another program (a test or an in-process machine)";

/// `12.5 GiB`.
pub fn bytes(n: u64) -> String {
    const GIB: f64 = (1u64 << 30) as f64;
    const MIB: f64 = (1u64 << 20) as f64;
    if n >= 1 << 30 { format!("{:.1} GiB", n as f64 / GIB) } else { format!("{:.0} MiB", n as f64 / MIB) }
}
