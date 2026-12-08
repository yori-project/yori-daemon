//! What this home calls the devices of a chat: a chat
//! names its devices only by their keys, so each is shown by the name
//! this home gives that very key, beside its fingerprint, as member lists
//! show people. A name is a label, read from this machine's daemon: this
//! machine's own, the names its trust store gives the owners' devices and
//! the members, and the names of the machines this home dials, each by
//! the whole key (never by a fingerprint, which
//! another key could share). A device this home has no name for is shown
//! by its fingerprint alone.

use crate::chat::DeviceKey;
use crate::v17::Core;
use crate::{Client, Error, Fingerprint};
use std::collections::HashMap;

/// The names this home gives devices, by their keys.
#[derive(Debug, Clone)]
pub struct DeviceNames {
    /// This machine's own device: this home.
    this_home: DeviceKey,
    names: HashMap<DeviceKey, String>,
}

/// One device as this home shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceName {
    /// The name this home gives it, if any.
    pub name: Option<String>,
    /// Its device key's fingerprint, always shown beside the name.
    pub fingerprint: Fingerprint,
    /// It is this home's own device.
    pub you: bool,
}

impl DeviceNames {
    /// The names this home gives devices, asked of `here`, a client of
    /// this machine's own daemon. Only an owner reads its trust store and
    /// the machines its home dials: from inside a terminal someone else
    /// started (which acts as them) the daemon refuses, and those give no
    /// names.
    pub async fn of(here: &Client) -> Result<DeviceNames, Error> {
        let core = here.core.clone();
        here.runtime.run(async move { names(&core).await }).await?
    }

    /// Tests only: the names `named` gives, `this_home` this home's own
    /// device.
    #[cfg(feature = "test-hooks")]
    pub fn for_tests(this_home: DeviceKey, named: &[(DeviceKey, &str)]) -> DeviceNames {
        let names = named.iter().map(|(key, name)| (*key, name.to_string())).collect();
        DeviceNames { this_home, names }
    }

    /// This home's own device key.
    pub fn this_home(&self) -> DeviceKey {
        self.this_home
    }

    /// `device` as this home shows it.
    pub fn of_device(&self, device: &DeviceKey) -> DeviceName {
        let fingerprint = Fingerprint(yori_net::key::fingerprint(device).0);
        DeviceName { name: self.names.get(device).cloned(), fingerprint, you: *device == self.this_home }
    }
}

async fn names(core: &Core) -> Result<DeviceNames, Error> {
    let this_home = core.machine_key()?;
    let this_name = core.key().await?.name;
    let trusted = allowed(core.trusted_names().await)?.unwrap_or_default();
    let dialed = allowed(core.machines_as_kept().await)?.unwrap_or_default();
    let mut names = HashMap::new();
    // Later wins: what this machine's trust store calls someone over
    // what this home calls their machine, and this machine's own name.
    names.extend(dialed.into_iter().map(|machine| (machine.key, machine.name)).chain(trusted));
    names.insert(this_home, this_name);
    Ok(DeviceNames { this_home, names })
}

/// What the daemon answered, or `None` when it refused this caller.
fn allowed<T>(answer: Result<T, Error>) -> Result<Option<T>, Error> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(Error::Refused(_)) => Ok(None),
        Err(other) => Err(other),
    }
}
