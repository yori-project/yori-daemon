//! What a daemon announces on the LAN by mDNS: a service of its own, and
//! its record in the service's TXT properties.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]). The instance and host
//! names an announcement goes under are left out: no release reads them.

use yori_proto::legacy::Fingerprint;

/// The mDNS service a daemon announces under.
pub const SERVICE: &str = "_yori._udp.local.";

/// The TXT property of the machine's name.
pub const NAME_KEY: &str = "n";

/// The TXT property of its key's fingerprint: 16 lower-case hex digits.
pub const FINGERPRINT_KEY: &str = "fp";

/// The TXT property of a live key code's tag: 4 lower-case hex digits.
pub const TAG_KEY: &str = "t";

/// What a daemon announces: its name, fingerprint and port (the
/// service's own), and a key code's tag while one is live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub name: String,
    pub fingerprint: Fingerprint,
    pub port: u16,
    pub tag: Option<u16>,
}

impl Record {
    /// As mDNS TXT properties, in order.
    pub fn properties(&self) -> Vec<(String, String)> {
        let fingerprint: String = self.fingerprint.0.iter().map(|b| format!("{b:02x}")).collect();
        let mut p = vec![(NAME_KEY.to_string(), self.name.clone()), (FINGERPRINT_KEY.to_string(), fingerprint)];
        if let Some(tag) = self.tag {
            p.push((TAG_KEY.to_string(), format!("{tag:04x}")));
        }
        p
    }

    /// One read back from its parts, if the fingerprint, port and tag are
    /// laid out as [`Record::properties`] writes them (which names count
    /// is the reader's).
    pub fn read(name: &str, fingerprint: &str, port: u16, tag: Option<&str>) -> Option<Record> {
        let fingerprint = Fingerprint(hex(fingerprint, |c| c.is_ascii_digit() || ('a'..='f').contains(&c))?);
        let tag = match tag {
            None => None,
            Some(t) => Some(u16::from_be_bytes(hex(t, |c| c.is_ascii_hexdigit())?)),
        };
        (port != 0).then(|| Record { name: name.to_string(), fingerprint, port, tag })
    }
}

/// `text`, exactly `N` bytes in hex digits that each pass `digit`.
fn hex<const N: usize>(text: &str, digit: impl Fn(char) -> bool) -> Option<[u8; N]> {
    if text.len() != 2 * N || !text.chars().all(digit) {
        return None;
    }
    let mut bytes = [0u8; N];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}
