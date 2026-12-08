//! Reading what crosses the wire in these tests: a probe of going direct
//! and its id, and the destination of a QUIC packet with a short header
//! (protocol.md, Transports, "Going direct"; RFC 9000, 17.3).

/// A probe's id, if `datagram` is a probe: exactly its size, with its
/// mark.
pub fn probe_id(datagram: &[u8]) -> Option<[u8; 8]> {
    let is_probe = datagram.len() == 61 && datagram.starts_with(&[0x00, b'y', b'd', b'p']);
    is_probe.then(|| datagram[5..13].try_into().unwrap())
}

/// Whether `datagram` is a probe that answers a ping.
pub fn is_pong(datagram: &[u8]) -> bool {
    probe_id(datagram).is_some() && datagram[4] == 2
}

/// The destination connection id of a QUIC packet with a short header to
/// an endpoint whose ids are `len` bytes.
pub fn short_header_id(datagram: &[u8], len: usize) -> Option<Vec<u8>> {
    let first = *datagram.first()?;
    (probe_id(datagram).is_none() && first & 0xc0 == 0x40).then(|| datagram.get(1..1 + len).map(<[u8]>::to_vec))?
}
