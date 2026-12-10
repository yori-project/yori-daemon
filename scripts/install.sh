#!/usr/bin/env bash
# Build yori in release mode, install it for this user, and restart the
# daemon onto it without ending any terminal (`just install`).
#
#   scripts/install.sh [--force] [--real] [DIR]     DIR defaults to ~/.local/bin
#
# No tests run here: `just check` runs them, before merging. The steps
# are scripts/install-yori.sh's: first the yori being installed says
# whether it may go into DIR with this YORI_HOME and HOME (`yori
# check-install`): a trial install (HOME other than your home, DIR other
# than ~/.local/bin, or YORI_HOME other than ~/.yori) must set YORI_HOME,
# and neither it nor DIR may be at or inside a real default folder, nor
# be or hold the real home, or nothing is written and no daemon asked;
# --real: The folders given are your real setup, not a trial install:
# install there even outside the defaults (a relative or empty folder is
# still refused). Then the running
# daemon is asked whether it would hand over to the new build (`yori
# restart --check`): one that can't take over (it doesn't speak a running
# holder's protocol major, or doesn't read a file the running daemon
# reads) is refused, --force or not; then yori is written
# beside the old binary and renamed over it, and `yori restart` hands the
# daemon's terminals over to it.
#
# YORI_INSTALL_FROM=<binary> installs that yori instead of building one:
# the restart tests and scenarios do, with a scratch DIR and YORI_HOME.
set -euo pipefail

force=""
real=""
while [ "${1:-}" = --force ] || [ "${1:-}" = --real ]; do
    case "$1" in
        --force) force=--force ;;
        --real) real=--real ;;
    esac
    shift
done
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
dir="${1:-${YORI_INSTALL_DIR:-$HOME/.local/bin}}"

built="${YORI_INSTALL_FROM:-}"
if [ -z "$built" ]; then
    echo "building yori (release)"
    (cd "$repo" && cargo build --release --locked -p yori)
    built="${CARGO_TARGET_DIR:-$repo/target}/release/yori"
fi

"$repo/scripts/install-yori.sh" check "$built" "$dir" $force $real
exec "$repo/scripts/install-yori.sh" install "$built" "$dir" $force $real
