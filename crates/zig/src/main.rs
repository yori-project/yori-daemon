//! `yori-zig`: the pinned Zig, for `yori-vt`'s build and the static builds.
//!
//!   yori-zig zig                      find the pinned Zig, else install
//!                                     it; print its path, the only thing
//!                                     on standard output
//!   yori-zig zig-checksums VERSION    print the lines for zig.env, each
//!                                     tarball's signature verified
//!
//! Its modules are the ones `yori-vt`'s build script follows, linked into
//! that crate's `build/`, so each rule is written once and tested here.

mod cache_entry;
mod download;
mod pins_file;
mod sha256;
mod unpack;
mod zig_checksums;
mod zig_install;
mod zig_pins;
mod zig_release;

use std::path::Path;
use std::process::ExitCode;

use zig_pins::ZigPins;
use zig_release::ZigSystem;

/// The Zig pins this repository builds with.
const PINS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/zig.env");

const USAGE: &str = "usage: yori-zig zig | zig-checksums VERSION";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["zig"] => zig(),
        ["zig-checksums", version] => zig_checksums::print_zig_lines(version),
        _ => Err(USAGE.to_string()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yori-zig: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Print the pinned Zig's path, installing it first if no Zig is found.
fn zig() -> Result<(), String> {
    let pins = ZigPins::read(Path::new(PINS))?;
    let system = ZigSystem::new(std::env::consts::ARCH, std::env::consts::OS)?;
    let zig = zig_install::zig_for(&pins, &system)?;
    println!("{}", zig.display());
    Ok(())
}
