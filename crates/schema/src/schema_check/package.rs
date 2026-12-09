//! A schema's package, `yori.<protocol>.m<major>`: the protocol it belongs
//! to and the protocol major it is in.

/// The protocol whose packages hold file schemas: `yori.files.m<major>`.
const FILES_PROTOCOL: &str = "files";

/// A package named by its protocol and major.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Package {
    pub protocol: String,
    pub major: u32,
}

impl Package {
    /// Reads `yori.<protocol>.m<major>`: the protocol lower-case letters,
    /// digits and `_`, starting with a letter; the major a number from 1,
    /// written without leading zeros.
    pub fn parse(name: &str) -> Option<Package> {
        let mut parts = name.split('.');
        let (Some("yori"), Some(protocol), Some(major), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        if !is_protocol_name(protocol) {
            return None;
        }
        let digits = major.strip_prefix('m')?;
        if digits.starts_with('0') || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some(Package { protocol: protocol.to_string(), major: digits.parse().ok()? })
    }

    /// Whether this package holds file schemas, which keep what a release
    /// doesn't understand and so are held to the file rules.
    pub fn holds_files(&self) -> bool {
        self.protocol == FILES_PROTOCOL
    }
}

/// A protocol's name: lower-case letters, digits and `_`, starting with a
/// letter.
pub(crate) fn is_protocol_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::Package;

    #[test]
    fn a_package_names_its_protocol_and_major() {
        assert_eq!(Package::parse("yori.client.m1"), Some(Package { protocol: "client".into(), major: 1 }));
        assert_eq!(Package::parse("yori.files.m12").map(|package| package.holds_files()), Some(true));
    }

    #[test]
    fn a_package_not_named_by_protocol_and_major_is_none() {
        for name in ["yori", "yori.client", "yori.client.1", "yori.client.m0", "yori.client.m01", "yori.Client.m1"] {
            assert_eq!(Package::parse(name), None, "{name}");
        }
        for name in ["other.client.m1", "yori.client.m1.extra", "yori.client.mx", "yori..m1", "yori.1client.m1"] {
            assert_eq!(Package::parse(name), None, "{name}");
        }
    }
}
