//! How a daemon runs: where it starts its holders, its home and socket, the
//! places its file requests and puts use, and the limits its terminals run
//! under.

use crate::chat_relay::{self, ChatBounds};
use crate::log::Log;
use crate::{files, holder, link, platform};
use std::path::{Path, PathBuf};
use std::time::Duration;
use yori_proto::keeping::FileKind;
use yori_proto::{self as proto, BuildInfo};

/// Where a daemon starts its holders.
#[derive(Debug, Clone)]
pub enum Launch {
    /// Inside this process: on sockets under the home when there is one
    /// (tests use this to stop a daemon and start another that adopts the
    /// holders), over in-memory streams otherwise.
    InProcess,
    /// `YORI_HOME/builds/<build>/yori holder --home … --build …` (the
    /// build's private copy of its binary, [`holder::builds`]), in its own
    /// session, so it outlives the daemon. `exe` is the daemon's own
    /// binary: a missing or damaged copy is made again from it, if it is
    /// still the daemon's build.
    Process { exe: PathBuf },
}

/// How a daemon runs.
#[derive(Debug, Clone)]
pub struct Config {
    /// `YORI_HOME`: holders and saved state live here. `None`: nothing
    /// outlives the daemon (in-process daemons in tests).
    pub home: Option<PathBuf>,
    /// The daemon's socket, removed when it hands over.
    pub socket: Option<PathBuf>,
    /// Which build this daemon is: its holders are this build's.
    pub build: BuildInfo,
    /// Where it starts its holders.
    pub launch: Launch,
    /// The limits its terminals run under.
    pub limits: Limits,
    /// Where it logs, and so do the holders it runs in this process:
    /// stderr by default.
    pub log: Log,
    /// Tests only: how long each `Watch` this daemon sends a holder waits
    /// first, to widen the gap before it watches. Zero for `yori`.
    #[doc(hidden)]
    pub watch_delay: Duration,
    /// Tests only: an explicitly validated shell for separately spawned holders.
    #[cfg(feature = "test-hooks")]
    pub holder_shell: Option<PathBuf>,
    /// Tests only: no screen can be made for any terminal it adopts, as if
    /// the terminal library had failed, so it shows none of them.
    #[cfg(feature = "test-hooks")]
    pub no_screens: bool,
    /// Tests only: a starting daemon stops here, once every holder has
    /// been tried and before it prunes the exited screens, until let go.
    #[cfg(feature = "test-hooks")]
    pub before_pruning: Option<std::sync::Arc<crate::test_hooks::holds::HoldEnded>>,
    /// Tests only: the terminals' records and the sessions are written
    /// only where the daemon waits for the write, never behind a change, so
    /// a test sees what those writes alone leave.
    #[cfg(feature = "test-hooks")]
    pub only_awaited_writes: bool,
    /// Tests only: how long a call from a terminal being started, and a
    /// hand-over, wait for starts in flight to settle, in place of the
    /// daemon's own bounds.
    #[cfg(feature = "test-hooks")]
    pub starts_settle_within: Option<Duration>,
    /// Tests only: how many ended terminals' tokens it keeps, in place of
    /// the daemon's own bound.
    #[cfg(feature = "test-hooks")]
    pub ended_tokens_at_most: Option<usize>,
    /// Tests only: how many reads of a legacy holder's program's own
    /// environment, as its terminal is taken over with no record, read as
    /// none, as a program's in the middle of an exec does.
    #[cfg(feature = "test-hooks")]
    pub program_reads_missed: usize,
    /// Tests only: its pairing dials offer these protocol names alone, as
    /// a daemon of another release's do (`yori-pair` alone: 0.1.1's).
    #[cfg(feature = "test-hooks")]
    pub pairing_offers: Option<&'static [&'static [u8]]>,
    /// Where file requests and execs start, and where puts go.
    pub places: Places,
    /// The kinds of file in its home that clients keep (the chat
    /// folder's), which it never opens: a hand-over checks the successor
    /// reads them too.
    pub clients_files: Vec<FileKind>,
    /// Where its device key, trust store and `config.toml` are kept when
    /// it has no `home` (the scenario harness's in-process machines, whose
    /// state outlives nothing but whose identity and settings are on disk
    /// in their scratch home). Ignored when `home` is set: they are there.
    pub identity: Option<PathBuf>,
    /// Listen on ports the OS picks ([`ANY_PORT_VAR`]): the harness and
    /// tests only.
    pub any_port: bool,
    /// Where its forwards listen: this device's loopback, `127.0.0.1` and
    /// `::1`; another loopback address alone for tests only
    /// ([`yori_proto::test_started::FORWARD_ADDRESS_VAR`]).
    pub forward_addresses: Vec<std::net::IpAddr>,
    /// How much its chat relay holds: [`ChatBounds::Small`] for tests
    /// only ([`chat_relay::CHAT_BOUNDS_VAR`]).
    pub chat_bounds: ChatBounds,
    /// Where it announces itself and looks for machines nearby: nowhere by
    /// default; `yori daemon` uses mDNS, or the harness's LAN when
    /// [`yori_net::nearby::TEST_LAN_VAR`] is set.
    pub lan: yori_net::nearby::Lan,
    /// The least time between two pairing attempts from one source address
    /// (`pair_spacing` in [`proto::timers`]). Tests set
    /// their own.
    pub pair_spacing: Duration,
    /// How long the people have to compare a pairing's codes and answer
    /// ([`yori_net::pair::people_time`]). Tests set their
    /// own.
    pub pair_answer_time: Duration,
    /// How many pairing attempts may reach the exchange and show no code. Tests
    /// set their own.
    #[doc(hidden)]
    pub pair_unfinished: PairUnfinished,
    /// How long a `yori-pair` connection read while an invite is live has
    /// to open its stream and say `Hello`: `pair_hello_wait` in
    /// [`proto::timers`] (3 s). Tests that say `Hello` late on purpose
    /// lengthen it, so a loaded machine can't make them late past it;
    /// never shorter.
    #[doc(hidden)]
    pub pair_hello_wait: Duration,
    /// The longest it waits, letting go of the network, for the closes of
    /// its connections from other machines to go out
    /// (`let_go_wait` in [`proto::timers`]). The wait ends as soon as they have, so
    /// a test that the closes go out before the process ends lengthens it,
    /// and a loaded machine can't end the wait first; never shorter.
    #[doc(hidden)]
    pub let_go_wait: Duration,
    /// Its service manager started it (`yori daemon --service`: the user
    /// unit or launch agent `yori connect` writes), so it restarts in
    /// place: `HandoverInPlace` makes it exec the next build in its own
    /// process, which the manager keeps tracking. Any other daemon hands over
    /// and exits, as `Handover`.
    pub service: bool,
    /// The `yori` it updates this machine with (`Update`): the binary it was
    /// started from. `None` (an in-process daemon, or none with a home):
    /// `Update` is refused.
    pub updater: Option<PathBuf>,
    /// How long an ask to drive waits for the driver's answer before it
    /// ends unanswered (`ask_wait` in [`proto::timers`]:
    /// 120 s, shorter on the short timers). A test of asks ending sets its
    /// own.
    #[doc(hidden)]
    pub ask_wait: Duration,
    /// How long a holder it connects to has to say hello
    /// (`holder_hello_wait` in [`proto::timers`], 5 s).
    /// Tests that hold a connection to a holder open on purpose, to keep
    /// the daemon reaching it again, lengthen it, so a loaded machine
    /// can't make it unreachable first; never shorter.
    #[doc(hidden)]
    pub holder_hello_wait: Duration,
    /// What the system says of its networks, the process's own, for its
    /// listener and dialers: `yori daemon` makes it; `None` (tests, in-process
    /// daemons) leaves them to look every few seconds.
    pub networks: Option<yori_net::relay::SystemNetworks>,
    /// Hosted regional relays probed by latency when `network.relay` is left
    /// at the default. Empty for in-process and test daemons so tests never
    /// contact external relays unless they opt in.
    pub hosted_relays: Vec<yori_net::relay::RelayAddress>,
}

