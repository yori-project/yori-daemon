//! Legacy's fingerprints as Yori's own.

use crate::legacy::Fingerprint;

impl From<Fingerprint> for crate::Fingerprint {
    fn from(fingerprint: Fingerprint) -> crate::Fingerprint {
        crate::Fingerprint(fingerprint.0)
    }
}
