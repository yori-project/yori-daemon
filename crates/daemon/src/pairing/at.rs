//! Where a machine to pair with is, as its owner gave it (`PairDial`'s
//! `address`): an address on a network this machine is on, or a `y1:`
//! address, the machine's key at its relay.

use anyhow::{Result, bail};
use std::sync::Arc;
use yori_net::quic::{ALPN_PAIR, Connection, DialError, Dialer, PORT, Through};
use yori_net::relay::{KeyAddress, RelayAddress};
use yori_net::tls::Expect;
use yori_relay_client::RelayAt;

/// Where a pairing dials.
#[derive(Clone, Debug)]
pub(super) enum PairAt {
    /// A host name or an IP address, with a port if it isn't the usual.
    Address(String),
    /// A machine's key at the relay it listens at.
    Key(KeyAddress),
}

impl PairAt {
    /// `text` as a person gave it.
    fn read(text: &str) -> Result<PairAt> {
        let text = text.trim();
        if let Some(by_key) = KeyAddress::read(text) {
            return Ok(PairAt::Key(by_key?));
        }
        yori_net::address::parse(text, PORT)?;
        Ok(PairAt::Address(text.to_string()))
    }

    /// `text` as a person gave it, and the key the machine there must
    /// prove: the one `given` with the address, or the one a `y1:`
    /// address names. Refused when they differ.
    pub(super) fn read_with(text: &str, given: Option<[u8; 32]>) -> Result<(PairAt, Option<[u8; 32]>)> {
        let at = PairAt::read(text)?;
        let key = match (&at, given) {
            (PairAt::Key(by_key), Some(given)) if given != *by_key.key.as_bytes() => {
                bail!("that key isn't the one in the `y1:` address")
            }
            (PairAt::Key(by_key), _) => Some(*by_key.key.as_bytes()),
            (PairAt::Address(_), given) => given,
        };
        Ok((at, key))
    }

    /// The address to dial the machine at afterwards, when it is one.
    pub(super) fn address(&self) -> Option<&str> {
        match self {
            PairAt::Address(address) => Some(address),
            PairAt::Key(_) => None,
        }
    }

    /// The relay the machine was dialed through, when it was.
    pub(super) fn relay(&self) -> Option<RelayAddress> {
        match self {
            PairAt::Address(_) => None,
            PairAt::Key(by_key) => Some(by_key.relay.clone()),
        }
    }

    /// Dial it on `yori-pair`, where only `expect` may answer: named "the
    /// machine", since the dial says its address beside the name.
    pub(super) async fn dial(&self, dialer: &Dialer, expect: Expect) -> Result<Connection, DialError> {
        match self {
            PairAt::Address(address) => {
                let dialed = dialer.dial("the machine", std::slice::from_ref(address), expect, ALPN_PAIR).await;
                dialed.map_err(|e| e.at(address))
            }
            PairAt::Key(by_key) => {
                let through = Through { relay: Arc::new(RelayAt::of(&by_key.relay)), key: by_key.key };
                dialer.dial_through(&through.machine_by_key(), &[], &through, ALPN_PAIR).await
            }
        }
    }
}

impl std::fmt::Display for PairAt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PairAt::Address(address) => f.write_str(address),
            PairAt::Key(by_key) => write!(f, "the machine at the relay {}", by_key.relay.host),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_and_a_y1_address_are_told_apart_and_a_key_given_must_be_the_y1s() {
        let key = yori_net::DeviceKey::generate().unwrap().public();
        let typed = format!(" y1:{key}@relay.example.org:8443 ");
        let (by_key, must_prove) = PairAt::read_with(&typed, None).unwrap();
        assert_eq!((by_key.address(), must_prove), (None, Some(*key.as_bytes())));
        assert_eq!(by_key.relay().map(|relay| relay.to_string()).as_deref(), Some("relay.example.org:8443"));
        assert_eq!(PairAt::read_with(&typed, Some(*key.as_bytes())).unwrap().1, Some(*key.as_bytes()));
        assert!(PairAt::read_with(&typed, Some([7; 32])).is_err());
        assert_eq!(by_key.to_string(), "the machine at the relay relay.example.org");

        let (plain, must_prove) = PairAt::read_with("studio:4711", Some([7; 32])).unwrap();
        assert_eq!((plain.address(), plain.relay(), must_prove), (Some("studio:4711"), None, Some([7; 32])));
        assert_eq!(plain.to_string(), "studio:4711");
        assert!(PairAt::read_with("y1:nothing", None).is_err() && PairAt::read_with("a b", None).is_err());
    }
}
