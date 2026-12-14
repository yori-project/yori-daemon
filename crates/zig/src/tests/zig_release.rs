use super::*;

#[test]
fn each_pinned_systems_file_and_key() {
    let cases = [
        ("x86_64", "linux", "zig-x86_64-linux-0.17.0.tar.xz", "ZIG_SHA256_X86_64_LINUX", "zig"),
        ("aarch64", "linux", "zig-aarch64-linux-0.17.0.tar.xz", "ZIG_SHA256_AARCH64_LINUX", "zig"),
        ("x86_64", "macos", "zig-x86_64-macos-0.17.0.tar.xz", "ZIG_SHA256_X86_64_MACOS", "zig"),
        ("aarch64", "macos", "zig-aarch64-macos-0.17.0.tar.xz", "ZIG_SHA256_AARCH64_MACOS", "zig"),
        ("x86_64", "windows", "zig-x86_64-windows-0.17.0.zip", "ZIG_SHA256_X86_64_WINDOWS", "zig.exe"),
        ("aarch64", "windows", "zig-aarch64-windows-0.17.0.zip", "ZIG_SHA256_AARCH64_WINDOWS", "zig.exe"),
    ];
    for (arch, os, file, key, bin) in cases {
        let system = ZigSystem::new(arch, os).unwrap();
        assert_eq!(system.tarball("0.17.0"), file);
        assert_eq!(system.checksum_key(), key);
        assert_eq!(system.binary_name(), bin);
    }
}

#[test]
fn an_unpinned_system_is_refused() {
    assert!(ZigSystem::new("riscv64", "linux").is_err());
    assert!(ZigSystem::new("x86_64", "freebsd").is_err());
}

#[test]
fn the_mirror_list_keeps_only_https_lines() {
    let text = "https://one.example/zig\n\nhttp://plain.example\n# note\nhttps://two.example/\n";
    assert_eq!(mirror_list(text), ["https://one.example/zig", "https://two.example"]);
}

#[test]
fn mirrors_in_the_order_given_then_ziglang_last() {
    let servers = servers_to_try(vec!["https://b.example".into(), "https://a.example".into()], None);
    let urls: Vec<String> = servers.iter().map(|s| s.url("0.17.0", "zig.tar.xz")).collect();
    assert_eq!(
        urls,
        [
            "https://b.example/zig.tar.xz?source=yori-vt",
            "https://a.example/zig.tar.xz?source=yori-vt",
            "https://ziglang.org/download/0.17.0/zig.tar.xz",
        ]
    );
}

#[test]
fn with_no_list_ziglang_alone() {
    let urls: Vec<String> = servers_to_try(Vec::new(), None).iter().map(|s| s.url("0.17.0", "f")).collect();
    assert_eq!(urls, ["https://ziglang.org/download/0.17.0/f"]);
}

#[test]
fn zig_mirror_alone_when_set() {
    let servers = servers_to_try(vec!["https://a.example".into()], Some("https://own.example/zig/".into()));
    let urls: Vec<String> = servers.iter().map(|s| s.url("0.17.0", "f.minisig")).collect();
    assert_eq!(urls, ["https://own.example/zig/f.minisig"]);
}
