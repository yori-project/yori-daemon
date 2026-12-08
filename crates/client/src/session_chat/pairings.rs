//! The devices a pairing of this client's let in: once the people on both
//! screens confirmed the same code, the machine paired is an owner of this one
//! (and with "both", this one of it), so in every session here. It is
//! remembered in the home's chat folder as let into every one, so this home's
//! client adds it to each session's chat it is in once it waits there.

use super::folder::sessions::let_in::{LetIn, let_in};
use crate::v17::Core;
use crate::{Error, Pairing, PairingEvent};
use std::path::PathBuf;

/// What one pairing of this client's says of who is let in here.
pub(crate) struct PairedLetIn {
    home: PathBuf,
    /// This machine's device key.
    machine: Result<[u8; 32], Error>,
    side: Side,
    /// The other machine's device key, and whether this one is let in on
    /// it too, by the code shown last.
    peer: Option<([u8; 32], bool)>,
}

/// Which end of a pairing this client is.
#[derive(Clone, Copy)]
enum Side {
    /// It opened the window: the machine that dials in is let in here.
    Window,
    /// It dialed: the other machine is let in here only with "both".
    Dial,
}

impl PairedLetIn {
    pub(crate) fn window(core: &Core) -> PairedLetIn {
        PairedLetIn::new(core, Side::Window)
    }

    pub(crate) fn dial(core: &Core) -> PairedLetIn {
        PairedLetIn::new(core, Side::Dial)
    }

    fn new(core: &Core, side: Side) -> PairedLetIn {
        PairedLetIn { home: core.chat_home().to_path_buf(), machine: core.machine_key(), side, peer: None }
    }

    /// What `event` says: the device to remember as let in, once a
    /// pairing that lets one in here ended paired.
    fn let_in_by(&mut self, event: &PairingEvent) -> Option<LetIn> {
        match event {
            PairingEvent::Code { peer, both, .. } => {
                self.peer = Some((peer.key, *both));
                None
            }
            PairingEvent::Paired { .. } => {
                let (peer, both) = self.peer.take()?;
                let let_in_here = matches!(self.side, Side::Window) || both;
                let machine = self.machine.as_ref().ok()?;
                let_in_here.then(|| LetIn::as_owner(*machine, peer))
            }
            _ => None,
        }
    }
}

impl Pairing {
    /// The next event; `None` once nothing more comes (after `Closed`).
    /// A machine paired that is an owner of this one now is remembered,
    /// before it is told, as let into this home's chats here; one that
    /// couldn't be is told after it, as a notice.
    pub async fn next(&mut self) -> Option<PairingEvent> {
        if let Some(notice) = self.chat_notice.take() {
            return Some(notice);
        }
        let event = self.next_told().await?;
        if let Some(paired) = self.chat.let_in_by(&event) {
            let home = self.chat.home.clone();
            let remembered =
                self._runtime.run(async move { tokio::task::spawn_blocking(move || let_in(&home, paired)).await });
            self.chat_notice = match remembered.await {
                Ok(Ok(Ok(()))) => None,
                Ok(Ok(Err(failure))) => Some(not_remembered(&failure.to_string())),
                _ => Some(not_remembered("this client stopped")),
            };
        }
        Some(event)
    }
}

fn not_remembered(why: &str) -> PairingEvent {
    PairingEvent::Notice(format!(
        "paired, but this client couldn't remember it for chat ({why}): the other machine waits in each \
         session's chat until an owner's device adds it"
    ))
}
