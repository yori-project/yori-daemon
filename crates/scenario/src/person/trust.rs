//! Who may connect to a machine: an owner trusting a
//! device there. Protocol people only, for now.

use super::Person;
use crate::client::{self, Reply};
use crate::machine::Machine;
use crate::wait::CHECK_TIMEOUT;
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, ServerMsg};

impl Person {
    /// Trust a new device, called `name`, as an owner of `machine` (as
    /// `yori trust add --device` does): its key is made for the step.
    /// Fails if refused.
    pub async fn trusts_a_device(&self, machine: &Machine, name: &str) -> Result<()> {
        self.step(format!("trusts a device called {name} on {}", machine.name()), async {
            if machine.name() != self.0.machine.name() {
                bail!("{self} is on {}, not {}", self.0.machine.name(), machine.name());
            }
            let key = *yori_net::DeviceKey::generate()?.public().as_bytes();
            self.trusts_key(key, name).await
        })
        .await
    }

    /// Trust `other`'s device key, by `other`'s name, as an owner of the
    /// machine they're on (as `yori trust add` does, which the SSH
    /// bootstrap runs), so someone at `other` may connect
    /// here across the network. Fails if refused.
    pub async fn trusts_the_machine(&self, other: &Machine) -> Result<()> {
        let here = self.0.machine.name().to_string();
        self.step(format!("trusts {}'s device key on {here}", other.name()), async {
            if other.name() == here {
                bail!("{here} needn't trust itself");
            }
            let key = *other.device_key()?.public().as_bytes();
            self.trusts_key(key, other.name()).await
        })
        .await
    }

    async fn trusts_key(&self, key: [u8; 32], name: &str) -> Result<()> {
        let c = self.protocol()?;
        self.begin_step();
        let ask = |id| ClientMsg::TrustAdd { id, key, name: name.into() };
        match c.request(ask, CHECK_TIMEOUT).await? {
            Some(Reply::Answer(answer)) if matches!(*answer, ServerMsg::Trusted { .. }) => Ok(()),
            Some(Reply::Error(e)) => bail!("{self} couldn't trust {name}: {e}"),
            Some(other) => bail!("{self} was answered {other:?} on trusting {name}"),
            None => bail!("{self} got no answer from the daemon within {}", client::secs(CHECK_TIMEOUT)),
        }
    }
}
