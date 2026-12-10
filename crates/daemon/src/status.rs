//! What a daemon says of itself: its home, settings and build, the counts
//! tests read, the holders it knows, and `Status` with the limits in force.

use crate::link::Link;
use crate::{Daemon, settings};
use std::path::Path;
use std::sync::Arc;
use yori_proto::{
    Build, BuildInfo, DaemonStatus, FileLeftAlone, FileSetAside, HolderInfo, HolderLimits, LeftAlone, LimitsStatus,
    TerminalLimit,
};

impl Daemon {
    /// Its home (`YORI_HOME`), if it has one.
    pub fn home(&self) -> Option<&Path> {
        self.config.home.as_deref()
    }

    /// The settings it runs with: its `config.toml` as read when it
    /// started.
    pub fn settings(&self) -> &settings::Settings {
        self.identity.settings()
    }

    /// Which build this daemon is.
    pub fn build(&self) -> &BuildInfo {
        &self.config.build
    }

    /// This daemon's build, as major 1 says it.
    pub(crate) fn build_said(&self) -> Build {
        let build = self.build();
        Build { release: crate::version::release_of(&build.version).into(), build: build.build.clone() }
    }

    /// Note that `file` is left alone, for its status to say: why, for
    /// the log.
    pub(crate) fn note_left_alone(&self, file: FileLeftAlone) -> LeftAlone {
        let why = file.why.clone();
        self.left_alone.lock().unwrap().insert(file);
        why
    }

    /// Note that a file of `kind` was found damaged as this daemon started
    /// and set aside (its copy at `copy`, if it could be moved), for its
    /// status to say.
    pub(crate) fn note_set_aside(&self, kind: &str, copy: Option<&std::path::Path>) {
        let copy = copy.map(|copy| copy.display().to_string());
        self.set_aside.lock().unwrap().push(FileSetAside { kind: kind.into(), copy });
    }

    /// Whether the sessions file was found damaged as this daemon started,
    /// and set aside.
    pub(crate) fn sessions_set_aside(&self) -> bool {
        self.set_aside.lock().unwrap().iter().any(|file| file.kind == crate::state::sessions_kind())
    }

    /// How many redraws the screen of the terminal at `address` has been
    /// built into (one per screen state someone needed), if there is such a
    /// terminal. For tests that prove a redraw is shared; not in any protocol.
    #[doc(hidden)]
    pub fn redraws_built(&self, address: &str) -> Option<u64> {
        self.sessions.lock().unwrap().resolve(address, |_| true).ok().map(|t| t.redraws_built())
    }

    /// How many histories of the terminal at `address` have been built (one
    /// per screen state and number of lines someone asked for), if there is
    /// such a terminal. For tests that prove one is shared; not in any
    /// protocol.
    #[doc(hidden)]
    pub fn histories_built(&self, address: &str) -> Option<u64> {
        self.sessions.lock().unwrap().resolve(address, |_| true).ok().map(|t| t.histories_built())
    }

    /// How much input waits for the program of the terminal at `address`
    /// ([`Terminal::input_waiting`]), if there is such a terminal. For
    /// tests; not in any protocol.
    #[doc(hidden)]
    pub fn input_waiting(&self, address: &str) -> Option<u64> {
        self.sessions.lock().unwrap().resolve(address, |_| true).ok().map(|t| t.input_waiting())
    }

    /// How many bytes of keys are held for the terminal at `address` while
    /// the daemon reaches its holder again ([`Terminal::input_held`]), if
    /// there is such a terminal. For tests; not in any protocol.
    #[doc(hidden)]
    pub fn input_held(&self, address: &str) -> Option<u64> {
        self.sessions.lock().unwrap().resolve(address, |_| true).ok().map(|t| t.input_held())
    }

    /// The id of the session called `name`, if there is one: for a
    /// transport that grants a role in a session someone names (an invite,
    /// the harness), never sent to a client.
    pub fn session_id(&self, name: &str) -> Option<u64> {
        self.sessions.lock().unwrap().named(name).map(|s| s.id)
    }

    pub(crate) fn status(&self) -> DaemonStatus {
        let mine = &self.config.build.build;
        let mut holders: Vec<HolderInfo> = self
            .holders
            .lock()
            .unwrap()
            .iter()
            .map(|l| HolderInfo { current: l.build() == mine && l.is_open(), ..l.holder_info() })
            .collect();
        holders.extend(self.unanswered.lock().unwrap().values().map(|u| HolderInfo {
            terminals: u32::try_from(u.terminals.len()).unwrap_or(u32::MAX),
            problem: u.info.problem.as_ref().map(|why| format!("it isn't answering ({why}); the daemon keeps trying")),
            ..u.info.clone()
        }));
        DaemonStatus {
            build: self.build_said(),
            pid: std::process::id(),
            holders,
            terminals: self.sessions.lock().unwrap().running().iter().map(|t| t.status()).collect(),
            lost: self.lost.lock().unwrap().clone(),
            ended: self.ended.lock().unwrap().clone(),
            left_alone: self.left_alone(),
            set_aside: self.set_aside(),
        }
    }

    /// Each kind of file it left alone, and why, its histories' and its
    /// chats' included.
    fn left_alone(&self) -> Vec<FileLeftAlone> {
        let mut left = self.left_alone.lock().unwrap().clone();
        left.extend(self.history.left_alone());
        left.extend(self.chat_relays.left_alone());
        left.into_iter().collect()
    }

    /// Each file it found damaged and set aside, of every kind it reads,
    /// and where its copy went: its own state files', its trust store's,
    /// its histories' and its chats'.
    fn set_aside(&self) -> Vec<FileSetAside> {
        let mut aside: Vec<FileSetAside> = self.identity.set_aside().into_iter().collect();
        aside.extend(self.set_aside.lock().unwrap().iter().cloned());
        aside.extend(self.history.set_aside());
        aside.extend(self.chat_relays.set_aside());
        aside
    }

    /// The limits in force (protocol 3, after `Status`): the memory guard,
    /// each holder's cap, and each terminal's, as its holder last said.
    pub(crate) async fn limits_status(&self) -> LimitsStatus {
        let links: Vec<Arc<Link>> = self.holders.lock().unwrap().clone();
        let mut holders: Vec<HolderLimits> = links
            .iter()
            .map(|l| HolderLimits { build: l.build().into(), pid: Some(l.hello.pid), cap: l.limits().map(|x| x.cap) })
            .collect();
        holders.extend(self.unanswered.lock().unwrap().values().map(|u| HolderLimits {
            build: u.info.build.clone(),
            pid: u.info.pid,
            cap: None,
        }));
        let all = self.sessions.lock().unwrap().running();
        let terminals = all
            .iter()
            .map(|s| {
                let mine = s.link().limits().and_then(|l| l.terminals.into_iter().find(|t| t.id == s.holder_id()));
                TerminalLimit { name: s.address(), hit: mine.as_ref().is_some_and(|t| t.hit), cap: mine.map(|t| t.cap) }
            })
            .collect();
        LimitsStatus { memory: self.memory_guard().await, holders, terminals }
    }
}
