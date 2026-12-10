//! The chat folder's files held to golden bytes:
//!
//! - **0.1.1's** ([`legacy`], `golden/0.1.1/chat/`): this release reads
//!   each golden file, through each kind's own reader, to what 0.1.1 meant,
//!   and writes it in this release's file major as it reads it, before
//!   anyone is answered. These stay while a client reads 0.1.1's files;
//!   legacy's own tests (`crate::legacy`) hold the frozen types to them.
//! - **This file major's** ([`this_major`], `golden/0.1.2/chat/`): this
//!   release writes each example through each kind's own writer as its
//!   golden file, and reads each golden file back to its example. Every
//!   later release of the major reads them.
//! - **A later release's** ([`later_release`]): what a later release of
//!   this file major adds (fields, and items of cases this release doesn't
//!   know) is written back as it was, and a file needing a feature this
//!   release lacks, or of a later major, is left as it is and refused in
//!   words.
//! - **Kept as they are** ([`as_is`]): the counters, marks and ids with no
//!   format of their own, for good.

mod as_is;
mod later_release;
mod legacy;
mod this_major;

use crate::session_chat::folder::chat_folder::{ChatFolder, Locked};
use crate::session_chat::folder::sessions::session_files::SessionFiles;
use crate::session_chat::scratch::ScratchHome;
use std::path::Path;
use yori_golden::GoldenFolder;

/// The machine and session whose files are written.
const MACHINE: [u8; 32] = [7; 32];
const SESSION: &str = "#1";
/// The chat whose files are written.
const CHAT: [u8; 32] = [5; 32];
/// The order a kept chat's file is named after.
const ORDER: u64 = 42;
/// The sequence a stillborn message is kept at, and the ciphertext it was
/// sealed as, which names its file.
const SEQUENCE: u64 = 3;
const CIPHERTEXT: &[u8] = b"sealed";
/// A counter, and a time in milliseconds since 1970, for the files that
/// hold one.
const COUNTER: u64 = 1234;
const AT: u64 = 1_700_000_000_123;

/// Devices of the examples.
const ANA: [u8; 32] = [0xa1; 32];
const BEN: [u8; 32] = [0xb2; 32];
const CAL: [u8; 32] = [0xc3; 32];
const DEE: [u8; 32] = [0xd4; 32];

/// This release's golden files.
fn this_release() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2"))
}

/// What the file `name` of `home`'s chat folder holds.
fn written(home: &ScratchHome, name: &Path) -> Vec<u8> {
    let path = home.0.join("chat").join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// Puts `bytes` as the file `name` of `home`'s chat folder.
fn put(home: &ScratchHome, name: &Path, bytes: &[u8]) {
    let path = home.0.join("chat").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, bytes).unwrap_or_else(|e| panic!("writing {}: {e}", path.display()));
}

fn locked(home: &ScratchHome) -> Locked {
    ChatFolder::open(&home.0).unwrap().lock().unwrap()
}

fn session() -> SessionFiles {
    SessionFiles::of(&MACHINE, SESSION)
}
