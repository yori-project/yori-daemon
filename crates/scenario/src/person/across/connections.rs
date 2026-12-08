//! What `yori net` on a person's machine lists of the connections from another
//! machine: one made across the network, the ones open now, and those closed
//! since.

use crate::client::{self, Reply};
use crate::machine::Machine;
use crate::person::Person;
use crate::wait::{CHECK_TIMEOUT, Expect};
use anyhow::{Result, anyhow, bail};
use yori_proto::ClientMsg;

impl Person {
    /// Their machine's `yori net` lists a connection from `from` across the
    /// network: by the key `from`'s daemon made (its fingerprint), under
    /// the name it is trusted by here, as an owner of this machine, from a
    /// loopback address.
    pub fn sees_connected_from(&self, from: &Machine) -> Expect<'_> {
        let what = format!("sees a connection from {} in `yori net`", from.name());
        let from = from.clone();
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.protocol()?;
            let fingerprint = from.device_key()?.public().fingerprint();
            let connected = || async {
                let asked = match c.request(|id| ClientMsg::Net { id }, CHECK_TIMEOUT).await {
                    Ok(asked) => asked,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(Reply::Answer(a)) = asked
                    && let yori_proto::ServerMsg::Net { net, .. } = *a
                {
                    return match net.connections.iter().find(|n| n.fingerprint == fingerprint) {
                        Some(n) if n.owner && n.name == from.name() => Ok(Ok(n.address.clone())),
                        _ => Err(format!("{:?}", net.connections)),
                    };
                }
                Err(String::new())
            };
            match crate::wait::poll(within, connected).await {
                Ok(address) => {
                    let at: std::net::SocketAddr = address?.parse()?;
                    if !at.ip().is_loopback() {
                        bail!("{} is connected from {at}, which isn't loopback", from.name());
                    }
                    Ok(())
                }
                Err(last) => Err(anyhow!("expected: {self} {what}\nthe last connections listed: {last}")),
            }
        })
    }

    /// The connections from `from` (by the key `from`'s daemon made) that
    /// their machine's `yori net` lists now, by where each comes from: at
    /// least one, or the step fails.
    pub async fn connections_from(&self, from: &Machine) -> Result<Vec<String>> {
        let what = format!("notes the connections from {} in `yori net`", from.name());
        let from = from.clone();
        self.step(what, async move {
            let c = self.protocol()?;
            let fingerprint = from.device_key()?.public().fingerprint();
            match c.request(|id| ClientMsg::Net { id }, CHECK_TIMEOUT).await? {
                Some(Reply::Answer(a)) => match *a {
                    yori_proto::ServerMsg::Net { net, .. } => {
                        let at: Vec<String> = net
                            .connections
                            .iter()
                            .filter(|n| n.fingerprint == fingerprint)
                            .map(|n| n.address.clone())
                            .collect();
                        if at.is_empty() {
                            bail!("no connection from {} is listed: {:?}", from.name(), net.connections);
                        }
                        Ok(at)
                    }
                    other => bail!("`Net` was answered {other:?}"),
                },
                other => bail!("`Net` wasn't answered: {other:?}"),
            }
        })
        .await
    }

    /// Their machine's `yori net` lists none of `connections` from `from`
    /// any more (as [`Person::connections_from`] noted them): those are
    /// closed, whatever else from it is still connected.
    pub fn sees_closed(&self, from: &Machine, connections: &[String]) -> Expect<'_> {
        let what = format!("sees {} connection(s) from {} gone from `yori net`", connections.len(), from.name());
        let (from, connections) = (from.clone(), connections.to_vec());
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.protocol()?;
            let fingerprint = from.device_key()?.public().fingerprint();
            let closed = || async {
                let asked = match c.request(|id| ClientMsg::Net { id }, CHECK_TIMEOUT).await {
                    Ok(asked) => asked,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(Reply::Answer(a)) = asked
                    && let yori_proto::ServerMsg::Net { net, .. } = *a
                {
                    let open = net
                        .connections
                        .iter()
                        .any(|n| n.fingerprint == fingerprint && connections.contains(&n.address));
                    if !open {
                        return Ok(Ok(()));
                    }
                    return Err(format!("{:?}", net.connections));
                }
                Err(String::new())
            };
            match crate::wait::poll(within, closed).await {
                Ok(closed) => closed,
                Err(last) => {
                    Err(anyhow!("expected: {self} {what}\nstill not so after {}; listed: {last}", client::secs(within)))
                }
            }
        })
    }
}
