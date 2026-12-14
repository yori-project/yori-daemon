//! Daemonless-home helpers on [`Core`]: opening an in-process home and
//! inspecting whether a client is backed by one.

use super::{Core, Way};
use crate::{Error, Options};
use std::sync::Arc;

impl Core {
    /// Open a daemonless home in-process (`options.home`), waking `reread`
    /// whenever the home's trust store changes.
    pub async fn connect_home(options: Options) -> Result<(Arc<Core>, tokio::task::JoinHandle<()>), Error> {
        let user_name = options.name.clone().unwrap_or_else(super::default_name);
        let home = crate::home::LocalHome::open(options.home.clone(), options.dials.clone(), user_name)?;
        let changed = home.changed_notify();
        let core = Arc::new(Core::new(options, Way::Home(home)));
        let reread = core.reread();
        let task = tokio::spawn(async move {
            loop {
                changed.notified().await;
                reread.notify_one();
            }
        });
        Ok((core, task))
    }

    /// Whether this client is backed by a daemonless home.
    pub fn is_daemonless(&self) -> bool {
        matches!(self.way, Way::Home(_))
    }

    /// The in-process daemonless home when this client itself is one.
    pub(crate) fn home_way(&self) -> Option<Arc<crate::home::LocalHome>> {
        match &self.way {
            Way::Home(home) => Some(home.clone()),
            _ => None,
        }
    }

    /// The in-process daemonless home attached to this client (either as its
    /// own way or inherited by a remote client).
    pub(crate) fn local_home(&self) -> Option<Arc<crate::home::LocalHome>> {
        self.local_home.clone()
    }

    /// This home's base32 device public key (`yori key`).
    pub fn device_key(&self) -> Result<String, Error> {
        if let Some(home) = &self.local_home {
            return Ok(home.public_key_string());
        }
        let key = yori_net::key::load(self.daemon.home()).map_err(|e| Error::NoDaemon(format!("{e:#}")))?;
        Ok(key.public().to_string())
    }
}
