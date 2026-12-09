//! A probe on a direct path: a ping one end sends to an
//! address of the other's, or the pong that answers it, straight over UDP
//! beside the connection's QUIC packets, never inside them.
//!
//! What makes a probe count is its tag: HMAC-SHA256, under a key both
//! ends export from the connection's own TLS session, over what the probe
//! says and which end sent it. Only the two ends of that session can make
//! one, so nobody else, the relay included, can make a connection take a
//! path; and an end never takes a probe of its own sent back to it as
//! the other's. A ping carries a challenge drawn at random, which its pong
//! must carry back: a pong proves the other end got this end's ping at
//! the address it went to, which nobody can know in advance.
//!
//! On the wire: [`MARK`] (a first byte with QUIC's fixed bit clear, which
//! no packet sent to an endpoint of ours has: they never let the other end
//! grease that bit, [`crate::quic`]), what it is, which connection it is
//! for, the challenge, and the tag. Exactly [`SIZE`] bytes: nothing else
//! is read as one. The id is made from a secret both ends export, the end
//! that sends it, and the pair of sockets it goes between: each pair of sockets
//! has its own, so a machine on two networks shows each a different one, and a
//! path's ids can't change while it lasts. A ping and its pong are the same
//! size, so answering one never sends more than came.

use ring::hmac;

/// How many bytes every probe is.
pub(crate) const SIZE: usize = 61;

/// The first four bytes of every probe.
const MARK: [u8; 4] = [0x00, b'y', b'd', b'p'];

/// Where each part of a probe is.
const KIND: usize = 4;
const ID: std::ops::Range<usize> = 5..13;
const CHALLENGE: std::ops::Range<usize> = 13..29;
const TAG: std::ops::Range<usize> = 29..SIZE;

/// Which connection, and which pair of its sockets, a probe is for: the
/// same at both of its ends, and nothing to anyone else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ProbeId(pub [u8; 8]);

/// What a ping asks its pong to carry back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Challenge(pub [u8; 16]);

impl Challenge {
    /// A new one, drawn at random.
    pub(crate) fn new() -> Challenge {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).expect("the OS gives random numbers");
        Challenge(bytes)
    }
}

/// Which end of the connection sent it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum End {
    Dialer,
    Listener,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Ping,
    Pong,
}

/// A probe as read, before its tag is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Probe {
    pub kind: Kind,
    pub id: ProbeId,
    pub challenge: Challenge,
    tag: [u8; 32],
}

/// A ping's way: the end that sends it, the socket it leaves from and
/// the socket it goes to, each by its number (a listener's one socket is
/// 0). Its pong carries its id back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Way {
    pub from: End,
    pub sending: u32,
    pub receiving: u32,
}

/// The key a connection's probes are tagged with.
pub(crate) struct ProbeKey(hmac::Key);

/// The key a connection's probe ids are made with.
pub(crate) struct IdKey(hmac::Key);

/// What both ends of a connection export from its TLS session for its
/// probes (RFC 8446, 7.5): the same at both ends, different for any
/// other session.
pub(crate) struct Exported {
    pub key: ProbeKey,
    pub ids: IdKey,
}

/// The labels they are exported under, named as the pairing exchange's,
/// a join's and the relay proof's are.
const KEY_LABEL: &[u8] = b"EXPORTER-yori-direct-path-key";
const ID_LABEL: &[u8] = b"EXPORTER-yori-direct-path-id";

impl Exported {
    /// `None`: nothing could be exported (the session isn't there).
    pub(crate) fn of(conn: &quinn::Connection) -> Option<Exported> {
        let mut key = zeroize::Zeroizing::new([0u8; 32]);
        let mut ids = zeroize::Zeroizing::new([0u8; 32]);
        conn.export_keying_material(key.as_mut(), KEY_LABEL, b"").ok()?;
        conn.export_keying_material(ids.as_mut(), ID_LABEL, b"").ok()?;
        Some(Exported::from_secrets(&key, &ids))
    }

