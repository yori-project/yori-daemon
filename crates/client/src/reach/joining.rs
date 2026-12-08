//! Dialing a machine to join a session there with a key code: at its addresses,
//! where only the key expected may answer, or through the relay a `y1:` address
//! names, where only that address's key may. The one rule for the app's joins
//! ([`crate::Client::begin_join`]) and `yori join`'s.

use crate::Error;
use std::sync::Arc;
use yori_net::code::KeyCode;
use yori_net::join::Joining;
use yori_net::quic::{Dialer, Through};
use yori_net::relay::KeyAddress;
use yori_net::tls::Expect;
use yori_relay_client::RelayAt;

/// Where a machine to join is.
#[derive(Clone, Debug)]
pub enum JoinAt {
    /// At addresses, all tried at once.
    Addresses {
        /// Where it may be.
        addresses: Vec<String>,
        /// The only key that may answer there.
        expect: Expect,
    },
    /// Through the relay of a `y1:` address, where only its key may.
    Relay(KeyAddress),
}

impl JoinAt {
    /// Where `at`, as a person typed it, says: a `y1:` address, or an
    /// address where any key may answer (the joiner can't know the
    /// inviting machine's: the six digits both people compare tell it).
    pub fn typed(at: &str) -> Result<JoinAt, Error> {
        match KeyAddress::read(at) {
            Some(by_key) => by_key.map(JoinAt::Relay).map_err(|e| Error::NotAnswered(format!("{e:#}"))),
            None => Ok(JoinAt::Addresses { addresses: vec![at.to_string()], expect: Expect::Any }),
        }
    }

    /// Dial it with `dialer` and prove the key code `code` there as
    /// `name`; then the code exchange shows the six digits to compare.
    /// Refused in the machine's words (`yori_net::join::WRONG_CODE` for a
    /// code it has no invite for).
    pub async fn begin(&self, dialer: &Dialer, code: &KeyCode, name: &str) -> Result<Joining, Error> {
        let begun = match self {
            JoinAt::Addresses { addresses, expect } => {
                Joining::begin_expecting(dialer, addresses, code, name, *expect).await
            }
            JoinAt::Relay(by_key) => {
                let through = Through { relay: Arc::new(RelayAt::of(&by_key.relay)), key: by_key.key };
                Joining::begin_through(dialer, &through, code, name).await
            }
        };
        begun.map_err(|e| Error::Refused(format!("{e:#}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_person_types_is_an_address_any_key_may_answer_at_or_a_y1_address() {
        let JoinAt::Addresses { addresses, expect } = JoinAt::typed("studio.local:4710").unwrap() else {
            panic!("an address read as a y1: address")
        };
        assert_eq!((addresses, expect), (vec!["studio.local:4710".to_string()], Expect::Any));
        let key = yori_net::DeviceKey::generate().unwrap().public();
        let JoinAt::Relay(by_key) = JoinAt::typed(&format!("y1:{key}@relay.example.org")).unwrap() else {
            panic!("a y1: address read as an address")
        };
        assert_eq!((by_key.key, by_key.relay.to_string()), (key, "relay.example.org".to_string()));
        assert!(JoinAt::typed("y1:nonsense@relay.example.org").is_err(), "a y1: address that isn't one");
    }
}
