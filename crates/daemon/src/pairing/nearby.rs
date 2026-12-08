//! The machines nearby: `Nearby` and `WatchNearby`, and this
//! machine announcing on the LAN while it listens.

use crate::{Conn, Credit, Daemon, Lane};
use anyhow::{Result, bail};
use std::net::SocketAddr;
use yori_net::nearby::Seen;
use yori_proto::{NearbyMachine, ServerMsg};

impl Daemon {
    /// `Nearby`: the machines announcing on the LAN.
    pub(crate) async fn nearby(&self, conn: &Conn) -> Result<Vec<NearbyMachine>> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can look for machines near it");
        }
        if !self.identity.settings().network.lan {
            bail!("this machine doesn't look for machines on the LAN: `lan = false` in config.toml");
        }
        let me = self.identity.key_info()?.fingerprint;
        let found = self.config.lan.browse(me).await?;
        Ok(found.into_iter().map(nearby_machine).collect())
    }

    /// `WatchNearby`: the machines announcing on the LAN, told on a
    /// channel of the watch's own as each is found and as it goes, answered
    /// once it looks. This daemon looks for as long as the watch lasts: until
    /// its channel is closed or its connection ends. A looking that ends by
    /// itself (what looks on the network stopped) is said to the watch
    /// (`NearbyEnded`), its last message; watched again, the daemon looks
    /// afresh. A connection may watch more than once (a client that ends a
    /// watch and begins another needn't wait for the first one's `Closed`);
    /// they share the one looking.
    pub(crate) async fn watch_nearby(&self, conn: &Conn, id: u64) -> Result<()> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can look for machines near it");
        }
        if !self.identity.settings().network.lan {
            bail!("this machine doesn't look for machines on the LAN: `lan = false` in config.toml");
        }
        let me = self.identity.key_info()?.fingerprint;
        conn.free_channel()?;
        let mut watch = self.config.lan.watch(me)?;
        let out = conn.out.clone();
        let task = move |channel| -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(async move {
                // Dropped with the channel, and the watch with it.
                while let Some(seen) = watch.next().await {
                    let msg = match seen {
                        Seen::Found(found) => ServerMsg::NearbyFound(nearby_machine(found)),
                        Seen::Gone(fingerprint) => ServerMsg::NearbyGone { fingerprint },
                    };
                    if out.send((channel, msg)).await.is_err() {
                        return;
                    }
                }
                // The looking ended by itself: said, so the watch is never
                // left open and silent. The client closes the channel.
                let _ = out.send((channel, ServerMsg::NearbyEnded { why: LOOKING_STOPPED.into() })).await;
            })
        };
        self.open_lane(conn, Credit::new(), Lane::Nearby, ServerMsg::WatchingNearby { id }, task).await?;
        Ok(())
    }

    /// Say on the LAN that this machine is here, while it listens at
    /// `bound` and may: never for a daemon listening on
    /// loopback alone, which nobody on a LAN could reach, but on the
    /// harness's LAN, which is on loopback.
    pub(crate) fn announce(&self, bound: &[SocketAddr]) {
        let lan = &self.config.lan;
        let reachable = lan.is_test() || bound.iter().any(|a| !a.ip().is_loopback());
        let record = match (bound.first(), self.identity.key_info()) {
            (Some(at), Ok(key))
                if reachable && self.identity.settings().network.announce && self.identity.settings().network.lan =>
            {
                Some(yori_net::nearby::Record {
                    name: key.name,
                    fingerprint: key.fingerprint,
                    port: at.port(),
                    // A key code's tag while someone waits on its invite: `yori
                    // join` without an address finds it so.
                    tag: self.waited_tag(),
                })
            }
            _ => None,
        };
        lan.announce(record);
    }
}

/// Why a watch of the machines nearby ended by itself (`NearbyEnded`).
const LOOKING_STOPPED: &str =
    "this machine stopped looking for machines on the network (what looks for it stopped): look again";

/// A machine found on the LAN, as a client is told it.
fn nearby_machine(n: yori_net::nearby::Nearby) -> NearbyMachine {
    NearbyMachine {
        name: n.record.name,
        fingerprint: n.record.fingerprint,
        addresses: n.addresses.iter().map(|a| a.to_string()).collect(),
        tag: n.record.tag,
    }
}
