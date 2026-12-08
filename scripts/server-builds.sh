#!/usr/bin/env bash
# Build the yori that `yori connect` installs on servers, statically for
# Linux, x86_64 and aarch64 (scripts/static-builds.sh), and keep it where
# it looks (`just server-builds`):
#
#   scripts/server-builds.sh
#
# Each is release, with libghostty-vt linked in statically, and goes in
# ${XDG_DATA_HOME:-~/.local/share}/yori/servers/linux-<arch>/yori, written
# beside the old one and renamed over it. Not part of `just install`,
# which stays as fast as it is. YORI_SERVER_ARCHES builds only those
# (`x86_64`, `aarch64`).
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
exec "$repo/scripts/static-builds.sh" --into "${XDG_DATA_HOME:-$HOME/.local/share}/yori/servers" yori
