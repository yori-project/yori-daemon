#!/usr/bin/env bash
# `just m2-bridge`: the proof, with a real M2 build, that installing a
# new build loses no terminal of an M2 daemon (requirement 20). An M2 build's
# daemon, with terminals in a scratch home, is restarted onto this build
# (`yori restart`, which speaks to it in protocol version 2), and every
# terminal must be kept with its screen.
#
# Builds M2's `yori` (main before M3: $M2_COMMIT) once, in release mode,
# into target/m2-bridge/ (on disk, cached by commit: only the binary is
# kept), then runs the ignored CLI integration test that uses it
# (crates/yori/tests/restart.rs, `an_m2_build_hands_every_terminal_…`).
# Its cost (a second release build) keeps it out of `cargo test`: it runs
# by hand, or in the coordinator's soak.
#
# M2's Ghostty commit must be checked out in vendor/ghostty
# (`git submodule update --init`).
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
commit="$(git -C "$repo" rev-parse --verify "${M2_COMMIT:-58cc152d03be22449d2941e3ecaf86e82a53c799}^{commit}")"
target_dir="${CARGO_TARGET_DIR:-$repo/target}"
cache="$target_dir/m2-bridge"
bin="$cache/yori-$commit"

if [ ! -x "$bin" ]; then
    echo "building M2's yori ($commit) into $cache"
    src="$cache/src-$commit"
    rm -rf "$src" "$cache/target"
    mkdir -p "$src"
    git -C "$repo" archive "$commit" | tar -x -C "$src"
    ghostty="$(git -C "$repo" ls-tree "$commit" vendor/ghostty | awk '{print $3}')"
    mkdir -p "$src/vendor/ghostty"
    if ! git -C "$repo/vendor/ghostty" cat-file -e "$ghostty^{commit}" 2>/dev/null; then
        echo "vendor/ghostty doesn't have M2's Ghostty commit $ghostty: run \`git submodule update --init\`" >&2
        exit 1
    fi
    git -C "$repo/vendor/ghostty" archive "$ghostty" | tar -x -C "$src/vendor/ghostty"
    (cd "$src" && CARGO_TARGET_DIR="$cache/target" "$repo/scripts/capped.sh" cargo build --release --locked -p yori)
    cp "$cache/target/release/yori" "$bin.tmp"
    mv "$bin.tmp" "$bin"
    rm -rf "$src" "$cache/target"
fi

cd "$repo"
# Built as `just check`'s test build built it (docs/engineering/testing.md,
# "One build"): the whole workspace, only this test of the command
# line's `restart` tests.
YORI_M2_BIN="$bin" scripts/capped.sh cargo nextest run --locked --run-ignored only --no-capture \
    -E 'package(yori) & test(=restart::an_m2_build_hands_every_terminal_over_to_this_one_with_its_screen)'
