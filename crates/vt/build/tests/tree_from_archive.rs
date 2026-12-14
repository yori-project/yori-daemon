use super::*;
use crate::scratch::Scratch;
use crate::tree_hash::tree_sha256;
use flate2::Compression;
use flate2::write::GzEncoder;
use std::fs::File;
use tar::{Builder, Header};

/// The tree `tree_hash`'s own test works out by hand.
const SMALL_TREE: &str = "fc4121f173095779f9774bfc03bb496683c0b9ed73f58fb19e9f0958831c00eb";

fn write_file_entry(tar: &mut Builder<GzEncoder<File>>, path: &str, mode: u32, bytes: &[u8]) {
    let mut header = Header::new_ustar();
    header.set_size(bytes.len() as u64);
    header.set_mode(mode);
    header.set_entry_type(EntryType::Regular);
    header.set_cksum();
    tar.append_data(&mut header, path, bytes).unwrap();
}

#[test]
fn archive_preserves_execute_bits_across_platforms() {
    let scratch = Scratch::new("archive-small");
    let archive = scratch.path.join("small.tar.gz");
    {
        let gz = GzEncoder::new(File::create(&archive).unwrap(), Compression::fast());
        let mut tar = Builder::new(gz);
        let mut dir = Header::new_ustar();
        dir.set_size(0);
        dir.set_mode(0o755);
        dir.set_entry_type(EntryType::Directory);
        dir.set_cksum();
        tar.append_data(&mut dir, "ghostty-test/empty/", &[][..]).unwrap();

        write_file_entry(&mut tar, "ghostty-test/a/b", 0o644, b"x\n");
        write_file_entry(&mut tar, "ghostty-test/c/d/e", 0o644, b"");
        write_file_entry(&mut tar, "ghostty-test/a-b", 0o755, b"#!/bin/sh\n");
        tar.into_inner().unwrap().finish().unwrap();
    }
    assert_eq!(tree_sha256(tree_from_archive(&archive).unwrap()), SMALL_TREE);
}

#[test]
fn archive_refuses_symlinks() {
    let scratch = Scratch::new("archive-symlink");
    let archive = scratch.path.join("link.tar.gz");
    {
        let gz = GzEncoder::new(File::create(&archive).unwrap(), Compression::fast());
        let mut tar = Builder::new(gz);
        write_file_entry(&mut tar, "ghostty-test/a/b", 0o644, b"x\n");
        let mut link = Header::new_ustar();
        link.set_size(0);
        link.set_mode(0o777);
        link.set_entry_type(EntryType::Symlink);
        link.set_cksum();
        tar.append_link(&mut link, "ghostty-test/link", "a/b").unwrap();
        tar.into_inner().unwrap().finish().unwrap();
    }
    let Err(message) = tree_from_archive(&archive) else { panic!("a symlink was accepted") };
    assert!(message.contains("neither a plain file nor a folder"), "{message}");
}
