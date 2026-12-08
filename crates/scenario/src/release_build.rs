//! A release's `yori` that says it is an older release (S-120): the version
//! stamped into it rewritten, so the real release is newer than what a machine
//! runs and an update installs it, checked with the key built into the build.
//!
//! The stamp is rewritten in place, as the build salt is
//! (`machine::salted`): only its version changes, to one as long as the
//! old, so nothing else in the binary moves.

use anyhow::{Result, bail};
use yori_proto::release::ReleaseVersion;

/// An older version than `version` that is written as long as it is: the
/// patch before, else the minor or major before (`0.4.10` to `0.3.10`).
pub(crate) fn older_as_long(version: ReleaseVersion) -> Option<ReleaseVersion> {
    let ReleaseVersion { major, minor, patch } = version;
    let length = version.to_string().len();
    [
        patch.checked_sub(1).map(|patch| ReleaseVersion { major, minor, patch }),
        minor.checked_sub(1).map(|minor| ReleaseVersion { major, minor, patch }),
        major.checked_sub(1).map(|major| ReleaseVersion { major, minor, patch }),
    ]
    .into_iter()
    .flatten()
    .find(|older| older.to_string().len() == length)
}

/// The stamp of the released build of `version` that takes the place of
/// `holds` (what the build holds now, `0.4.38+acc8b52`): its commit kept.
fn released_stamp(holds: &str, version: ReleaseVersion) -> Result<String> {
    let Some((release, commit)) = holds.split_once('+') else {
        bail!("the build says it is {holds:?}, with no commit: it can't stand in for a release");
    };
    let version = version.to_string();
    if version.len() != release.len() {
        bail!("{version} isn't written as long as {release}: the build's stamp can't be rewritten in place");
    }
    Ok(format!("{version}+{commit}"))
}

/// The bytes of a `yori` that holds `holds` (`0.4.38+acc8b52`), as the
/// released build of `version`: every copy of its stamp rewritten.
pub(crate) fn released_as(bytes: &[u8], holds: &str, version: ReleaseVersion) -> Result<Vec<u8>> {
    let stamp = released_stamp(holds, version)?;
    let (old, new) = (holds.as_bytes(), stamp.as_bytes());
    let mut bytes = bytes.to_vec();
    let mut rewritten = 0;
    let mut at = 0;
    while at + old.len() <= bytes.len() {
        if &bytes[at..at + old.len()] == old {
            bytes[at..at + old.len()].copy_from_slice(new);
            rewritten += 1;
            at += old.len();
        } else {
            at += 1;
        }
    }
    if rewritten == 0 {
        bail!("the build doesn't hold {holds:?} anywhere: its stamp wasn't rewritten");
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(v: &str) -> ReleaseVersion {
        ReleaseVersion::parse(v).unwrap()
    }

    #[test]
    fn release_build_is_stamped_as_an_older_released_version_of_the_same_length() {
        assert_eq!(older_as_long(version("0.4.38")), Some(version("0.4.37")));
        assert_eq!(older_as_long(version("0.4.10")), Some(version("0.3.10")));
        assert_eq!(older_as_long(version("1.0.0")), Some(version("0.0.0")));
        assert_eq!(older_as_long(version("0.0.0")), None);

        let holds = "0.4.38+acc8b52";
        let bytes = format!("before {holds} between {holds} after 0.4.38 alone");
        let stamped = released_as(bytes.as_bytes(), holds, version("0.4.37")).unwrap();
        let stamp = "0.4.37+acc8b52";
        assert_eq!(String::from_utf8(stamped).unwrap(), format!("before {stamp} between {stamp} after 0.4.38 alone"));
        let read = yori_version::Version::parse(stamp);
        assert_eq!((read.release, read.released), ("0.4.37", true));

        assert!(released_as(b"nothing here", holds, version("0.4.37")).is_err());
        assert!(released_as(bytes.as_bytes(), holds, version("0.4.100")).is_err(), "a longer stamp");
        assert!(released_as(b"0.4.17", "0.4.17", version("0.4.16")).is_err(), "a build with no commit");
    }
}
