//! The app's file of a stand-in release (`Yori-macos-aarch64.zip`): a zip
//! holding what `yori update` unpacks and runs from a real one, a stand-in
//! `yori-app` and a stand-in `yori-app-install`, so an update on a Mac
//! with an installed app goes as it would with a real release.

/// The zip of a stand-in app of `version`: `yori-app`, which says its
/// version, and `yori-app-install`, which installs it as the real
/// installer's `app` does (`yori-app-install app <yori-app> <install
/// folder>`, into `Yori.app` in `$YORI_APPS_DIR`) and says so.
pub(super) fn zipped_app(version: &str) -> Vec<u8> {
    let app = format!("#!/bin/sh\n# The scenarios' stand-in for the app.\necho 'yori-app {version} (stand-in)'\n");
    let installer = format!(
        r#"#!/bin/sh
# The scenarios' stand-in for the app's installer: it installs the app it
# is given as the app's bundle would hold it.
set -eu
[ "$1" = app ] || {{ echo "yori-app-install: only app is stood in for" >&2; exit 2; }}
bundle="${{YORI_APPS_DIR:?}}/Yori.app"
mkdir -p "$bundle/Contents/MacOS"
cp "$2" "$bundle/Contents/MacOS/yori-app"
echo "installed Yori {version} to $bundle (stand-in)"
"#
    );
    stored_zip(&[("yori-app", app.as_bytes()), ("yori-app-install", installer.as_bytes())])
}

/// The date every file is given: 1980-01-01, the first a zip holds, packed
/// (day 1, month 1, year 0).
const ZIP_EPOCH: u16 = (1 << 5) | 1;

/// The zip's "made by": Unix (3), format 2.0, so the external attributes
/// carry each file's mode and an unzip keeps them executable.
const MADE_BY_UNIX: u16 = (3 << 8) | 20;

/// What a reader needs: format 1.0, files stored as they are.
const NEEDED: u16 = 10;

/// Each file's mode: a regular file anyone may run.
const EXECUTABLE: u32 = 0o100_755;

/// A zip of `files` (name, bytes), each stored uncompressed and executable.
fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut zip, mut directory) = (Vec::new(), Vec::new());
    for (name, bytes) in files {
        let at = zip.len() as u32;
        let shared = shared_fields(name, bytes);
        zip.extend(0x0403_4b50u32.to_le_bytes());
        zip.extend(NEEDED.to_le_bytes());
        zip.extend(&shared);
        zip.extend(name.as_bytes());
        zip.extend(*bytes);
        directory.extend(0x0201_4b50u32.to_le_bytes());
        directory.extend(MADE_BY_UNIX.to_le_bytes());
        directory.extend(NEEDED.to_le_bytes());
        directory.extend(&shared);
        // No comment, on the first disk, no internal attributes.
        directory.extend([0u8; 6]);
        directory.extend((EXECUTABLE << 16).to_le_bytes());
        directory.extend(at.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let (directory_at, count) = (zip.len() as u32, files.len() as u16);
    zip.extend(&directory);
    zip.extend(0x0605_4b50u32.to_le_bytes());
    // This disk and the directory's are the first.
    zip.extend([0u8; 4]);
    zip.extend(count.to_le_bytes());
    zip.extend(count.to_le_bytes());
    zip.extend((directory.len() as u32).to_le_bytes());
    zip.extend(directory_at.to_le_bytes());
    // No comment.
    zip.extend([0u8; 2]);
    zip
}

/// The fields a file's local header and its directory entry share, from
/// its flags to its extra field's length: stored, dated the zip epoch.
fn shared_fields(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut fields = Vec::new();
    // No flags, stored, at midnight.
    fields.extend([0u8; 6]);
    fields.extend(ZIP_EPOCH.to_le_bytes());
    fields.extend(crc32(bytes).to_le_bytes());
    fields.extend((bytes.len() as u32).to_le_bytes());
    fields.extend((bytes.len() as u32).to_le_bytes());
    fields.extend((name.len() as u16).to_le_bytes());
    // No extra field.
    fields.extend([0u8; 2]);
    fields
}

/// The CRC-32 a zip checks each file against (IEEE, reflected).
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}
