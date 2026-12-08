//! What a meddling relay does to a packet, and what it reads of one: the
//! QUIC packets between two machines are opaque to a relay but for
//! their headers, whose first bytes say whether a packet starts a
//! handshake and which connection it means (RFC 9000, 17.2).

use bytes::Bytes;
use sha2::{Digest as _, Sha256};

/// What the relay does to what it passes, as the scenario sets it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Meddling {
    /// Passes every packet as it came.
    #[default]
    Honest,
    /// Changes a byte of every packet.
    Changes,
    /// Passes each packet, then the one before it again, and plays each
    /// dialer's packets to its listener on a dial of its own.
    Replays,
    /// Passes each packet, then one of its own; and dials every listener
    /// itself, with handshakes of its own.
    Injects,
}

/// The least a QUIC packet that starts a handshake is (RFC 9000, 14.1).
const INITIAL_BYTES: usize = 1200;

/// The most bytes of a QUIC header before what is encrypted: a short
/// header's first byte, the most a connection id is, and the most a
/// packet number is.
const HEADER_MOST: usize = 1 + 20 + 4;

/// The version of QUIC whose Initial packets a forged one copies.
const QUIC_V1: [u8; 4] = [0, 0, 0, 1];

/// `packet`, with its last byte changed: in the tag that proves it, so
/// whatever reads it finds it forged.
pub(super) fn changed(packet: &Bytes) -> Bytes {
    let mut changed = packet.to_vec();
    if let Some(last) = changed.last_mut() {
        *last ^= 1;
    }
    Bytes::from(changed)
}

/// The id of the connection a QUIC Initial packet starts (its
/// destination connection id), for one that is an Initial.
pub(super) fn initial_id(packet: &[u8]) -> Option<&[u8]> {
    let (&first, rest) = packet.split_first()?;
    // A long header (0x80) of the Initial type (0x30 clear).
    if first & 0x80 == 0 || first & 0x30 != 0 {
        return None;
    }
    let (_version, rest) = rest.split_first_chunk::<4>()?;
    let (&length, rest) = rest.split_first()?;
    rest.get(..usize::from(length))
}

/// A packet of the relay's own in place of a copy of `packet`: its
/// header, so it reaches the connection `packet` belongs to, and bytes
/// of the relay's own after it. `seed` makes each one different.
pub(super) fn of_its_own(packet: &Bytes, seed: u64) -> Bytes {
    let header = packet.len().min(HEADER_MOST);
    let mut own = packet[..header].to_vec();
    own.extend(noise(seed, packet.len() - header));
    Bytes::from(own)
}

/// A QUIC Initial packet of the relay's own, for a connection of its
/// own: what someone starting a handshake sends first, with bytes of its
/// own where a machine's are encrypted. `seed` makes each one different.
pub(super) fn forged_initial(seed: u64) -> Bytes {
    let id = noise(seed, 8);
    let mut packet = vec![0xc3];
    packet.extend(QUIC_V1);
    packet.push(id.len() as u8);
    packet.extend(&id);
    // No source connection id, and no token.
    packet.extend([0, 0]);
    let rest = INITIAL_BYTES - packet.len();
    packet.extend(noise(seed.wrapping_add(1), rest));
    Bytes::from(packet)
}

/// `len` bytes that look like nothing, made from `seed`.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(len);
    let mut block = 0u64;
    while bytes.len() < len {
        let digest = Sha256::new().chain_update(seed.to_be_bytes()).chain_update(block.to_be_bytes()).finalize();
        bytes.extend_from_slice(&digest);
        block += 1;
    }
    bytes.truncate(len);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forged_initial_reads_as_one_and_differs_by_its_seed() {
        let forged = forged_initial(7);
        assert_eq!(forged.len(), INITIAL_BYTES);
        assert_eq!(initial_id(&forged).map(<[u8]>::len), Some(8));
        assert_ne!(initial_id(&forged), initial_id(&forged_initial(9)));
    }

    #[test]
    fn only_a_long_header_of_the_initial_type_is_an_initial() {
        // A handshake packet (type 2) and a short header.
        assert_eq!(initial_id(&[0xe3, 0, 0, 0, 1, 1, 9]), None);
        assert_eq!(initial_id(&[0x43, 1, 2, 3]), None);
        assert_eq!(initial_id(&[0xc3, 0, 0, 0, 1, 2, 9, 8, 0]), Some(&[9, 8][..]));
        // Cut short of its id.
        assert_eq!(initial_id(&[0xc3, 0, 0, 0, 1, 4, 9]), None);
    }

    #[test]
    fn a_packet_of_its_own_keeps_the_header_and_nothing_after() {
        let packet = Bytes::from(vec![0x41; 100]);
        let own = of_its_own(&packet, 3);
        assert_eq!(own.len(), packet.len());
        assert_eq!(own[..HEADER_MOST], packet[..HEADER_MOST]);
        assert_ne!(own[HEADER_MOST..], packet[HEADER_MOST..]);
        assert_eq!(changed(&packet)[..99], packet[..99]);
        assert_ne!(changed(&packet), packet);
    }
}
