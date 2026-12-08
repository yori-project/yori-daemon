#!/usr/bin/env bash
# The scenario runner, `yori-scenario`, built as `just check`'s test build
# built it, then run with these arguments (`just scenarios`, `just
# scenario`):
#
#   scripts/scenario.sh run S-004 S-050 --json
#   scripts/scenario.sh run --all
#   scripts/scenario.sh list
#
# Built with the whole workspace's features (`cargo build --workspace
# --bin yori-scenario --bin yori`), as every test build asks for what it
# runs (docs/engineering/testing.md, "One build"), so straight after
# `just check` nothing compiles, and after an edit only what changed. Run
# as the binary cargo built, not `cargo run -p yori-daemon-scenarios`,
# which resolves features for the runner alone and so builds every crate
# it reaches again. It runs with a copy of this checkout's `yori` and the
# relay program its variable names, else a release's
# (scripts/with-test-yori.sh): on macOS any cargo build in the checkout
# meanwhile replaces `target/debug/yori`, and a run's `yori` started then
# would find no file. The runner builds the static Linux build, when a
# scenario needs it, the same way before it runs anything. `list` needs
# neither program, so it runs the runner as it is.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo"

cargo build --locked --workspace --bin yori-scenario --bin yori
runner="$(cd "${CARGO_TARGET_DIR:-target}" && pwd -P)/debug/yori-scenario"
if [ "${1:-}" = list ]; then
    exec "$runner" "$@"
fi
exec scripts/with-test-yori.sh "$runner" "$@"
