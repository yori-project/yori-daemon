//! Where what a listener sends to its relay goes from: each of its connections
//! to the relay sends only from the local address it was first heard on. So
//! once the listener moves to another network, the connection it had there
//! sends nothing more, its ids never leave the new network, and the connection
//! that takes its place over from there ([`super::follow`]) is the only one
//! seen there; and the address the connection it sends on now was heard
//! on is its relay source.
//!
//! A listener's one socket carries every connection to its relay (the one
//! it has, and the one taking its place over), and what it sends doesn't
//! say whose it is. The connection ids do: each connection's handshake
//! packets carry the relay's id for it and this end's, and what the relay
//! sends it carries this end's. So the ids in the handshake tell which
//! connection a packet to the relay is, and what the relay sends tells
//! which local address that connection is heard on. A dialer's place
//! needs none of this: each of its sockets is bound to one address.

use std::net::IpAddr;
use std::sync::Mutex;

/// How many bytes this end's ids are on the endpoints that reach a
/// relay ([`endpoint_config`]).
const OURS: usize = yori_relay_protocol::connection_ids::SIZE;

/// The most connections remembered: more than a socket ever has to a
/// relay at once (the one it has and one taking its place over, a few
/// times over). The one that sent least recently goes for a new one: a
/// take-over's handshake that came to nothing sends no more, and the
/// connection that carries the place goes on sending.
const REMEMBERED: usize = 16;

/// One connection to the relay, as its ids say.
struct Known {
    ours: Vec<u8>,
    /// The relay's ids for it, as its handshake packets named them. The
    /// relay never retires them (`yori_relay`'s connection ids have no
    /// lifetime, and its migration is off), so they are all it is sent.
    theirs: Vec<Vec<u8>>,
    /// The local address the relay's packets for it came to first.
    heard_on: Option<IpAddr>,
    /// When it last sent, as the count of sends so far.
    sent: u64,
}

#[derive(Default)]
pub(crate) struct SentFrom(Mutex<Remembered>);

#[derive(Default)]
struct Remembered {
    known: Vec<Known>,
    /// Every datagram sent to the relay so far.
    sends: u64,
}

impl SentFrom {
    /// The relay's `datagram` came to the local address `local`.
    pub(crate) fn heard(&self, datagram: &[u8], local: Option<IpAddr>) {
        let Some(ours) = Header::of(datagram).map(|header| header.destination) else { return };
        let mut remembered = self.0.lock().unwrap();
        if let Some(connection) = remembered.known.iter_mut().find(|connection| connection.ours == ours) {
            connection.heard_on = connection.heard_on.or(local);
        }
    }

    /// The local address `datagram`, on its way to the relay, goes from:
    /// the one its connection was first heard on, once it has been.
    /// `None` leaves it to the system, which sends from wherever this
    /// machine is now.
    pub(crate) fn source(&self, datagram: &[u8]) -> Option<IpAddr> {
        let header = Header::of(datagram)?;
        let mut remembered = self.0.lock().unwrap();
        remembered.sends += 1;
        if let Some(ours) = &header.source {
            remembered.remember(ours.clone(), header.destination.clone());
        }
        let sent = remembered.sends;
        let theirs = |connection: &&mut Known| connection.theirs.iter().any(|id| header.names(id));
        let connection = remembered.known.iter_mut().find(theirs)?;
        connection.sent = sent;
        connection.heard_on
    }

    /// The local address the connection to the relay sending now was
    /// heard on: that of the connection heard that sent last. `None` until
    /// one is heard.
    pub(crate) fn heard_on(&self) -> Option<IpAddr> {
        let remembered = self.0.lock().unwrap();
        let heard = remembered.known.iter().filter(|connection| connection.heard_on.is_some());
        heard.max_by_key(|connection| connection.sent)?.heard_on
    }
}

impl Remembered {
    /// That this end's id `ours` goes with the relay's id `theirs`.
    fn remember(&mut self, ours: Vec<u8>, theirs: Vec<u8>) {
        if let Some(connection) = self.known.iter_mut().find(|connection| connection.ours == ours) {
            if !connection.theirs.contains(&theirs) {
                connection.theirs.push(theirs);
            }
            return;
        }
        if self.known.len() >= REMEMBERED
            && let Some(least) = (0..self.known.len()).min_by_key(|at| self.known[*at].sent)
        {
            self.known.swap_remove(least);
        }
        self.known.push(Known { ours, theirs: vec![theirs], heard_on: None, sent: self.sends });
    }
}

/// The ids at the start of a QUIC packet (RFC 9000, 17).
struct Header<'a> {
    bytes: &'a [u8],
    /// A short header's destination is read as this end's (one only this
    /// end's endpoint is sent), and a long header's as written.
    destination: Vec<u8>,
    /// A long header's source.
    source: Option<Vec<u8>>,
}

impl Header<'_> {
    fn of(datagram: &[u8]) -> Option<Header<'_>> {
        let first = *datagram.first()?;
        if first & 0x80 == 0 {
            let destination = datagram.get(1..1 + OURS)?.to_vec();
            return Some(Header { bytes: datagram, destination, source: None });
        }
        // A long header: the version, then each id after its length.
        let (destination, after) = id_at(datagram, 5)?;
        let (source, _) = id_at(datagram, after)?;
        Some(Header { bytes: datagram, destination, source: Some(source) })
    }

    /// Whether a packet this end sends goes to the relay's id `id`.
    fn names(&self, id: &[u8]) -> bool {
        match self.source {
            Some(_) => self.destination == id,
            None => self.bytes.get(1..1 + id.len()) == Some(id),
        }
    }
}

