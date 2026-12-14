//! How a client reaches its daemon, and what it may choose of that.

use crate::Dials;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

/// How to reach a daemon: [`Client::connect_with`].
#[derive(Debug, Clone)]
pub struct Options {
    /// The daemon's home (`YORI_HOME`, by default `~/.yori`).
    pub home: PathBuf,
    /// The name this client is known by in sessions (default: `USER`).
    pub name: Option<String>,
    /// The `yori` that starts the daemon when none runs (default: looked
    /// for in `YORI_BIN`, `~/.local/bin/yori`, then the login shell's
    /// `PATH`).
    pub yori: Option<PathBuf>,
    /// The whole environment that `yori` is started with, `YORI_HOME`
    /// apart (default: this process's). Tests give a clean one, so a
    /// scratch daemon never finds the user manager or the real slice.
    pub env: Option<Vec<(OsString, OsString)>>,
    /// Bounds how many machines are dialed at once: every dial of another
    /// machine, the first and each one after its connection ended, waits for
    /// one of its permits, so the app's clients of many machines never dial
    /// more than it allows (default: unbounded).
    pub dialing: Option<Arc<tokio::sync::Semaphore>>,
    /// Whether, once the connection to this machine's daemon has ended
    /// and none comes back, the client starts one again (default: yes,
    /// once nobody has held the home for 2 s: it was stopped for good). `yori
    /// attach` says no: it may be an older build than the one a restart moves
    /// onto, so it only waits for that one. Starting one when none runs at all,
    /// as it connects, is the same either way.
    pub start_again: bool,
    /// What its dials of other machines say, and hear, of the process
    /// (default: nothing said, nothing heard).
    pub dials: Dials,
    /// The protocol majors it offers (default: every one this build
    /// speaks; tests: [`Options::offering_legacy_alone`]).
    pub(crate) offers: Offers,
    /// When dialing remote machines from a daemonless home
    /// ([`crate::Client::connect_home`]), the in-process home store.
    pub(crate) local_home: Option<Arc<crate::home::LocalHome>>,
}

impl Options {
    /// The daemon of `home`, everything else by default.
    pub fn new(home: impl Into<PathBuf>) -> Options {
        let dials = Dials::default();
        let (home, offers) = (home.into(), Offers::EveryMajor);
        Options {
            home,
            name: None,
            yori: None,
            env: None,
            dialing: None,
            start_again: true,
            dials,
            offers,
            local_home: None,
        }
    }

    /// Tests only: a client as 0.1.1's is, offering legacy alone: no
    /// preamble on this machine's socket, legacy's hello there, and to
    /// other machines legacy's protocol names (`yori`, and `yori-movable`
    /// where the connection can move).
    #[cfg(feature = "test-hooks")]
    pub fn offering_legacy_alone(mut self) -> Options {
        self.offers = Offers::LegacyAlone;
        self
    }

    /// The `yori` this client would start the daemon with, where it is
    /// found ([`Options::yori`], `YORI_BIN`, `~/.local/bin/yori`, the login
    /// shell's `PATH`): what the app runs `yori connect` with, so a terminal
    /// whose `PATH` lacks it still finds it.
    pub async fn find_yori(&self) -> Option<PathBuf> {
        crate::daemon::Daemon::new(self.home.clone(), self.yori.clone(), self.env.clone()).find_yori().await
    }
}

/// The protocol majors a client offers its daemon, and other machines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offers {
    /// Every major this build speaks: the preamble on this machine's
    /// socket, every major's protocol name over the network.
    EveryMajor,
    /// Legacy's alone, as 0.1.1's client does (tests).
    #[cfg(feature = "test-hooks")]
    LegacyAlone,
}

impl Offers {
    /// `dialer`, offering other machines these majors' protocol names.
    pub(crate) fn dialer(self, dialer: yori_net::quic::Dialer) -> yori_net::quic::Dialer {
        match self {
            Offers::EveryMajor => dialer,
            #[cfg(feature = "test-hooks")]
            Offers::LegacyAlone => dialer.offering_legacy(),
        }
    }
}
