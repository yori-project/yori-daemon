//! A probe on a direct path: a ping one end sends to an address of the
//! other's, or the pong that answers it, straight over UDP beside the
//! connection's QUIC packets. On the wire: [`MARK`], what it is, which
//! connection and pair of sockets it is for, the challenge, and the tag
//! (HMAC-SHA256 under a key exported from the connection's TLS session),
//! exactly [`SIZE`] bytes.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use ring::hmac;

/// How many bytes every probe is.
pub const SIZE: usize = 61;

/// The first four bytes of every probe.
pub const MARK: [u8; 4] = [0x00, b'y', b'd', b'p'];

/// Where a probe says what it is: 1 a ping, 2 a pong.
pub const KIND: usize = 4;

/// Where its id is.
pub const ID: std::ops::Range<usize> = 5..13;

/// Where its challenge is.
pub const CHALLENGE: std::ops::Range<usize> = 13..29;

/// Where its tag is.
pub const TAG: std::ops::Range<usize> = 29..SIZE;

/// The label the probe key is exported under.
pub const KEY_LABEL: &[u8] = b"EXPORTER-yori-direct-path-key";

/// The label the id key is exported under.
pub const ID_LABEL: &[u8] = b"EXPORTER-yori-direct-path-id";

/// What an id is made over before its way.
pub const ID_SAID: &[u8] = b"yori direct probe id 2\0";

/// Which connection, and which pair of its sockets, a probe is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProbeId(pub [u8; 8]);

/// What a ping asks its pong to carry back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Challenge(pub [u8; 16]);

/// Which end of the connection sent it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum End {
    Dialer,
    Listener,
}

/// A ping or a pong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ping,
    Pong,
}

/// A probe as read, before its tag is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probe {
    pub kind: Kind,
    pub id: ProbeId,
    pub challenge: Challenge,
    tag: [u8; 32],
}

/// A ping's way: the end that sends it, the socket it leaves from and the
/// socket it goes to, each by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Way {
    pub from: End,
    pub sending: u32,
    pub receiving: u32,
}

/// The key a connection's probes are tagged with.
pub struct ProbeKey(hmac::Key);

/// The key a connection's probe ids are made with.
pub struct IdKey(hmac::Key);

/// What both ends of a connection export from its TLS session for its
/// probes.
pub struct Exported {
    pub key: ProbeKey,
    pub ids: IdKey,
}

impl Exported {
    /// `None`: nothing could be exported (the session isn't there).
    #[expect(dead_code, reason = "0.1.1's export, kept whole: the tests start from the exported secrets")]
    pub fn of(conn: &quinn::Connection) -> Option<Exported> {
        let mut key = zeroize::Zeroizing::new([0u8; 32]);
        let mut ids = zeroize::Zeroizing::new([0u8; 32]);
        conn.export_keying_material(key.as_mut(), KEY_LABEL, b"").ok()?;
        conn.export_keying_material(ids.as_mut(), ID_LABEL, b"").ok()?;
        Some(Exported::from_secrets(&key, &ids))
    }

    /// The keys made from what was exported.
    pub fn from_secrets(key: &[u8; 32], ids: &[u8; 32]) -> Exported {
        Exported {
            key: ProbeKey(hmac::Key::new(hmac::HMAC_SHA256, key)),
            ids: IdKey(hmac::Key::new(hmac::HMAC_SHA256, ids)),
        }
    }
}

impl IdKey {
    /// The id of the pings that go `way`, and of their pongs.
    pub fn id(&self, way: Way) -> ProbeId {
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
    pub fn make(&self, kind: Kind, id: ProbeId, challenge: Challenge, from: End) -> [u8; SIZE] {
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
    pub fn made(&self, probe: &Probe, from: End) -> bool {
        hmac::verify(&self.0, &signed(probe.kind, probe.id, probe.challenge, from), &probe.tag).is_ok()
    }
}

/// Whether `bytes` is meant as a probe.
pub fn is_probe(bytes: &[u8]) -> bool {
    bytes.len() == SIZE && bytes.starts_with(&MARK)
}

/// `bytes` as a probe, if it is one in form. Its tag is unchecked.
pub fn read(bytes: &[u8]) -> Option<Probe> {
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