/// Where the daemon's file requests and puts find things. Tests and in-process
/// machines point both at scratch folders.
#[derive(Debug, Clone)]
pub struct Places {
    /// The user's home: relative paths (and an exec's folder) start here.
    pub home: PathBuf,
    /// The folder puts go under (`<put>/yori-<uid>/put/<terminal id>/`):
    /// [`PUT_BASE_VAR`] when it is set (tests), else the daemon's
    /// `XDG_RUNTIME_DIR` when it is set and private, else its `TMPDIR`,
    /// else `/tmp`.
    pub put: PathBuf,
}

/// Puts go under this folder (absolute) instead of the runtime folder.
/// Any daemon honours it, a production one too, with the checks every
/// put base gets (this user's or root's, and nobody else may write to it
/// unless it is sticky: `files::put_folder`). It is there for tests: the
/// CLI tests and the scenario machines set it to a folder in their scratch
/// home, so no test makes, or looks for, anything in the real
/// `XDG_RUNTIME_DIR`, which a machine's daemon still needs for its systemd
/// user manager.
pub use yori_proto::test_started::PUT_BASE_VAR;

pub use yori_proto::test_started::ANY_PORT_VAR;

/// This device's loopback addresses, where forwards listen.
pub const LOOPBACK: [std::net::IpAddr; 2] =
    [std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)];

