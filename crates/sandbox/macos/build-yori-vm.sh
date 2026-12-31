#!/usr/bin/env bash
# Compile and ad-hoc sign the macOS Apple Virtualization.framework helper
# (`yori-vm`) for local development and testing. Release builds sign with
# Developer ID in scripts/build-dmg.sh.

set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
out="${1:-$here/yori-vm}"
cache_dir="${TMPDIR:-/tmp}/yori-swift-cache-$(id -u)"
mkdir -p "$(dirname "$out")" "$cache_dir"

swiftc \
  -O \
  -parse-as-library \
  -module-cache-path "$cache_dir" \
  -target arm64-apple-macosx14.0 \
  -framework Foundation \
  -framework Virtualization \
  -framework Network \
  "$here"/Sources/*.swift \
  -o "$out"

codesign --force --sign - --entitlements "$here/yori-vm.entitlements" "$out"
printf 'built and signed %s\n' "$out"
