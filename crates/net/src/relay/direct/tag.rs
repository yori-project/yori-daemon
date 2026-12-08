//! Telling apart the connections dialed straight from one socket to one
//! address: two of one process's
//! connections to a machine, or a connection and the one moving into its
//! place, go out of the same UDP socket to the same address, and what
//! comes back from there must reach the one it is for.
//!
//! Each such connection's endpoint makes its own connection ids, and
//! each id it makes starts with the connection's [`Tag`]: the other end
//! sends every packet to one of them, so the tag in a packet's
//! destination says whose it is.

use std::time::Duration;

/// How many bytes of a connection id are its tag.
const TAG: usize = 4;

/// How long the connection ids are: the tag and as many random bytes.
const ID: usize = 8;

/// What every connection id of one straight connection starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Tag([u8; TAG]);

impl Tag {
    /// A tag drawn at random.
    pub(crate) fn random() -> Tag {
        let mut tag = [0u8; TAG];
        getrandom::fill(&mut tag).expect("the system's random numbers");
        Tag(tag)
    }

    /// The tag in the destination of the first QUIC packet of `datagram`
    /// (a datagram's coalesced packets share one destination): `None` for
    /// what isn't a QUIC packet to one of these ids.
    pub(crate) fn of(datagram: &[u8]) -> Option<Tag> {
        let first = *datagram.first()?;
        let id = if first & 0x80 != 0 {
            // A long header: the version, then the id's length and the id.
            let len = usize::from(*datagram.get(5)?);
            datagram.get(6..6 + len)?
        } else {
            datagram.get(1..1 + ID)?
        };
        id.get(..TAG)?.try_into().ok().map(Tag)
    }

    /// Whether `datagram` starts with a QUIC short header, as a stateless
    /// reset does.
    pub(crate) fn is_short_header(datagram: &[u8]) -> bool {
        datagram.first().is_some_and(|first| first & 0x80 == 0)
    }

    /// The configuration of the endpoint of the connection with this tag:
    /// [`crate::quic::going_direct::endpoint_config`], its ids tagged.
    pub(crate) fn endpoint_config(self) -> quinn::EndpointConfig {
        let mut config = crate::quic::going_direct::endpoint_config();
        config.cid_generator(move || Box::new(Tagged(self)));
        config
    }
}

/// Makes connection ids that start with a tag.
struct Tagged(Tag);

impl quinn::ConnectionIdGenerator for Tagged {
    fn generate_cid(&mut self) -> quinn::ConnectionId {
        let mut id = [0u8; ID];
        id[..TAG].copy_from_slice(&self.0.0);
        getrandom::fill(&mut id[TAG..]).expect("the system's random numbers");
        quinn::ConnectionId::new(&id)
    }

    fn cid_len(&self) -> usize {
        ID
    }

    fn cid_lifetime(&self) -> Option<Duration> {
        None
    }
}

impl Tag {
    /// Tests: a QUIC packet with a short header to an id with this tag.
    #[cfg(test)]
    pub(crate) fn packet(self) -> Vec<u8> {
        [&[0x40][..], &self.0, &[0; ID - TAG], b"payload"].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quinn::ConnectionIdGenerator as _;

    #[test]
    fn the_tag_is_read_from_both_kinds_of_header_and_from_nothing_else() {
        let tag = Tag::random();
        let id = Tagged(tag).generate_cid();
        assert_eq!(id.len(), ID);
        let short = [&[0x40][..], &id[..], b"payload"].concat();
        assert_eq!(Tag::of(&short), Some(tag));
        let long = [&[0xc0, 0, 0, 0, 1, ID as u8][..], &id[..], &[0], b"rest"].concat();
        assert_eq!(Tag::of(&long), Some(tag));
        assert_eq!(Tag::of(&[]), None);
        assert_eq!(Tag::of(&[0x40, 1, 2]), None, "too short to hold an id");
        assert_eq!(Tag::of(&[0xc0, 0, 0, 0, 1, 2, 9, 9]), None, "an id too short to hold a tag");
    }
}