/// What the log says of a daemon on the short timers
/// ([`proto::timers::SWITCH_VAR`]).
pub(crate) const SHORT_TIMERS_NOTE: &str =
    "YORI_TEST_TIMERS=short is set: this daemon runs on the short timers (for tests only)";

/// What the log and `yori net` say of a daemon running with [`ANY_PORT_VAR`].
pub(crate) const ANY_PORT_NOTE: &str =
    "YORI_TEST_ANY_PORT is set: this daemon listens on ports the OS picks, not network.port (for tests only)";

/// Set (to anything) by a test for every `yori daemon` it starts, and by
/// nothing else: only a daemon it is set for takes the other settings for
/// tests ([`ANY_PORT_VAR`], [`chat_relay::CHAT_BOUNDS_VAR`],
/// [`proto::timers::SWITCH_VAR`], [`yori_net::nearby::TEST_LAN_VAR`]).
pub use yori_proto::test_started::TEST_STARTED_VAR;

/// Set (to anything) by a test for a `yori daemon` it starts with a piped
/// stdin: a daemon it marked ([`TEST_STARTED_VAR`]) holds before it says it
/// listens, and before it restarts in place, each time until a line comes
/// on its stdin, or it ends.
pub const HOLDS_VAR: &str = "YORI_TEST_HOLDS";

/// What the log says of a daemon on the harness's LAN.
const TEST_LAN_NOTE: &str =
    "YORI_TEST_LAN is set: this daemon announces and looks for machines on the harness's LAN alone (for tests only)";

/// What the log says of a daemon whose forwards listen elsewhere than this
/// device's loopback.
const FORWARD_ADDRESS_NOTE: &str = "YORI_TEST_FORWARD_ADDRESS is set: this daemon's forwards listen at that loopback \
                                    address alone (for tests only)";

/// What a daemon started with `config` says, once it listens, of each
/// setting it runs on that is for tests only.
pub(crate) fn for_tests_said(config: &Config) -> impl Iterator<Item = String> {
    let settings = [
        (config.any_port, ANY_PORT_NOTE),
        (proto::timers::get().is_short(), SHORT_TIMERS_NOTE),
        (config.chat_bounds == ChatBounds::Small, chat_relay::SMALL_CHAT_BOUNDS_NOTE),
        (config.lan.is_test(), TEST_LAN_NOTE),
        (config.forward_addresses != LOOPBACK, FORWARD_ADDRESS_NOTE),
    ];
    settings.into_iter().filter(|(set, _)| *set).map(|(_, note)| note.to_string())
}

impl Places {
    /// From this process's environment: `HOME`, and for puts
    /// [`PUT_BASE_VAR`], `XDG_RUNTIME_DIR` and `TMPDIR`.
    pub fn from_env() -> Places {
        let put = put_override().unwrap_or_else(|| files::put_base(env_path("XDG_RUNTIME_DIR"), env_path("TMPDIR")));
        Places { home: home_from_env(), put }
    }

    /// For an in-process daemon (tests and the scenario harness only): as
    /// [`Places::from_env`], but puts never go to the runtime folder:
    /// [`PUT_BASE_VAR`], else the daemon's home (a scratch one), else
    /// `TMPDIR`, else `/tmp`.
    pub fn in_process(home: Option<&Path>) -> Places {
        let put = put_override()
            .or_else(|| home.map(Path::to_path_buf))
            .unwrap_or_else(|| files::put_base(None, env_path("TMPDIR")));
        Places { home: home_from_env(), put }
    }
}

/// An environment variable naming a path, if it is set and not empty.
fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn home_from_env() -> PathBuf {
    env_path("HOME").unwrap_or_else(|| PathBuf::from("/"))
}

