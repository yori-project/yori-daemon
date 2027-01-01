//! Starting a daemon: made from its config, its holders adopted and its
//! state brought back, the slice's memory guard given, and what it says of
//! its limits once it listens.

use crate::config::{self, Config, Launch};
use crate::events::Events;
use crate::handover::handover_state::HandoverState;
use crate::holder_links::HolderLinks;
use crate::identity::Identity;
use crate::log::log;
use crate::session::Sessions;
use crate::state_files::StateFiles;
use crate::state_writes::Writes;
use crate::terminal_token::TokenKey;
use crate::trust_state::TrustState;
use crate::{
    Daemon, chat_relay, history, invites, network, pairing, platform, programs_folder, release_check, state, version,
    worktrees,
};
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::Path;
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
            daemon.start_host_services(&home).await?;
            // Recompute shared sessions after sandbox classification has blocked
            // any legacy/orphaned sandbox keys, before restoring session structure.
            daemon.reshare();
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
            daemon.sync_adopted_mics().await;
            // Every terminal that comes back has: a pane of one that didn't
            // leaves its tab now, and a session that isn't there ended
            // while no daemon ran.
            let there = daemon.sessions_there();
            daemon.sessions.lock().unwrap().settle_structure(there.as_ref());
            daemon.say_dropped_solo_tabs();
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

    /// Initialize the home directory and host-level daemon services before
    /// restoring sessions and holders.
    async fn start_host_services(&self, home: &Path) -> Result<()> {
        state::make_dir(home)?;
        self.put_yori_on_path(home).await?;
        self.tend_browser_tools(home);
        self.start_setup(home).await?;
        self.start_sandbox(home).await
    }

    /// Solo sessions' tabs are gone from the file, nothing copied.
    fn say_dropped_solo_tabs(&self) {
        let dropped = self.sessions.lock().unwrap().take_dropped_solo();
        if dropped > 0 {
            log!(
                self.config.log,
                "yori: dropped the tabs of {dropped} solo session{}: a session nobody else is in keeps its \
                 layout on each device now",
                if dropped == 1 { "" } else { "s" }
            );
        }
    }

    /// Terminals start without it if this fails, so it is only said.
    async fn put_yori_on_path(&self, home: &Path) -> Result<()> {
        let Launch::Process { exe } = &self.config.launch else { return Ok(()) };
        let (home, installed) = (home.to_path_buf(), exe.clone());
        if let Err(why) = tokio::task::spawn_blocking(move || programs_folder::link_yori(&home, &installed)).await? {
            log!(self.config.log, "yori: `yori` may not be on PATH in new terminals: {why:#}");
        }
        Ok(())
    }

    /// A daemon made from `config`, holding nothing yet.
    pub(crate) fn with(config: Config) -> Arc<Self> {
        let parts = DaemonParts::from_config(&config);
        Arc::new_cyclic(|me: &Weak<Daemon>| {
            let (app_bridge, browsers) = crate::app_bridge::brokers(me.clone());
            parts.mic.wire_events(me.clone());
            Daemon {
                me: me.clone(),
                sessions: Mutex::new(Self::sessions_telling(me, &parts.events, &parts.history)),
                events: parts.events,
                app_actions: Default::default(),
                setup: Default::default(),
                sandbox: Default::default(),
                history: parts.history,
                identity: Arc::new(parts.identity),
                trust: TrustState::new(),
                helpers_starting: tokio::sync::Mutex::new(()),
                ended_tokens: Mutex::new(std::collections::VecDeque::new()),
                unknown_programs: Mutex::new(BTreeMap::new()),
                token_key: parts.token_key,
                usage_id: Default::default(),
                starts_in_flight: Default::default(),
                conns: Mutex::new(BTreeMap::new()),
                moving: tokio::sync::Mutex::new(()),
                mic: parts.mic,
                listening: Mutex::new(network::Listening::default()),
                app_bridge,
                browsers,
                forwards: crate::forwards::Forwards::new(config.forward_addresses.clone()),
                pairings: Mutex::new(pairing::Pairings::default()),
                invites: invites::Invites::default(),
                join_refusals: parts.join_refusals,
                member_starts: Mutex::new(BTreeMap::new()),
                conversation_starts: Default::default(),
                holders: HolderLinks::default(),
                chat_relays: chat_relay::ChatRelays::of(me.clone(), &config, parts.relay_device_key),
                chat_tending: Mutex::new(None),
                browser_tools_tending: Mutex::new(None),
                worktrees_kept: parts.worktrees_kept,
                left_alone: Mutex::new(parts.left_alone),
                set_aside: Mutex::new(Vec::new()),
                lost: Mutex::new(Vec::new()),
                ended: Mutex::new(Vec::new()),
                records: Mutex::new(BTreeMap::new()),
                tree_deletes: Arc::new(tokio::sync::Semaphore::new(crate::transfer::TREES_DELETED_AT_ONCE)),
                port_lookups: Arc::new(crate::ports::Lookups::new(config.log.clone())),
                state_files: StateFiles::default(),
                kept_sessions: Mutex::new(BTreeMap::new()),
                kept_terminals: Mutex::new(BTreeMap::new()),
                handover: HandoverState::new(),
                memory_set: Mutex::new(Ok(())),
                said: Mutex::new(parts.said),
                latest_release: release_check::Latest::default(),
                networks_bound: watch::channel(0).0,
                home_relay_setting: watch::channel(parts.initial_home_relay).0,
                hosted_relay: watch::channel(None).0,
                stops: Default::default(),
                writes: Writes::default(),
                config,
            }
        })
    }

    /// This machine's identity, what is said of it and of `config`'s
    /// settings for tests once the daemon listens ([`Daemon::limits_said`]),
    /// and the key its terminals' tokens are signed with.
    fn identity_and_notes(config: &Config) -> (Identity, Vec<String>, TokenKey) {
        let (identity, mut said) = Identity::load(config.home.as_deref().or(config.identity.as_deref()));
        said.extend(config::for_tests_said(config));
        let (token_key, token_said) = TokenKey::of_home(config.home.as_deref());
        said.extend(token_said);
        (identity, said, token_key)
    }

    /// The daemon's sessions, telling `events` and `history`: what a
    /// removed session had goes once whether it ended is decided, and its
    /// structure is written, each off the sessions' lock.
    fn sessions_telling(me: &Weak<Daemon>, events: &Arc<Events>, history: &Arc<history::History>) -> Sessions {
        let removed = me.clone();
        let structure = me.clone();
        Sessions::with_events(events.clone())
            .with_history(history.clone())
            .on_removed(Arc::new(move |id| {
                if let (Some(d), Ok(runtime)) = (removed.upgrade(), tokio::runtime::Handle::try_current()) {
                    runtime.spawn(async move { d.session_removed(id).await });
                }
            }))
            .on_structure(Arc::new(move || {
                if let Some(d) = structure.upgrade() {
                    d.save_structure();
                }
            }))
    }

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

    /// Give the slice its memory guard (unless it has one) and say which
    /// limits are in force. Moves this daemon out of a terminal's cgroup
    /// first, if it was started in one, so ending that terminal never ends it.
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