/// The id whose length is at `at`, and where what follows it starts.
fn id_at(datagram: &[u8], at: usize) -> Option<(Vec<u8>, usize)> {
    let len = usize::from(*datagram.get(at)?);
    Some((datagram.get(at + 1..at + 1 + len)?.to_vec(), at + 1 + len))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: [u8; 4] = [192, 0, 2, 1];

    /// A long header from `source` to `destination`.
    fn long(destination: &[u8], source: &[u8]) -> Vec<u8> {
        let mut packet = vec![0xc0, 0, 0, 0, 1, destination.len() as u8];
        packet.extend_from_slice(destination);
        packet.push(source.len() as u8);
        packet.extend_from_slice(source);
        packet.extend_from_slice(b"rest");
        packet
    }

    /// A short header to `destination`.
    fn short(destination: &[u8]) -> Vec<u8> {
        [&[0x40][..], destination, b"payload"].concat()
    }

    #[test]
    fn a_connection_sends_from_where_it_was_first_heard_and_another_from_where_it_was() {
        let sent_from = SentFrom::default();
        let (old, new) = ([1u8; OURS], [2u8; OURS]);
        let (old_relay, new_relay) = ([7u8; 8], [9u8; 8]);
        // The old connection's handshake, the relay's answer on one address.
        assert_eq!(sent_from.source(&long(&old_relay, &old)), None, "nothing heard yet: wherever it is");
        sent_from.heard(&short(&old), Some(LOCAL.into()));
        assert_eq!(sent_from.source(&short(&old_relay)), Some(LOCAL.into()));
        // The new one, heard on another; the first address is never taken
        // for it, nor the second for the old one.
        let elsewhere = IpAddr::from([192, 0, 2, 2]);
        assert_eq!(sent_from.source(&long(&new_relay, &new)), None);
        sent_from.heard(&long(&new, &new_relay), Some(elsewhere));
        sent_from.heard(&short(&old), Some(elsewhere));
        assert_eq!(sent_from.source(&short(&new_relay)), Some(elsewhere));
        assert_eq!(sent_from.source(&short(&old_relay)), Some(LOCAL.into()));
    }

    #[test]
    fn the_connection_sending_now_is_the_heard_one_that_sent_last() {
        let sent_from = SentFrom::default();
        let (old, new, taking_over) = ([1u8; OURS], [2u8; OURS], [3u8; OURS]);
        let (old_relay, new_relay, taking_over_relay) = ([7u8; 8], [9u8; 8], [5u8; 8]);
        sent_from.source(&long(&old_relay, &old));
        assert_eq!(sent_from.heard_on(), None, "nothing heard yet");
        sent_from.heard(&short(&old), Some(LOCAL.into()));
        assert_eq!(sent_from.heard_on(), Some(LOCAL.into()));
        let elsewhere = IpAddr::from([192, 0, 2, 2]);
        sent_from.source(&long(&new_relay, &new));
        sent_from.heard(&short(&new), Some(elsewhere));
        assert_eq!(sent_from.heard_on(), Some(elsewhere));
        // One that keeps sending but is never heard proves nothing.
        sent_from.source(&long(&taking_over_relay, &taking_over));
        assert_eq!(sent_from.heard_on(), Some(elsewhere));
        sent_from.source(&short(&old_relay));
        assert_eq!(sent_from.heard_on(), Some(LOCAL.into()), "the old one sent last");
    }

    #[test]
    fn what_no_handshake_named_goes_from_wherever_this_machine_is() {
        let sent_from = SentFrom::default();
        sent_from.heard(&short(&[3u8; OURS]), Some(LOCAL.into()));
        assert_eq!(sent_from.source(&short(&[4u8; 8])), None);
        assert_eq!(sent_from.source(&[]), None);
        assert_eq!(sent_from.source(&[0xc0, 0, 0, 0, 1, 20, 1]), None, "an id longer than the packet");
    }

    #[test]
    fn a_connection_that_keeps_sending_is_remembered_however_many_handshakes_come_to_nothing() {
        let sent_from = SentFrom::default();
        let (live, live_relay) = ([1u8; OURS], [7u8; 8]);
        sent_from.source(&long(&live_relay, &live));
        sent_from.heard(&short(&live), Some(LOCAL.into()));
        // Take-overs that never got an answer, more than are remembered,
        // while the live connection goes on sending.
        for n in 0..2 * REMEMBERED as u8 {
            sent_from.source(&long(&[100 + n; 8], &[100 + n; OURS]));
            assert_eq!(sent_from.source(&short(&live_relay)), Some(LOCAL.into()), "forgotten after {n}");
        }
    }

    #[test]
    fn only_so_many_connections_are_remembered() {
        let sent_from = SentFrom::default();
        for n in 0..=REMEMBERED as u8 {
            sent_from.source(&long(&[n; 8], &[n; OURS]));
            sent_from.heard(&short(&[n; OURS]), Some(LOCAL.into()));
        }
        assert_eq!(sent_from.source(&short(&[0u8; 8])), None, "the oldest went");
        assert_eq!(sent_from.source(&short(&[REMEMBERED as u8; 8])), Some(LOCAL.into()));
    }
}
