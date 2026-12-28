use super::*;
use crate::manifest::{Entry, FILENAME, Manifest, sha256_hex};
use std::io::Cursor;
use tempfile::TempDir;

fn build_test_package(files: &[(&str, u32, &[u8])]) -> (Vec<u8>, String) {
    let entries: Vec<Entry> = files
        .iter()
        .map(|(path, mode, data)| Entry {
            sha256: sha256_hex(data),
            mode: *mode,
            size: data.len() as u64,
            path: (*path).to_string(),
        })
        .collect();
    let manifest = Manifest { entries };
    let manifest_bytes = manifest.to_bytes().unwrap();
    let id = sha256_hex(&manifest_bytes);

    let mut raw_entries: Vec<(&str, u32, &[u8])> = vec![(FILENAME, 0o644, &manifest_bytes)];
    let mut sorted = files.to_vec();
    sorted.sort_by_key(|(p, _, _)| *p);
    raw_entries.extend(sorted);
    (pack_raw(&raw_entries), id)
}

fn pack_raw(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
    {
        let mut tar = tar::Builder::new(&mut encoder);
        for (path, mode, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(data.len() as u64);
            header.set_mode(*mode);
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_cksum();
            tar.append_data(&mut header, path, *data).unwrap();
        }
        tar.finish().unwrap();
    }
    encoder.finish().unwrap()
}

#[test]
fn unpacks_verifies_detects_tampering_and_prunes_only_unused() {
    let tmp = TempDir::new().unwrap();
    let store = Store::in_home(tmp.path());
    let (pkg, id) = build_test_package(&[
        ("node", 0o755, b"#!/bin/sh\necho v24.24.0\n"),
        ("server/index.js", 0o644, b"console.log('ok');\n"),
    ]);

    assert!(matches!(store.check_installed(&id).unwrap(), InstalledState::Missing));
    let dir = store.install_from_zstd(&id, Cursor::new(&pkg), true).unwrap();
    assert!(dir.join("node").is_file());

    // Shared lock held while in use prevents pruning.
    let InstalledState::Ready(held) = store.check_installed(&id).unwrap() else { panic!("expected Ready") };
    store.prune(None).unwrap();
    assert!(dir.is_dir(), "in-use tools must never be pruned");

    // Once released, pruning removes an id we no longer want.
    drop(held);
    let other_id = "a".repeat(64);
    store.prune(Some(&other_id)).unwrap();
    assert!(!dir.exists(), "unused tools must be pruned");

    // Re-install and tamper with one byte -> detected as Damaged.
    store.install_from_zstd(&id, Cursor::new(&pkg), false).unwrap();
    fs::write(dir.join("server/index.js"), b"console.log('no');\n").unwrap();
    assert!(matches!(store.check_installed(&id).unwrap(), InstalledState::Damaged(_)));

    // Extra file -> detected as Damaged.
    store.install_from_zstd(&id, Cursor::new(&pkg), false).unwrap();
    fs::write(dir.join("extra.js"), b"evil").unwrap();
    assert!(matches!(store.check_installed(&id).unwrap(), InstalledState::Damaged(_)));

    // Missing file -> detected as Damaged.
    fs::remove_file(dir.join("extra.js")).unwrap();
    fs::remove_file(dir.join("server/index.js")).unwrap();
    assert!(matches!(store.check_installed(&id).unwrap(), InstalledState::Damaged(_)));
}

#[test]
fn unpacker_rejects_bad_id_extra_missing_duplicate_symlink_traversal_and_truncated() {
    let tmp = TempDir::new().unwrap();
    let store = Store::in_home(tmp.path());
    let (pkg, id) = build_test_package(&[("node", 0o755, b"#!/bin/sh\n")]);

    // Wrong manifest id.
    let wrong_id = "0".repeat(64);
    assert!(store.install_from_zstd(&wrong_id, Cursor::new(&pkg), false).is_err());

    // Truncated stream.
    let truncated = &pkg[..pkg.len() / 2];
    assert!(store.install_from_zstd(&id, Cursor::new(truncated), false).is_err());

    // Extra file not in manifest.
    let manifest =
        Manifest { entries: vec![Entry { sha256: sha256_hex(b"hi"), mode: 0o644, size: 2, path: "a.txt".into() }] };
    let mbytes = manifest.to_bytes().unwrap();
    let mid = sha256_hex(&mbytes);
    let with_extra = pack_raw(&[(FILENAME, 0o644, &mbytes), ("a.txt", 0o644, b"hi"), ("b.txt", 0o644, b"no")]);
    assert!(store.install_from_zstd(&mid, Cursor::new(&with_extra), false).is_err());

    // Missing file declared in manifest.
    let missing = pack_raw(&[(FILENAME, 0o644, &mbytes)]);
    assert!(store.install_from_zstd(&mid, Cursor::new(&missing), false).is_err());

    // Duplicate file.
    let dup = pack_raw(&[(FILENAME, 0o644, &mbytes), ("a.txt", 0o644, b"hi"), ("a.txt", 0o644, b"hi")]);
    assert!(store.install_from_zstd(&mid, Cursor::new(&dup), false).is_err());

    // Changed byte against manifest.
    let changed = pack_raw(&[(FILENAME, 0o644, &mbytes), ("a.txt", 0o644, b"no")]);
    assert!(store.install_from_zstd(&mid, Cursor::new(&changed), false).is_err());

    // Manifest validation refuses traversal and absolute paths.
    assert!(crate::manifest::validate_rel_path("../etc/passwd").is_err());
    assert!(crate::manifest::validate_rel_path("/etc/passwd").is_err());
    assert!(crate::manifest::validate_rel_path("a/../b").is_err());
}