struct DaemonParts {
    identity: Identity,
    said: Vec<String>,
    token_key: TokenKey,
    events: Arc<Events>,
    history: Arc<history::History>,
    join_refusals: yori_net::quic::Said,
    left_alone: std::collections::BTreeSet<yori_proto::FileLeftAlone>,
    relay_device_key: std::result::Result<yori_net::DeviceKey, String>,
    worktrees_kept: worktrees::Kept,
    initial_home_relay: crate::settings::HomeRelay,
    mic: Arc<crate::mic::authority::MicHub>,
}

impl DaemonParts {
    fn from_config(config: &Config) -> Self {
        let (identity, said, token_key) = Daemon::identity_and_notes(config);
        let events = Events::of_machine(identity.name());
        let history =
            history::History::new(config.home.as_deref(), events.clone(), config.log.clone(), history::wall_clock());
        let join_log = config.log.clone();
        let join_refusals = yori_net::quic::Said::new(Arc::new(move |line| log!(join_log, "{line}")));
        let left_alone = identity.left_alone().into_iter().collect();
        let relay_device_key = identity.device_key();
        let worktrees_kept = worktrees::Kept::of(config, identity.settings().worktrees.clone());
        let initial_home_relay = identity.settings().network.relay.clone();
        let mic = mic_hub_from(config);
        Self {
            identity,
            said,
            token_key,
            events,
            history,
            join_refusals,
            left_alone,
            relay_device_key,
            worktrees_kept,
            initial_home_relay,
            mic,
        }
    }
}

fn mic_hub_from(config: &Config) -> Arc<crate::mic::authority::MicHub> {
    let yori_bin = match &config.launch {
        Launch::Process { exe } => Some(exe.clone()),
        Launch::InProcess => None,
    };
    crate::mic::authority::MicHub::new(config.home.clone(), yori_bin)
}

/// `12.5 GiB`.
pub fn bytes(n: u64) -> String {
    const GIB: f64 = (1u64 << 30) as f64;
    const MIB: f64 = (1u64 << 20) as f64;
    if n >= 1 << 30 { format!("{:.1} GiB", n as f64 / GIB) } else { format!("{:.0} MiB", n as f64 / MIB) }
}
