#!/usr/bin/env bash
# The pinned Zig as a C compiler and linker for one target:
#
#   scripts/zig-cc/zig-cc.sh <zig target> [cc arguments]
#
# The static Linux builds for servers (`just server-builds`) compile their
# C code (ring's) with it (CC_<target>), and the x86_64 one links with it
# (.cargo/config.toml names the wrapper beside this); Zig brings its own
# musl, so the binary needs nothing from the machine it runs on. The
# aarch64 one is linked by Rust's own lld instead (.cargo/config.toml says
# why).
#
# Zig is found as yori-vt's build script finds it: YORI_ZIG, else
# $YORI_ZIG_PREINSTALLED/<version>/zig, else
# ${YORI_ZIG_ROOT:-${XDG_CACHE_HOME:-~/.cache}/yori/zig}/<version>/zig,
# the version read from crates/zig/zig.env here rather than through
# `yori-zig`: cargo runs this for every C compile and link, where starting
# a Rust program each time would cost more than the compile, and it only
# finds Zig, which `just zig` has installed.
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
target="$1"
shift
zig="${YORI_ZIG:-}"
if [ -z "$zig" ]; then
    version="$(sed -n 's/^ZIG_VERSION=//p' "$repo/crates/zig/zig.env" | tail -n 1)"
    zig="${YORI_ZIG_ROOT:-${XDG_CACHE_HOME:-$HOME/.cache}/yori/zig}/$version/zig"
    if [ -n "${YORI_ZIG_PREINSTALLED:-}" ] && [ -x "$YORI_ZIG_PREINSTALLED/$version/zig" ]; then
        zig="$YORI_ZIG_PREINSTALLED/$version/zig"
    fi
fi
# cc-rs names the target in Rust's words too (`--target=x86_64-unknown-
# linux-musl`), which Zig can't read: Zig gets its own `-target` instead.
# rustc asks the linker of a release build for `-Wl,-O1`, a level Zig's
# linker no longer takes: it ignores it and warns, so it isn't passed.
args=()
for a in "$@"; do
    case "$a" in
        --target=* | -Wl,-O1) ;;
        *) args+=("$a") ;;
    esac
done
exec "$zig" cc -target "$target" "${args[@]}"
