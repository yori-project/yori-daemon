//! What becomes of one sender's path through a link (S-133,
//! S-134): it dies while the rest of the link carries on, or it goes on
//! from a new flow, as when the machine it is on moves to another network
//! behind a router and the other end hears it from a new address.

use super::super::{FLOWS, Link, Shared, loopback};
use anyhow::{Result, bail};
use std::net::SocketAddr;

impl Link {
    /// The path of one sender dies, the rest of the link carrying on: what
    /// `sender` (a loopback address one end sends from) sends, and what is
    /// sent back to it, is cut from now on, as when a laptop's old network
    /// goes away while it reaches the machine by another. For good: a dead
    /// path never heals. At most [`FLOWS`] of them in a link.
    pub fn cuts_the_path_of(&self, sender: SocketAddr) -> Result<&Link> {
        let what = format!("cuts the path from {sender} (that sender's datagrams, both ways)");
        let result = (|| {
            loopback(sender)?;
            let mut dead = self.0.shared.dead.lock().unwrap();
            if dead.len() >= FLOWS && !dead.contains(&sender) {
                bail!("a link cuts at most {FLOWS} senders' paths");
            }
            dead.insert(sender);
            drop(dead);
            self.0.shared.retell();
            Ok(())
        })();
        self.noted(what, result)
    }

    /// What `sender` (a loopback address one end sends from) sends goes
    /// on from a new flow of the link's: the other end hears it from a new
    /// address from now on, and what it sends to the old one is lost, as
    /// when the machine `sender` is on moves to another network behind a
    /// router.
    pub fn gives_a_new_address_to(&self, sender: SocketAddr) -> Result<&Link> {
        let what = format!("passes what {sender} sends on from a new address (its network changes)");
        let result = loopback(sender).map(|()| self.0.shared.forget_flows_of(sender));
        self.noted(what, result)
    }
}

impl Shared {
    /// Forget `sender`'s flows: what it sends next makes new ones.
    fn forget_flows_of(&self, sender: SocketAddr) {
        for flows in &self.flows {
            if let Some(f) = flows.lock().unwrap().remove(&sender) {
                f.task.abort();
                if let Ok(at) = f.back.local_addr() {
                    self.own.remove(at);
                }
            }
        }
    }
}
