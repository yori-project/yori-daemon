//! Proving a connection to a relay: answering the relay's
//! challenge with this home's device key, and, for a take-over, with a
//! proof of the place's secret, then waiting for
//! the relay to take it.

use super::open::race::Cached;
use super::open::{self, Outward};
use super::task::Incoming;
use super::{EVENTS, Now, RelayAt, Transport};
use std::time::Duration;
use yori_net::DeviceKey;
use yori_net::relay::{Why, Words};
use yori_relay_protocol::frame::{FromRelay, Refused, ToRelay};
use yori_relay_protocol::handshake::exchange::{self, ProofTaken, Proving, TakingOver, Untaken};
use yori_relay_protocol::link::Link;
use yori_relay_protocol::proof::KnownAs;

/// How long a relay has to take a proof.
pub(super) const PROVED_WITHIN: Duration = Duration::from_secs(10);

/// A connection to the relay at `at`, from `outward`, that proved `key`:
/// what comes in on it, and what reaches the relay over it. The relay's
/// addresses found are kept in `cached`, for the take-overs after.
pub(super) async fn reach(
    at: &RelayAt,
    key: &DeviceKey,
    outward: Outward<'_>,
    cached: &Cached,
) -> Result<(Incoming, Now), NotProved> {
    let opened = open::open_by(at, outward, cached, None).await.map_err(NotProved::unreached)?;
    proven(opened, key, None, &at.known_as()).await
}

/// `opened`, once the relay, known as `relay`, has taken its proof of
/// `key` (and of the secret `takes_over`, with it): what comes in on it,
/// and what reaches the relay over it.
pub(super) async fn proven(
    opened: open::Opened,
    key: &DeviceKey,
    takes_over: Option<TakingOver>,
    relay: &KnownAs,
) -> Result<(Incoming, Now), NotProved> {
    let open::Opened { mut link, exported, transport, cut, from } = opened;
    let proving = Proving { relay, exported: &exported, takes_over };
    let proving = prove(&mut link, key, &proving);
    let Ok(proved) = tokio::time::timeout(PROVED_WITHIN, proving).await else {
        return Err(NotProved::broke("it didn't answer this machine's proof of its key"));
    };
    let ProofTaken { address, secret, keeps_place, ahead } = proved.map_err(|not| untaken(not, transport))?;
    let Link { sender, receiver } = link;
    let number = takes_over.map_or(0, |taking| taking.number);
    let now = Now { sender, transport, address, secret, keeps_place, number, cut, from };
    Ok((Incoming { receiver, ahead, number }, now))
}

/// Why a connection proved nothing, as a case, and what the relay said if
/// it refused it.
pub(crate) struct NotProved {
    pub(super) why: Why,
    pub(super) refused: Option<Refused>,
}

impl NotProved {
    /// The relay wasn't reached, as `why` says.
    pub(super) fn unreached(why: Why) -> NotProved {
        NotProved { why, refused: None }
    }

    /// The relay broke the protocol, as `why` says.
    pub(super) fn broke(why: impl Into<String>) -> NotProved {
        NotProved::unreached(Why::Failed(Words::new(why)))
    }

    /// The relay refused the proof, saying `refused`, on a connection over
    /// `transport`.
    fn refused(refused: Refused, transport: Transport) -> NotProved {
        NotProved { why: refusal(refused, transport), refused: Some(refused) }
    }
}

/// What a relay's refusal of a proof is, as a case. A proof made right is
/// refused over TCP only when the TLS it is bound to isn't the relay's:
/// something on the way ended it and reads what passes. A relay saying
/// what a take-over is told to a proof that took nothing over broke the
/// protocol. A reason this release doesn't know is a newer relay's.
fn refusal(refused: Refused, transport: Transport) -> Why {
    match (refused, transport) {
        (Refused::NotProved, Transport::Tcp) => Why::Intercepted,
        (Refused::NotProved, Transport::Udp) => Why::ProofRefused,
        (Refused::TooManyConnections, _) => Why::KeyAtLimit,
        (Refused::TooManyFromAddress, _) => Why::AddressAtLimit,
        (Refused::Unknown, _) => Why::ProofRefusedUnknown,
        (Refused::NotTakenOver, _) => Why::Failed(Words::new(format!("it said {refused}"))),
    }
}

/// What a relay's failure to take a proof is, on a connection over
/// `transport`.
fn untaken(untaken: Untaken, transport: Transport) -> NotProved {
    match untaken {
        Untaken::Refused(refused) => NotProved::refused(refused, transport),
        Untaken::Broke(why) => NotProved::broke(why),
    }
}

/// Answer the relay's challenge with `key`'s proof, made as `proving`
/// says, and wait for the relay to take it. The proof lists no
/// capabilities, whatever the relay's challenge lists: a machine uses
/// what a relay can do only where the relay lists it, and this release
/// has nothing to ask of any.
async fn prove(
    link: &mut Link<ToRelay, FromRelay>,
    key: &DeviceKey,
    proving: &Proving<'_>,
) -> Result<ProofTaken, Untaken> {
    let challenge = exchange::challenge(&mut link.receiver).await?;
    exchange::prove(&link.sender, key, &challenge, proving);
    exchange::proof_taken(&mut link.receiver, EVENTS).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio_util::codec::{FramedRead, FramedWrite};
    use yori_relay_protocol::capabilities::Capabilities;
    use yori_relay_protocol::frame::{Coded as _, Decoded, Wire};
    use yori_relay_protocol::link::{self, codec_by_hand};
    use yori_relay_protocol::major::Major;
    use yori_relay_protocol::proof::{EXPORTED, Exported};
    use yori_relay_protocol::take_over::Secret;

    #[tokio::test]
    async fn a_relay_listing_capabilities_this_release_doesnt_know_is_proved_to_by_a_proof_listing_none() {
        let (machine, relay) = tokio::io::duplex(1 << 16);
        let (machine_read, machine_write) = tokio::io::split(machine);
        let (relay_read, relay_write) = tokio::io::split(relay);
        let mut link = link::over(machine_read, machine_write, None, Major::One);
        let mut heard = FramedRead::new(relay_read, codec_by_hand());
        let mut says = FramedWrite::new(relay_write, codec_by_hand());
        let said = |frame: FromRelay| Bytes::from(FromRelay::encode(Wire::Control(frame), Major::One).unwrap());
        let later = Capabilities::new(["a-later-ability"]).unwrap();
        says.send(said(FromRelay::Challenge { nonce: [1; 32], capabilities: later })).await.unwrap();

        let key = DeviceKey::generate().unwrap();
        let relay = KnownAs::Name("relay.test".to_string());
        let exported = Exported::new([5; EXPORTED]);
        let proving = Proving { relay: &relay, exported: &exported, takes_over: None };
        let relay_heard = async {
            let proof = ToRelay::decode(&heard.next().await.unwrap().unwrap(), Major::One);
            let (address, secret) = ("192.0.2.7:4000".parse().unwrap(), Secret::new().unwrap());
            says.send(said(FromRelay::Proved { address, secret, keeps_place: 90 })).await.unwrap();
            proof
        };
        let both = async { tokio::join!(prove(&mut link, &key, &proving), relay_heard) };
        let (proved, proof) = tokio::time::timeout(PROVED_WITHIN, both).await.expect("the machine sent no proof");
        let Decoded::Frame(Wire::Control(ToRelay::Prove { capabilities, .. })) = proof else { panic!("{proof:?}") };
        assert!(capabilities.names().is_empty(), "it listed {capabilities:?}");
        assert!(proved.is_ok(), "a relay listing a capability this release doesn't know wasn't proved to");
    }
}
