#!/usr/bin/env bash
# Build a package of the workspace statically for Linux, x86_64 and
# aarch64:
#
#   scripts/static-builds.sh <package>
#   scripts/static-builds.sh --into <folder> <package>
#   scripts/static-builds.sh --target-dir <folder> <package>
#
# Each is `<arch>-unknown-linux-musl`, release, the pinned Zig as the C
# compiler, and as the linker for x86_64 (Rust's own lld and musl for
# aarch64: scripts/zig-cc, .cargo/config.toml), so it runs on any Linux of
# that architecture, whatever its libc. Each build stays where cargo
# builds it, target/<arch>-unknown-linux-musl/release/, for the caller to
# take. With `--into <folder>`, each is also copied to
# <folder>/linux-<arch>/<package>, written beside the old one and renamed
# over it, so a program starting it then never finds half a file. With
# `--target-dir <folder>`, cargo builds into that folder instead, apart
# from the workspace's own builds (no recipe sets a `CARGO_*` variable).
#
# The first time, rustup fetches each target's standard library
# (`rustup target add`), which needs the network. YORI_SERVER_ARCHES
# builds only those (`x86_64`, `aarch64`).
set -euo pipefail

into=""
own_target_dir=""
case "${1:-}" in
    --into)
        into="${2:?--into takes a folder}"
        shift 2
        ;;
    --target-dir)
        own_target_dir="${2:?--target-dir takes a folder}"
        shift 2
        ;;
esac
package="${1:?which package to build: scripts/static-builds.sh [--into <folder> | --target-dir <folder>] <package>}"
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target_dir="${CARGO_TARGET_DIR:-$repo/target}"
cargo_target_dir=()
if [ -n "$own_target_dir" ]; then
    mkdir -p "$own_target_dir"
    target_dir="$(cd "$own_target_dir" && pwd)"
    cargo_target_dir=(--target-dir "$target_dir")
fi
YORI_ZIG="$(cd "$repo" && cargo run --locked --quiet --bin yori-zig -- zig)"
export YORI_ZIG

for arch in ${YORI_SERVER_ARCHES:-x86_64 aarch64}; do
    target="$arch-unknown-linux-musl"
    if ! rustup target list --installed | grep -qx "$target"; then
        echo "adding the $target target (rustup fetches its standard library)"
        rustup target add "$target"
    fi
    echo "building $package for $arch Linux (static, release)"
    cc_var="CC_${target//-/_}"
    (cd "$repo" && env "$cc_var=$repo/scripts/zig-cc/$arch-linux-musl" \
        cargo build --release --locked -p "$package" --target "$target" ${cargo_target_dir[@]+"${cargo_target_dir[@]}"})
    [ -n "$into" ] || continue
    built="$target_dir/$target/release/$package"
    dest="$into/linux-$arch"
    mkdir -p "$dest"
    cp "$built" "$dest/.$package.new"
    chmod 755 "$dest/.$package.new"
    mv -f "$dest/.$package.new" "$dest/$package"
    echo "  $dest/$package ($(du -h "$dest/$package" | cut -f 1))"
done
