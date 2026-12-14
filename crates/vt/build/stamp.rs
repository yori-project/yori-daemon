//! What names a built library: Zig's options for a target, the stamp
//! written into its cache entry, and the entry's name, a hash of the stamp.
//! An entry can never be stale, since anything that changes the library
//! changes its name. The text must not change for the same inputs: every
//! machine's cache, and the release workflow's, is keyed on it.

/// Options passed to `zig build`, besides `--prefix`, the caches and the
/// target. Kitty graphics is left out: Yori doesn't show images in
/// terminals yet, and leaving it out drops the image decoder (wuffs) from
/// the link. Its sequences are still parsed and ignored. `-Dcpu=baseline`
/// keeps the library free of the build machine's CPU extensions (the SIMD
/// libraries pick their code paths at run time). `-Demit-xcframework=false`:
/// on macOS, lib-vt mode otherwise packages an Apple xcframework whenever
/// `xcodebuild` is on the PATH, which fails without a full Xcode; the
/// static library is linked and the xcframework never used.
const ZIG_OPTIONS: &[&str] = &[
    "-Demit-lib-vt",
    "-Doptimize=ReleaseFast",
    "-Dcpu=baseline",
    "-Dvt-features=-kitty_graphics",
    "-Demit-xcframework=false",
];

/// The folder, in an entry, that holds the static library and nothing else.
pub const STATIC_DIR: &str = "static";

/// The options for building for `target` on `host` (Rust triples).
pub fn zig_options(target: &str, host: &str) -> Result<Vec<String>, String> {
    let mut options: Vec<String> = ZIG_OPTIONS.iter().map(|s| s.to_string()).collect();
    if target != host {
        options.push(format!("-Dtarget={}", zig_target(target)?));
    }
    Ok(options)
}

/// The stamp an entry holds: every input that changes the library.
pub fn stamp_text(commit: &str, zig_version: &str, target: &str, options: &[String]) -> String {
    format!(
        "ghostty {commit}\nzig {zig_version}\ntarget {target}\noptions {}\nlayout {STATIC_DIR}\n",
        options.join(" ")
    )
}

/// The entry's folder name: FNV-1a, 64 bits, of the stamp, a name std's
/// hasher couldn't keep stable across Rust versions.
pub fn entry_name(stamp: &str) -> String {
    let hash =
        stamp.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, b| (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

/// The static library's file name in `static/`, as Cargo links it for `target`.
pub fn static_lib_name(target: &str) -> &'static str {
    if target.contains("-windows-msvc") { "ghostty-vt.lib" } else { "libghostty-vt.a" }
}

/// The static library's file name that Ghostty's `build.zig` installs into
/// `lib/`. On Windows, Ghostty names the static archive `ghostty-vt-static.lib`
/// so it doesn't collide with the DLL import library (`ghostty-vt.lib`).
pub fn ghostty_static_lib_name(target: &str) -> &'static str {
    if target.contains("-windows-") { "ghostty-vt-static.lib" } else { "libghostty-vt.a" }
}

/// Zig's name for a Rust target triple, for cross builds.
fn zig_target(target: &str) -> Result<String, String> {
    let arch = match target.split('-').next().unwrap_or_default() {
        arch @ ("x86_64" | "aarch64") => arch,
        "arm64" => "aarch64",
        _ => return Err(format!("no libghostty-vt build for {target}")),
    };
    let os = if target.contains("-apple-darwin") {
        "macos".to_string()
    } else if target.contains("-linux-") {
        format!("linux-{}", if target.ends_with("musl") { "musl" } else { "gnu" })
    } else if target.contains("-windows-") {
        format!("windows-{}", if target.ends_with("msvc") { "msvc" } else { "gnu" })
    } else {
        return Err(format!("no libghostty-vt build for {target}"));
    };
    Ok(format!("{arch}-{os}"))
}

#[cfg(test)]
#[path = "tests/stamp.rs"]
mod tests;
