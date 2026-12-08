#!/usr/bin/env bash
# The build some tests start for themselves that the test build doesn't
# make, made before the tests in `just check`, so no test waits on a
# compile while it holds its slots (docs/engineering/testing.md, "One
# build"):
#
#   scripts/test-builds.sh
#
# Where Docker answers and this host's musl target is installed (where
# the harness's ssh tests run), the static Linux `yori` they install
# (`yori_daemon_scenarios::build_server_yori`), built as that builds it:
# the same command and C compiler variable, into this target directory.
# It is the one static build: the scenario runner and `yori connect` in a
# scenario use it too, so `just scenarios` builds it again only when the
# code changed since.
#
# The debug `yori` the client's contract tests and the smoke checks run
# needs nothing here: they ask for it as the test build makes it
# (`cargo build --workspace --bin yori`), so `cargo nextest run`'s own
# build has made it before any test starts.
#
# Each test still runs its own `cargo build`, which builds nothing when
# nothing changed since and builds again when anything did: a test never
# runs a stale build, and run on its own it builds what it needs itself.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo"

arch="$(uname -m)"
[ "$arch" = arm64 ] && arch=aarch64
target="$arch-unknown-linux-musl"
if docker version --format '{{.Server.Version}}' >/dev/null 2>&1 &&
    rustup target list --installed | grep -qx "$target"; then
    env "CC_${target//-/_}=$repo/scripts/zig-cc/$arch-linux-musl" \
        cargo build --locked --release -p yori --target "$target"
fi