    pub(crate) fn from_secrets(key: &[u8; 32], ids: &[u8; 32]) -> Exported {
        Exported {
            key: ProbeKey(hmac::Key::new(hmac::HMAC_SHA256, key)),
            ids: IdKey(hmac::Key::new(hmac::HMAC_SHA256, ids)),
        }
    }
}

/// What an id is made over before its way.
const ID_SAID: &[u8] = b"yori direct probe id 2\0";

impl IdKey {
    /// The id of the pings that go `way`, and of their pongs: the first 8
    /// bytes of HMAC-SHA256 over [`ID_SAID`], the sending end, the sending
    /// socket's number and the receiving socket's.
    pub(crate) fn id(&self, way: Way) -> ProbeId {
        let mut said = ID_SAID.to_vec();
        said.push(way.from.byte());
        said.extend_from_slice(&way.sending.to_be_bytes());
        said.extend_from_slice(&way.receiving.to_be_bytes());
        let made = hmac::sign(&self.0, &said);
        ProbeId(made.as_ref()[..8].try_into().expect("a tag is longer than an id"))
    }
}

impl ProbeKey {
    /// The probe `kind` for `id` carrying `challenge`, sent by `from`.
    pub(crate) fn make(&self, kind: Kind, id: ProbeId, challenge: Challenge, from: End) -> [u8; SIZE] {
        let mut bytes = [0u8; SIZE];
        bytes[..MARK.len()].copy_from_slice(&MARK);
        bytes[KIND] = kind.byte();
        bytes[ID].copy_from_slice(&id.0);
        bytes[CHALLENGE].copy_from_slice(&challenge.0);
        let tag = hmac::sign(&self.0, &signed(kind, id, challenge, from));
        bytes[TAG].copy_from_slice(tag.as_ref());
        bytes
    }

    /// Whether `probe` was made with this key by `from`.
    pub(crate) fn made(&self, probe: &Probe, from: End) -> bool {
        hmac::verify(&self.0, &signed(probe.kind, probe.id, probe.challenge, from), &probe.tag).is_ok()
    }
}

/// Whether `bytes` is meant as a probe: what is, is never QUIC.
pub(crate) fn is_probe(bytes: &[u8]) -> bool {
    bytes.len() == SIZE && bytes.starts_with(&MARK)
}

/// `bytes` as a probe, if it is one in form. Its tag is unchecked.
pub(crate) fn read(bytes: &[u8]) -> Option<Probe> {
    if !is_probe(bytes) {
        return None;
    }
    let kind = match bytes[KIND] {
        1 => Kind::Ping,
        2 => Kind::Pong,
        _ => return None,
    };
    let id = ProbeId(bytes[ID].try_into().ok()?);
    let challenge = Challenge(bytes[CHALLENGE].try_into().ok()?);
    let tag = bytes[TAG].try_into().ok()?;
    Some(Probe { kind, id, challenge, tag })
}

impl Kind {
    fn byte(self) -> u8 {
        match self {
            Kind::Ping => 1,
            Kind::Pong => 2,
        }
    }
}

impl End {
    pub(crate) fn other(self) -> End {
        match self {
            End::Dialer => End::Listener,
            End::Listener => End::Dialer,
        }
    }

    fn byte(self) -> u8 {
        match self {
            End::Dialer => 1,
            End::Listener => 2,
        }
    }
}

