use super::*;

const COMMIT: &str = "83fb95624b0439ee660c2679b43b38c8b63769cd";

/// The names the build made before its modules were split out, read from
/// a cache it filled: a change here would orphan every machine's cache.
#[test]
fn the_stamp_and_entry_name_are_todays() {
    let options = zig_options("aarch64-apple-darwin", "aarch64-apple-darwin").unwrap();
    let stamp = stamp_text(COMMIT, "0.17.0", "aarch64-apple-darwin", &options);
    assert_eq!(
        stamp,
        "ghostty 83fb95624b0439ee660c2679b43b38c8b63769cd\nzig 0.17.0\ntarget aarch64-apple-darwin\n\
         options -Demit-lib-vt -Doptimize=ReleaseFast -Dcpu=baseline -Dvt-features=-kitty_graphics -Demit-xcframework=false\n\
         layout static\n"
    );
    assert_eq!(entry_name(&stamp), "dfafbe6b61eedc73");
}

#[test]
fn a_cross_build_names_zigs_target() {
    let musl = zig_options("x86_64-unknown-linux-musl", "aarch64-apple-darwin").unwrap();
    assert_eq!(musl.last().unwrap(), "-Dtarget=x86_64-linux-musl");
    let stamp = stamp_text(COMMIT, "0.17.0", "x86_64-unknown-linux-musl", &musl);
    assert_eq!(entry_name(&stamp), "c8c6e5926a32607b");
    let arm = zig_options("aarch64-unknown-linux-musl", "aarch64-apple-darwin").unwrap();
    assert_eq!(entry_name(&stamp_text(COMMIT, "0.17.0", "aarch64-unknown-linux-musl", &arm)), "59a3bc6f07f9b573");
}

#[test]
fn an_unknown_target_is_refused() {
    assert!(zig_options("riscv64gc-unknown-linux-gnu", "aarch64-apple-darwin").is_err());
}

#[test]
fn the_library_file_name() {
    assert_eq!(static_lib_name("x86_64-unknown-linux-musl"), "libghostty-vt.a");
    assert_eq!(static_lib_name("x86_64-pc-windows-msvc"), "ghostty-vt.lib");
    assert_eq!(ghostty_static_lib_name("x86_64-unknown-linux-musl"), "libghostty-vt.a");
    assert_eq!(ghostty_static_lib_name("x86_64-pc-windows-msvc"), "ghostty-vt-static.lib");
}
