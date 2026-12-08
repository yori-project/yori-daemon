//! A release's version, as `ServerMsg::Release` tells it and builds say
//! it (`0.4.18`): read apart, so two can be compared as versions rather
//! than as text.

/// A release version: `major.minor.patch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReleaseVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl ReleaseVersion {
    /// `0.4.18`, or the release part of what a build says
    /// (`0.4.18+a1b2c3d.local`). `None` for anything but three numbers.
    pub fn parse(version: &str) -> Option<ReleaseVersion> {
        let release = version.split_once('+').map_or(version, |(release, _)| release);
        let mut numbers = release.split('.').map(|n| match n.bytes().all(|b| b.is_ascii_digit()) {
            true => n.parse::<u32>().ok(),
            false => None,
        });
        let version = ReleaseVersion { major: numbers.next()??, minor: numbers.next()??, patch: numbers.next()?? };
        numbers.next().is_none().then_some(version)
    }
}

impl std::fmt::Display for ReleaseVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// `latest` (what a daemon told, `ServerMsg::Release`) is a newer release
/// than the one a build that says `runs` is. Never when either can't be
/// read as a version.
pub fn is_newer(latest: &str, runs: &str) -> bool {
    match (ReleaseVersion::parse(latest), ReleaseVersion::parse(runs)) {
        (Some(latest), Some(runs)) => latest > runs,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CAPABILITIES, RELEASE_SINCE, ServerMsg, daemon_version, decode_on, encode_on};

    #[test]
    fn the_release_told_comes_after_every_other_message_and_only_for_a_peer_of_its_version_as_these_bytes() {
        // After the nearby watch's `NearbyEnded` (72).
        let out = ServerMsg::Release { latest: Some("0.4.18".into()) };
        // Channel 0, `Release` (73), Some, "0.4.18".
        let mut bytes = vec![0, 73, 1, 6];
        bytes.extend(b"0.4.18");
        assert_eq!(encode_on(0, &out).unwrap(), bytes);
        let unknown = ServerMsg::Release { latest: None };
        // Channel 0, `Release` (73), None.
        assert_eq!(encode_on(0, &unknown).unwrap(), [0, 73, 0]);
        for msg in [out, unknown] {
            assert_eq!((msg.since(), msg.id()), (RELEASE_SINCE, None), "{msg:?}");
            let frame = encode_on(0, &msg).unwrap();
            assert_eq!(decode_on::<ServerMsg>(&frame).unwrap(), (0, msg.clone()));
        }
        assert!(CAPABILITIES.contains(&"release"));
        let all: Vec<String> = CAPABILITIES.iter().map(|c| c.to_string()).collect();
        assert_eq!(daemon_version(RELEASE_SINCE, &all), RELEASE_SINCE);
    }

    #[test]
    fn versions_are_read_and_compared_as_numbers() {
        let v = ReleaseVersion::parse("0.4.18").unwrap();
        assert_eq!(v, ReleaseVersion { major: 0, minor: 4, patch: 18 });
        assert_eq!(v.to_string(), "0.4.18");
        assert_eq!(ReleaseVersion::parse("0.4.18+a1b2c3d.local"), Some(v));
        for bad in ["", "0.4", "0.4.18.1", "v0.4.18", "0.4.x", "0.4.+1", "0..1", "0.4.99999999999"] {
            assert_eq!(ReleaseVersion::parse(bad), None, "{bad:?}");
        }
        // As numbers: 0.4.9 is older than 0.4.10, which text order gets wrong.
        assert!(is_newer("0.4.10", "0.4.9+a1b2c3d"));
        assert!(is_newer("0.5.0", "0.4.18") && is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.4.18", "0.4.18+a1b2c3d.local"), "the same release");
        assert!(!is_newer("0.4.17", "0.4.18"), "an older one");
        assert!(!is_newer("soon", "0.4.18") && !is_newer("0.4.19", "unknown"));
    }
}
