//! The forwards the last daemon held, listened for again as this one
//! starts after a hand-over (or as this one carries on, its restart in
//! place failed): at the port each listened at, else at one the system
//! picks, said in the log. A machine no longer in this home's trust store
//! is left out.

use super::bound::{Wanted, bind};
use super::held::{Held, Listening};
use crate::state::SavedForward;
use crate::{Daemon, log};
use yori_net::PublicKey;

impl Daemon {
    /// Hold each of `saved` again, logging each that can't be.
    pub(crate) fn reopen_forwards(&self, saved: Vec<SavedForward>) {
        for forward in saved {
            if let Err(why) = self.reopen_forward(forward) {
                log!(self.config.log, "yori: a forward the last daemon held isn't held again: {why:#}");
            }
        }
    }

    fn reopen_forward(&self, saved: SavedForward) -> anyhow::Result<()> {
        let key = PublicKey::from_bytes(saved.key)?;
        if self.store(|t| t.machine(&key).is_none())? {
            anyhow::bail!("its machine isn't in this home any more");
        }
        let bound = bind(self.forwards.addresses(), Wanted::Preferably(saved.local))?;
        if bound.port != saved.local {
            log!(self.config.log, "yori: a forward listens at another port than before, as that one is taken");
        }
        let listening = Listening::new();
        let serving = self.serving((key, saved.port), bound.listeners, listening.clone());
        let held = self.forwards.hold((key, saved.port), Held { local: bound.port, listening, _serving: serving });
        held.map(drop).map_err(|_| anyhow::anyhow!("it is held already"))
    }
}