/// [`PUT_BASE_VAR`], if it names an absolute path.
fn put_override() -> Option<PathBuf> {
    env_path(PUT_BASE_VAR).filter(|p| p.is_absolute())
}

impl Config {
    /// A daemon of `build` with its home (and socket) in `home`, holders
    /// started by `launch`, with the default
    /// process cap and no systemd user manager (`yori daemon` looks for
    /// one: [`Limits::from_env`]). An in-process daemon's puts never go to
    /// the runtime folder ([`Places::in_process`]). An in-process daemon
    /// is a test's or the scenario harness's, so it runs this process on
    /// the short timers ([`proto::timers::use_short`]). `clients_files`
    /// are the kinds of file clients keep in its home
    /// ([`Config::clients_files`]): every caller says them, so no daemon
    /// hands over without checking them by mistake.
    pub fn new(
        home: Option<PathBuf>,
        socket: Option<PathBuf>,
        build: BuildInfo,
        launch: Launch,
        clients_files: Vec<FileKind>,
    ) -> Config {
        let places = match launch {
            Launch::InProcess => {
                proto::timers::use_short();
                Places::in_process(home.as_deref())
            }
            Launch::Process { .. } => Places::from_env(),
        };
        Config {
            home,
            socket,
            build,
            launch,
            limits: Limits::default(),
            log: Log::stderr(),
            watch_delay: Duration::ZERO,
            #[cfg(feature = "test-hooks")]
            holder_shell: None,
            #[cfg(feature = "test-hooks")]
            no_screens: false,
            #[cfg(feature = "test-hooks")]
            before_pruning: None,
            #[cfg(feature = "test-hooks")]
            only_awaited_writes: false,
            #[cfg(feature = "test-hooks")]
            starts_settle_within: None,
            #[cfg(feature = "test-hooks")]
            ended_tokens_at_most: None,
            #[cfg(feature = "test-hooks")]
            program_reads_missed: 0,
            #[cfg(feature = "test-hooks")]
            pairing_offers: None,
            places,
            clients_files,
            identity: None,
            any_port: false,
            forward_addresses: LOOPBACK.into(),
            chat_bounds: ChatBounds::Real,
            lan: yori_net::nearby::Lan::off(),
            pair_spacing: proto::timers::get().pair_spacing,
            pair_answer_time: yori_net::pair::people_time(),
            pair_unfinished: PairUnfinished::default(),
            pair_hello_wait: proto::timers::get().pair_hello_wait,
            let_go_wait: proto::timers::get().let_go_wait,
            service: false,
            updater: None,
            ask_wait: proto::timers::get().ask_wait,
            holder_hello_wait: link::hello_wait(),
            networks: None,
            hosted_relays: Vec::new(),
        }
    }
}

/// The limits a daemon's terminals run under ([`platform::limits`]).
#[derive(Debug, Clone)]
pub struct Limits {
    /// Each terminal's process cap: [`platform::limits::PROCESS_CAP`].
    /// Tests set a tiny one; it can only be lowered.
    pub process_cap: u32,
    /// The systemd user manager holder processes are started in scopes
    /// with (and whose slice gets the memory guard), or why there is none.
    pub systemd: std::result::Result<platform::limits::Systemd, String>,
    /// Counts the user's processes and threads, for the fallback: a user
    /// already near the cap gets none ([`platform::limits::rlimit_cap`]).
    /// Tests give a count, for this daemon and the holders in its process
    /// (holder processes count for themselves).
    pub user_tasks: holder::Tasks,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            process_cap: platform::limits::PROCESS_CAP,
            systemd: Err("this daemon wasn't given a systemd user manager".into()),
            user_tasks: platform::limits::user_tasks,
        }
    }
}

impl Limits {
    /// The default cap, and the user manager this process's environment
    /// reaches, if any (`yori daemon`).
    pub fn from_env() -> Limits {
        Limits { systemd: platform::limits::Systemd::from_env(), ..Limits::default() }
    }
}

/// The most pairing attempts that may reach the exchange and show no code,
/// in one window: from one address, after which it is turned away, and in
/// all, which closes the window.
#[derive(Clone, Copy, Debug)]
pub struct PairUnfinished {
    pub from_one: u32,
    pub in_all: u32,
}

impl Default for PairUnfinished {
    fn default() -> PairUnfinished {
        PairUnfinished { from_one: 3, in_all: 10 }
    }
}
