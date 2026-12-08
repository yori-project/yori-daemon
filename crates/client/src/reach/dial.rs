//! Dialing a machine this home dials: at
//! its addresses, and through its home relay as well when this home
//! dials it through one. The one rule for everything that dials a
//! machine with the home's key: the app's clients ([`crate::Client`]) and
//! the command line's own connections.

use crate::Error;
use std::sync::Arc;
use yori_net::PublicKey;
use yori_net::quic::{Connection, DialError, Dialer, Through};
use yori_net::relay::RelayAddress;
use yori_net::tls::Expect;
use yori_proto::MachineInfo;
use yori_relay_client::RelayAt;

/// Where a machine is dialed, and the key it must prove there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialed {
    /// Its name here, as messages name it.
    pub name: String,
    /// The key it must prove, whichever way it answers.
    pub key: PublicKey,
    /// The addresses to try, all at once.
    pub addresses: Vec<String>,
    /// The relay it is dialed through as well: its home relay, while this
    /// home has the relay on for it.
    pub relay: Option<RelayAddress>,
}

impl Dialed {
    /// Where `machine` is dialed, as this home's daemon lists it.
    pub fn of(machine: &MachineInfo) -> Result<Dialed, Error> {
        let unreadable =
            |what: &str, why: String| Error::NoDaemon(format!("{}'s {what} can't be read: {why}", machine.name));
        let key = PublicKey::from_bytes(machine.key).map_err(|e| unreadable("key", format!("{e:#}")))?;
        let relay = match machine.relay_at().filter(|relay| relay.on) {
            Some(listed) => {
                Some(RelayAddress::parse(&listed.relay).map_err(|e| unreadable("relay", format!("{e:#}")))?)
            }
            None => None,
        };
        Ok(Dialed { name: machine.name.clone(), key, addresses: machine.addresses.clone(), relay })
    }

    /// Dial it with `dialer`'s key on `alpn`: every address and the relay
    /// at once, keeping the first path whose handshake finishes. Only the
    /// machine's own key may answer, whichever way.
    pub async fn dial(&self, dialer: &Dialer, alpn: &[u8]) -> Result<Connection, DialError> {
        match &self.relay {
            None => dialer.dial(&self.name, &self.addresses, Expect::Key(self.key), alpn).await,
            Some(relay) => {
                let through = Through { relay: Arc::new(RelayAt::of(relay)), key: self.key };
                dialer.dial_through(&self.name, &self.addresses, &through, alpn).await
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use yori_proto::relay::MachineRelay;

    /// A machine as a home's daemon lists it, with `relay`.
    pub(crate) fn listed(relay: Option<Result<MachineRelay, yori_proto::relay::NoRelay>>) -> MachineInfo {
        MachineInfo {
            name: "studio".into(),
            fingerprint: yori_proto::Fingerprint([1; 8]),
            key: *yori_net::DeviceKey::generate().unwrap().public().as_bytes(),
            addresses: vec!["studio.example".into()],
            gives: yori_proto::Gives::Owner,
            since: 1,
            refused: None,
            ssh: None,
            seen_ago: None,
            relay,
            let_in: Vec::new(),
        }
    }

    #[test]
    fn a_machine_is_dialed_through_its_relay_only_while_the_relay_is_on_for_it() {
        let relay = |on| Some(Ok(MachineRelay { relay: "relay.example.org:8443".into(), on, relay_only: false }));
        assert_eq!(Dialed::of(&listed(None)).unwrap().relay, None);
        assert_eq!(Dialed::of(&listed(relay(false))).unwrap().relay, None, "paired from the LAN");
        let on = Dialed::of(&listed(relay(true))).unwrap();
        assert_eq!(on.relay.map(|relay| relay.to_string()).as_deref(), Some("relay.example.org:8443"));
        assert_eq!((on.name.as_str(), on.addresses.len()), ("studio", 1));
    }

    #[test]
    fn a_relay_that_cant_be_read_is_said_and_never_dialed_around() {
        let bad =
            listed(Some(Ok(MachineRelay { relay: "https://relay.example.org".into(), on: true, relay_only: false })));
        let Err(Error::NoDaemon(why)) = Dialed::of(&bad) else { panic!("read as a relay") };
        assert!(why.starts_with("studio's relay can't be read"), "{why}");
    }
}
