#!/usr/bin/env bash
# Run a command with `YORI_BIN` naming a copy of this checkout's `yori`,
# built now, and `YORI_RELAY_BIN` the relay program, `yori-relay`, that
# the tests and scenarios run: the one it names already, else the latest
# release's (or the one `YORI_RELAY_RELEASE` names), fetched and checked
# by the scenario runner (`yori-scenario fetch yori-relay`):
#
#   scripts/with-test-yori.sh cargo nextest run
#
# cargo-nextest gives each test a process of its own, and each that needs
# `yori` would run `cargo build` for it. On macOS every such build, one
# that compiles nothing too, removes `target/debug/yori` and puts it back,
# so a test starting it at that moment finds no file. Cargo never touches
# the copy, and with the variables set the tests run no build of their
# own.
set -euo pipefail

# A scratch daemon must never see the terminal token of the developer running the suite.
unset YORI_TERMINAL_TOKEN

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo"

# As every test build asks for them (docs/engineering/testing.md, "One build").
cargo build --quiet --locked --workspace --bin yori --bin yori-scenario
target="$(cd "${CARGO_TARGET_DIR:-target}" && pwd -P)"
kept="$target/test-yori"
mkdir -p "$kept"
# Renamed into place, so a run that started earlier keeps the one it runs.
cp "$target/debug/yori" "$kept/.yori.$$"
mv "$kept/.yori.$$" "$kept/yori"
relay="${YORI_RELAY_BIN:-}"
if [ -z "$relay" ]; then
    relay="$("$target/debug/yori-scenario" fetch yori-relay)"
fi
YORI_BIN="$kept/yori" YORI_RELAY_BIN="$relay" exec "$@"
