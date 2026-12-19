//! `yori-pins`: this repository's tooling for `crates/vt/pins.env`.
//!
//!   yori-pins check                    the Ghostty submodule and the pins
//!                                      agree, in commit and tree
//!   yori-pins package                  yori-vt packages for crates.io,
//!                                      with no Ghostty source
//!
//!   yori-pins record-watches | restore-watches   native CI input times
//!
//! It compiles crates/vt's build modules in place, and those of
//! `crates/zig` they use, so each rule the build follows is written once
//! and tested here. It takes a module only if it uses all of it outside
//! its tests, and one it uses only in tests under `#[cfg(test)]`.

#[path = "../../vt/build/git_fence.rs"]
mod git_fence;
#[path = "../../vt/build/git_watch.rs"]
mod git_watch;
#[path = "../../vt/build/pins.rs"]
mod pins;
#[path = "../../zig/src/pins_file.rs"]
mod pins_file;
#[path = "../../zig/src/sha256.rs"]
mod sha256;
#[path = "../../vt/build/source.rs"]
mod source;
#[cfg(test)]
#[path = "../../vt/build/stamp.rs"]
mod stamp;
#[cfg(test)]
#[path = "../../vt/build/tree_from_archive.rs"]
mod tree_from_archive;
#[cfg(test)]
#[path = "../../vt/build/tree_from_folder.rs"]
mod tree_from_folder;
#[path = "../../vt/build/tree_hash.rs"]
mod tree_hash;
#[cfg(test)]
#[path = "../../zig/src/unpack.rs"]
mod unpack;

mod archive_attributes;
mod check;
mod package_check;
mod portable_paths;
#[cfg(test)]
mod scratch;
mod tree_from_git;
mod watched_times;

use std::path::Path;
use std::process::ExitCode;

/// The pins this repository builds with.
const PINS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../vt/pins.env");

const USAGE: &str = "usage: yori-pins check | package | record-watches | restore-watches";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["check"] => check::check(Path::new(PINS)),
        ["record-watches"] => watched_times::record_watches(),
        ["restore-watches"] => watched_times::restore_watches(),
        ["package"] => package_check::check_package(),
        _ => Err(USAGE.to_string()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yori-pins: {e}");
            ExitCode::FAILURE
        }
    }
}
