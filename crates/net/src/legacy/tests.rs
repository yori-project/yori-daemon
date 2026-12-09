//! Legacy held to the golden bytes captured from 0.1.1
//! (`golden/0.1.1/`), in two kinds of test:
//!
//! - **legacy and the golden bytes** (`legacy_*`): legacy's samples
//!   encode to their golden file's bytes, and those decode to them. These
//!   stay as long as legacy does.
//! - **0.1.1 and legacy** (`release_*`): 0.1.1's own types, which this
//!   crate's live types still are, read legacy's samples to the same
//!   values, field by field (their `Debug`), and encode them back to the
//!   same bytes, which are the golden file's; and legacy reads 0.1.1's own
//!   samples alike. With `YORI_GOLDEN=write` they write the golden files
//!   instead. Once a live type stops being 0.1.1's, its test here goes,
//!   and the golden bytes alone hold legacy.
//!
//! A constant whose bytes only a live connection shows (a label, an ALPN
//! name, a close code) is kept in a golden text file, `NAME = value` a
//! line (`yori_golden::listed`), and 0.1.1's own is checked equal to legacy's: in
//! its own module's tests where it is private there.
//!
//! The trust store's files have no frozen copy (their readers stay
//! Yori's own): they are captured from the live writer alone
//! ([`trust_file`]).

mod code;
mod direct;
pub(crate) mod key;
pub(crate) mod moving;
mod nearby;
mod pair;
mod pair_code;
pub(crate) mod probe;
mod quic;
mod relay;
mod trust_file;

use yori_golden::GoldenFolder;

pub(crate) fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.1"))
}

/// Bytes as Rust writes them, `b"yori"`, for `yori_golden::listed`.
fn bytes(constant: &[u8]) -> String {
    format!("b\"{}\"", constant.escape_ascii())
}

/// Bytes as lower-case hex digits, for `yori_golden::listed`.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
