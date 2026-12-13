//! Where a machine can be reached directly, as the run's network says: the
//! addresses its daemon tells the machines that reach it through a relay, so
//! they can go direct. A run's machines are all on loopback, where any could
//! reach any; so each tells only what its file lists
//! ([`yori_net::relay::TEST_ADDRESSES_VAR`]), which is nothing until a scenario
//! says a link joins it to another.

use super::Machine;
use crate::net::Link;
use anyhow::{Context as _, Result, bail};
use std::ffi::OsString;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

/// The environment of a daemon on the run's network, whose home is
/// `home`: its endpoint on a port the OS picks, the
/// addresses it tells only those its file lists, and its forwards at
/// [`forwards_listen_at`].
pub(super) fn on_the_runs_network(home: &Path) -> Vec<(&'static str, OsString)> {
    let mut env = vec![
        (yori_proto::test_started::ANY_PORT_VAR, "1".into()),
        (yori_net::relay::TEST_ADDRESSES_VAR, reachable_at(home).into_os_string()),
    ];
    env.push((yori_proto::test_started::FORWARD_ADDRESS_VAR, forwards_listen_at().to_string().into()));
    env
}

/// Where a run's daemons listen for their forwards, that address alone: a
/// loopback address of their own on Linux (`127.0.0.2`), so a machine's
/// port is free there as it would be on a device of its own, while its
/// servers listen at `127.0.0.1` and `::1`, which every machine of the run
/// shares. Elsewhere, where `127.0.0.1` is the only IPv4 loopback address,
/// there: a server at `::1` leaves its port free for a forward.
pub fn forwards_listen_at() -> Ipv4Addr {
    match cfg!(target_os = "linux") {
        true => Ipv4Addr::new(127, 0, 0, 2),
        false => Ipv4Addr::LOCALHOST,
    }
}

/// The environment of a client process (`yori`, the app) on a machine
/// whose home is `home`: it tells no address of its own (a file never
/// written), as a run's machines are all on loopback, where a dialer's
/// place would otherwise bind a socket on every address of the host's own
/// networks and tell it, reaching the other machines around the run's
/// network. It learns the other end's
/// address from its pings, as it always did.
pub fn a_client_on_loopback(home: &Path) -> (&'static str, OsString) {
    (yori_net::relay::TEST_ADDRESSES_VAR, home.join("client-tells-nothing").into_os_string())
}

/// The file a machine's daemon reads the addresses it tells from.
fn reachable_at(home: &Path) -> PathBuf {
    home.join("reachable-at")
}

impl Machine {
    /// From now on its daemon tells the machines that reach it through a
    /// relay that it can be reached at its address on `link`, as a
    /// network that comes to join them would let them.
    pub async fn can_be_reached_on(&self, link: &Link) -> Result<()> {
        let telling = async {
            // The link passes what reaches this machine on to where its
            // daemon listens.
            if self.learns_its_endpoint().await?.is_none() {
                bail!("{} listens nowhere, so nothing can reach it on a link", self.name());
            }
            write_reachable_at(self.home(), link.address_of(self)?).await
        };
        let [a, b] = link.ends();
        let what = format!("can be reached directly on the link {a} ↔ {b} from now on");
        self.0.steps.record(self.name(), what, telling).await
    }

    /// It moves to another network: its daemon, which reaches what it
    /// reaches across `way` from its end `end`, goes on from a new address
    /// there, and its own addresses are new (its address at `end`, which
    /// nothing reaches).
    pub async fn moves_to_another_network(&self, way: &Link, end: &str) -> Result<()> {
        let moving = async {
            let Some(sends_from) = self.learns_its_endpoint().await? else {
                bail!("{} listens nowhere, so it sends from nowhere", self.name());
            };
            write_reachable_at(self.home(), way.address_of(end)?).await?;
            way.gives_a_new_address_to(sends_from)?;
            Ok(())
        };
        self.0.steps.record(self.name(), "moves to another network".to_string(), moving).await
    }
}

/// The addresses a daemon whose home is `home` tells are `at` from now on.
async fn write_reachable_at(home: &Path, at: std::net::SocketAddr) -> Result<()> {
    let file = reachable_at(home);
    let fresh = file.with_extension("new");
    tokio::fs::write(&fresh, at.to_string()).await.with_context(|| format!("writing {}", fresh.display()))?;
    tokio::fs::rename(&fresh, &file).await.with_context(|| format!("writing {}", file.display()))
}
