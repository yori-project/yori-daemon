//! A device named at the command line: by its name here,
//! or at least 8 hex digits of its fingerprint (spaces allowed), among
//! the devices waiting to be let into a chat or those in it. Anything
//! else, or what names several, is refused, listing those it could be.

use super::printed;
use yori_client::chat::DeviceKey;
use yori_client::picked::{Picked, picked};
use yori_client::session_chat::DeviceName;

/// The devices a name is looked for among.
#[derive(Clone, Copy)]
pub(super) enum Among {
    /// Those waiting to be let in.
    Waiting,
    /// Those in the chat.
    InChat,
    /// The one whose welcome waits for a person here.
    Offering,
}

impl Among {
    /// What none of them is said as, and how they are named in a list.
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Among::Waiting => ("no device waits to be let in", "waiting"),
            Among::InChat => ("no device is in the chat", "in the chat"),
            Among::Offering => ("no welcome waits for a person here", "offering a welcome"),
        }
    }
}

/// The device of `devices` that `typed` names.
pub(super) fn named_one(
    devices: &[DeviceKey],
    typed: &str,
    name_of: printed::NameOf<'_>,
    among: Among,
) -> Result<DeviceKey, String> {
    let names: Vec<(DeviceKey, DeviceName)> = devices.iter().map(|device| (*device, name_of(device))).collect();
    let listed = |found: Vec<&(DeviceKey, DeviceName)>| {
        found.into_iter().map(|(_, name)| printed::who(name)).collect::<Vec<_>>().join(", ")
    };
    let (none, which) = among.words();
    match picked(&names, typed, |(_, name)| name.name.as_deref(), |(_, name)| name.fingerprint.hex()) {
        Picked::One((device, _)) => Ok(*device),
        Picked::Nothing if names.is_empty() => Err(none.to_string()),
        Picked::Nothing => {
            Err(format!("no device {which} is {typed:?}: {which} are {}", listed(names.iter().collect())))
        }
        Picked::Several(found) => {
            Err(format!("{typed:?} names several devices {which}: {}; give more of a fingerprint", listed(found)))
        }
    }
}
