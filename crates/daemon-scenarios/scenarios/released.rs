//! Beside a published release: a relay and the machines
//! that reach it are released apart, so each must keep working with the
//! other's last release. This build's machines run against release
//! 0.4.38's relay, fetched and checked with the release key built in. A
//! released daemon through this build's relay is the relay's own test now.

use crate::Released;
use crate::prelude::*;

/// The release this build must keep working with: the last before the
/// relay was untangled from the daemon.
const RELEASE: &str = "0.4.38";

/// S-137: a relay and a machine of different releases work together: this build's machines pass packets through a released relay, and a released daemon dials through this build's relay.
#[scenario(id = "S-137", tags = ["network", "released", "protocol"])]
async fn this_builds_machines_pass_packets_through_a_released_relay(w: &mut World) -> Result<()> {
    let released = Released::fetched(RELEASE).await?;
    let relay = released.relay(w).await?;
    relay.passes_packets_between_machines_of_this_build(w).await
}
