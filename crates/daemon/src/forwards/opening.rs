//! Opening a forward: the machine found in this home's trust store, its
//! port here bound, and the machine's port tried once over its forward
//! connection, so a forward that can't work is refused in the daemon's
//! words before anything is served here; then served.

use super::bound::{Wanted, bind};
use super::held::{Held, Holding, Listening};
use crate::{Daemon, log};
use anyhow::{Result, anyhow, bail};
use yori_net::PublicKey;
use yori_net::quic::forward::{NotOpened, Refusal};
use yori_net::quic::{ALPN_FORWARD_1, Connection, Dialer, Ended};
use yori_relay_client::Dialed;

impl Daemon {
    /// `Forward`: forward `port` on the machine `who` names, listening
    /// here as `local` says, and why it listens at another port than the
    /// machine's when it does unasked. One held already is given as it
    /// is, unless `local` names another port.
    pub(super) async fn open_forward(
        &self,
        who: &str,
        port: u16,
        local: Option<u16>,
    ) -> Result<(Holding, Option<String>)> {
        let (key, name) = self.forwarded_machine(who)?;
        if let Some(held) = self.forwards.find((key, port)) {
            return held_already(held, &name, local);
        }
        let bound = bind(self.forwards.addresses(), local.map_or(Wanted::Preferably(port), Wanted::Exactly))?;
        if let Err(why) = self.try_port(key, &name, port).await {
            self.forwards.close_if_unused(key);
            return Err(why);
        }
        let listening = Listening::new();
        let serving = self.serving((key, port), bound.listeners, listening.clone());
        let held = self.forwards.hold((key, port), Held { local: bound.port, listening, _serving: serving });
        let held = match held {
            Ok(held) => held,
            // Opened by another request meanwhile: answered as one held
            // already is, never with why this one would have listened
            // elsewhere (its port taken by that one).
            Err(already) => return held_already(already, &name, local),
        };
        log!(self.config.log, "yori: a forward opened, {} held", self.forwards.held().len());
        Ok((held, bound.elsewhere))
    }

    /// The key and name of the machine `who` names, as this home dials it.
    pub(super) fn forwarded_machine(&self, who: &str) -> Result<(PublicKey, String)> {
        let key = self.store(|t| t.find_machine(who))??;
        let name = self.store(|t| t.machine(&key).map(|m| m.name.clone()))?;
        Ok((key, name.ok_or_else(|| anyhow!("no machine is called {who:?}"))?))
    }

    /// Whether something listens at `port` on the machine: a TCP
    /// connection tried there, as every connection the forward carries
    /// will be, and ended as a client with nothing to say ends one, so its
    /// server sees an ordinary close, never a reset; the answer comes as
    /// soon as the machine took it.
    async fn try_port(&self, key: PublicKey, name: &str, port: u16) -> Result<()> {
        let connection = self.forwards.to_machine(key).connection(|| self.dial_forward(key)).await;
        let connection = connection.map_err(|why| anyhow!("{why}"))?;
        let mut stream = connection.open_forward(port).await.map_err(|e| not_opened(name, port, e))?;
        stream.answered().await.map_err(|e| not_opened(name, port, e))?;
        tokio::spawn(stream.hang_up());
        Ok(())
    }

    /// A forward connection to `key`'s machine, dialed as every dial to it
    /// is: at its addresses, and through its home relay too while this
    /// home has the relay on for it.
    pub(super) async fn dial_forward(&self, key: PublicKey) -> Result<Connection, String> {
        let info = self.store(|t| t.machine(&key).map(|m| self.machine_info(m, None))).map_err(|e| format!("{e:#}"))?;
        let info = info.ok_or("that machine isn't in this home any more")?;
        let dialed = Dialed::of(&info).map_err(|e| format!("{e:#}"))?;
        let me = self.identity.device_key()?;
        let dialer = Dialer::new(me, self.dial_timers()).placed(self.relay_places());
        dialed.dial(&dialer, ALPN_FORWARD_1).await.map_err(|e| format!("{} isn't answering: {e}", info.name))
    }
}

/// The answer to a `Forward` of one held already: it as it is, unless
/// `local` names another port.
fn held_already(held: Holding, name: &str, local: Option<u16>) -> Result<(Holding, Option<String>)> {
    match local {
        Some(asked) if asked != held.local => {
            bail!("{name}:{} is forwarded at port {} here already", held.port, held.local)
        }
        _ => Ok((held, None)),
    }
}

/// Why a TCP connection to `name:port` wasn't carried, as a person is
/// told.
fn not_opened(name: &str, port: u16, why: NotOpened) -> anyhow::Error {
    match why {
        NotOpened::Refused(Refusal::NotListening) => anyhow!("nothing listens on {name}:{port}"),
        NotOpened::Refused(refusal) => anyhow!("{name}:{port} can't be reached: {}", NotOpened::Refused(refusal)),
        NotOpened::Ended(Ended::Refused(why)) => anyhow!("{name} refused the forward: {why}"),
        NotOpened::Ended(ended) => anyhow!("{name} isn't answering: {ended}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(local: u16) -> Holding {
        Holding { key: yori_net::DeviceKey::generate().unwrap().public(), port: 3000, local, listening: true }
    }

    #[test]
    fn one_held_already_is_answered_as_it_is_never_with_why_it_listens_elsewhere() {
        let at_3000 = held(3000);
        assert_eq!(held_already(at_3000, "build", None).unwrap(), (at_3000, None));
        assert_eq!(held_already(at_3000, "build", Some(3000)).unwrap(), (at_3000, None));
        let refused = held_already(at_3000, "build", Some(8080)).unwrap_err().to_string();
        assert_eq!(refused, "build:3000 is forwarded at port 3000 here already");
    }
}
