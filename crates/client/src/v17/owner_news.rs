//! What a machine's daemon tells its owners by itself, right after its
//! `Welcome` and as it changes: the files it didn't read
//! ([`super::files_not_read`]), the latest release ([`super::release`]),
//! its home relay ([`super::home_relay`]) and, on this machine, whether
//! it goes direct ([`super::direct_paths`]) and the forwards it holds
//! ([`super::forwards`]). Kept here as it was told,
//! but the files, which go with the connection that said them
//! ([`super::said`]).

use super::Core;
use super::link::Link;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use yori_proto::ServerMsg;
use yori_proto::relay::HomeRelay;

/// What the daemon told last.
pub(super) struct OwnerNews {
    pub latest_release: watch::Sender<Option<String>>,
    /// Its home relay, or why it has none: `None` until it tells.
    pub home_relay: Mutex<Option<Result<HomeRelay, yori_proto::relay::NoRelay>>>,
    /// Whether it goes direct: on until it says otherwise.
    pub direct_paths: watch::Sender<crate::DirectPaths>,
    /// The forwards it holds: `None` until it tells them.
    pub forwards: watch::Sender<Option<Vec<crate::forwards::Forward>>>,
}

impl Default for OwnerNews {
    fn default() -> OwnerNews {
        OwnerNews {
            latest_release: watch::channel(None).0,
            home_relay: Mutex::new(None),
            direct_paths: watch::channel(crate::DirectPaths::On).0,
            forwards: watch::channel(None).0,
        }
    }
}

impl Core {
    /// Keep what `msg`, from `link`, tells this client as an owner, if it
    /// does.
    pub(super) fn told_as_an_owner(self: &Arc<Self>, link: &Arc<Link>, msg: &ServerMsg) {
        self.told_of_a_release(msg);
        self.told_its_home_relay(msg);
        self.told_its_direct_paths(msg);
        self.told_of_forwards(msg);
        self.told_files_not_read(link, msg);
    }
}