/// What a probe's tag is made over.
fn signed(kind: Kind, id: ProbeId, challenge: Challenge, from: End) -> [u8; 26] {
    let mut signed = [0u8; 26];
    signed[0] = kind.byte();
    signed[1] = from.byte();
    signed[2..10].copy_from_slice(&id.0);
    signed[10..].copy_from_slice(&challenge.0);
    signed
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID_ONE: ProbeId = ProbeId([1; 8]);
    const CHALLENGE_ONE: Challenge = Challenge([4; 16]);

    fn exported(byte: u8) -> Exported {
        Exported::from_secrets(&[byte; 32], &[byte; 32])
    }

    #[test]
    fn a_probe_reads_back_as_it_was_made_and_only_its_maker_s_key_and_end_check() {
        let key = exported(7).key;
        let bytes = key.make(Kind::Ping, ID_ONE, CHALLENGE_ONE, End::Dialer);
        let probe = read(&bytes).unwrap();
        assert_eq!((probe.kind, probe.id, probe.challenge), (Kind::Ping, ID_ONE, CHALLENGE_ONE));
        assert!(key.made(&probe, End::Dialer));
        // The other end's, sent back: not the other end's probe.
        assert!(!key.made(&probe, End::Listener));
        // Another connection's key.
        assert!(!exported(8).key.made(&probe, End::Dialer));
    }

    #[test]
    fn a_probe_changed_anywhere_is_no_longer_its_maker_s() {
        let key = exported(7).key;
        let bytes = key.make(Kind::Pong, ID_ONE, CHALLENGE_ONE, End::Listener);
        for at in KIND..SIZE {
            let mut changed = bytes;
            changed[at] ^= 1;
            let made = read(&changed).is_some_and(|probe| key.made(&probe, End::Listener));
            assert!(!made, "byte {at} changed and the probe still counts");
        }
    }

    #[test]
    fn only_exactly_a_probe_s_size_with_its_mark_is_read_as_one() {
        let bytes = exported(7).key.make(Kind::Ping, ID_ONE, CHALLENGE_ONE, End::Dialer);
        assert!(read(&bytes[..SIZE - 1]).is_none());
        assert!(read(&[bytes.as_slice(), &[0]].concat()).is_none());
        // A QUIC packet whose fixed bit is clear (greased) and whose next
        // bytes happen to be the mark is still no probe, at any other size.
        let greased: Vec<u8> = MARK.iter().copied().chain([0x55; 18]).collect();
        assert!(!is_probe(&greased));
        let mut quic = bytes;
        quic[0] = 0x40;
        assert!(!is_probe(&quic) && read(&quic).is_none());
        let mut unknown = bytes;
        unknown[KIND] = 3;
        assert!(read(&unknown).is_none());
    }

    #[test]
    fn a_probe_id_is_its_way_s_own_for_each_end_pair_of_sockets_and_session() {
        let ids = exported(7).ids;
        let way = Way { from: End::Dialer, sending: 11, receiving: 0 };
        assert_eq!(ids.id(way), exported(7).ids.id(way));
        assert_ne!(ids.id(way), ids.id(Way { from: End::Listener, ..way }));
        assert_ne!(ids.id(way), ids.id(Way { sending: 12, ..way }));
        assert_ne!(ids.id(way), ids.id(Way { receiving: 1, ..way }));
        assert_ne!(ids.id(way), ids.id(Way { sending: 0, receiving: 11, ..way }), "the other way");
        assert_ne!(ids.id(way), exported(8).ids.id(way));
    }

    #[test]
    fn challenges_are_drawn_anew() {
        assert_ne!(Challenge::new(), Challenge::new());
    }

    #[test]
    fn release_agrees_with_legacy_on_the_probe_constants() {
        use crate::legacy::{relay::direct::probe as legacy, tests::probe::CONSTANTS_FILE, tests::probe::constants};
        assert_eq!((SIZE, MARK), (legacy::SIZE, legacy::MARK), "0.1.1 marks a probe otherwise");
        assert_eq!((KIND, ID, CHALLENGE, TAG), (legacy::KIND, legacy::ID, legacy::CHALLENGE, legacy::TAG));
        let labels = [KEY_LABEL, ID_LABEL, ID_SAID];
        assert_eq!(labels, [legacy::KEY_LABEL, legacy::ID_LABEL, legacy::ID_SAID], "0.1.1 labels otherwise");
        crate::legacy::tests::golden().check(CONSTANTS_FILE, constants().as_bytes());
    }
}
