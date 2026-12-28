#!/usr/bin/env bash
# Build one or all pinned yori-browser-tools-<os>-<arch>.tar.zst packages
# from crates/browser-tools/pins.toml (Design T10h.2).
#
# Usage:
#   scripts/build-browser-tools.sh [--all | <platform>] [--out <dir>] [--level <n>] [--skip-id-check]
#
# Platforms: macos-aarch64, linux-x86_64, linux-aarch64.
# Output defaults to ~/.cache/yori/browser-tools/.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
pins="$repo/crates/browser-tools/pins.toml"
out_dir="${HOME}/.cache/yori/browser-tools"
level="19"
skip_id_check=0
all=0
platform_arg=""

while [ $# -gt 0 ]; do
    case "$1" in
        --all) all=1; shift ;;
        --out) out_dir="$2"; shift 2 ;;
        --level) level="$2"; shift 2 ;;
        --skip-id-check) skip_id_check=1; shift ;;
        -*) echo "unknown option: $1" >&2; exit 2 ;;
        *) platform_arg="$1"; shift ;;
    esac
done

read_pin() {
    python3 - "$pins" "$@" <<'PY'
import sys, tomllib
with open(sys.argv[1], "rb") as f:
    data = tomllib.load(f)
node = data
for key in sys.argv[2:]:
    node = node[key]
print(node)
PY
}

node_ver="$(read_pin node_version)"
server_ver="$(read_pin server_version)"
server_integrity="$(read_pin server_integrity)"

detect_platform() {
    local os arch
    os="$(uname -s)"
    arch="$(uname -m)"
    case "$os/$arch" in
        Darwin/arm64|Darwin/aarch64) echo "macos-aarch64" ;;
        Linux/x86_64|Linux/amd64) echo "linux-x86_64" ;;
        Linux/aarch64|Linux/arm64) echo "linux-aarch64" ;;
        *) echo "unsupported platform $os/$arch" >&2; exit 1 ;;
    esac
}

if [ "$all" = 1 ]; then
    platforms=(macos-aarch64 linux-x86_64 linux-aarch64)
elif [ -n "$platform_arg" ]; then
    platforms=("$platform_arg")
else
    platforms=("$(detect_platform)")
fi

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}

cargo build --locked --quiet --workspace --bin yori-browser-tools-pack
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
    case "$CARGO_TARGET_DIR" in
        /*) target_dir="$CARGO_TARGET_DIR" ;;
        *)  target_dir="$repo/$CARGO_TARGET_DIR" ;;
    esac
else
    target_dir="$repo/target"
fi
packer="$target_dir/debug/yori-browser-tools-pack"

work="$(mktemp -d "${TMPDIR:-/tmp}/yori-bt-build-XXXXXX")"
trap 'rm -rf "$work"' EXIT

# Download and verify chrome-devtools-mcp npm tarball once.
if [ -z "$server_integrity" ]; then
    echo "error: server_integrity is empty in $pins" >&2
    exit 1
fi
npm_tgz="$work/chrome-devtools-mcp-${server_ver}.tgz"
npm_url="https://registry.npmjs.org/chrome-devtools-mcp/-/chrome-devtools-mcp-${server_ver}.tgz"
curl --fail --silent --show-error --location --output "$npm_tgz" "$npm_url"
got_sri="sha512-$(openssl dgst -sha512 -binary "$npm_tgz" | openssl base64 -A)"
if [ "$got_sri" != "$server_integrity" ]; then
    echo "chrome-devtools-mcp integrity mismatch: got $got_sri, expected $server_integrity" >&2
    exit 1
fi
mkdir -p "$work/server"
tar -xzf "$npm_tgz" --strip-components=1 -C "$work/server"

mkdir -p "$out_dir"

for plat in "${platforms[@]}"; do
    case "$plat" in
        macos-aarch64) node_name="node-v${node_ver}-darwin-arm64"; node_ext="tar.gz" ;;
        linux-x86_64)  node_name="node-v${node_ver}-linux-x64"; node_ext="tar.xz" ;;
        linux-aarch64) node_name="node-v${node_ver}-linux-arm64"; node_ext="tar.xz" ;;
        *) echo "unknown platform: $plat" >&2; exit 2 ;;
    esac
    node_sha="$(read_pin platforms "$plat" node_sha256)"
    tools_id="$(read_pin platforms "$plat" tools_id)"
    if [ -z "$node_sha" ]; then
        echo "error: node_sha256 is empty for $plat in $pins" >&2
        exit 1
    fi
    if [ "$skip_id_check" = 0 ] && [ -z "$tools_id" ]; then
        echo "error: tools_id is empty for $plat in $pins" >&2
        exit 1
    fi

    archive="$work/${node_name}.${node_ext}"
    url="https://nodejs.org/dist/v${node_ver}/${node_name}.${node_ext}"
    curl --fail --silent --show-error --location --output "$archive" "$url"
    got="$(sha256_file "$archive")"
    if [ "$got" != "$node_sha" ]; then
        echo "Node.js SHA-256 mismatch for $plat: got $got, expected $node_sha" >&2
        exit 1
    fi

    stage="$work/stage-$plat"
    rm -rf "$stage"
    mkdir -p "$stage/licences" "$stage/server"
    tar -xf "$archive" -C "$work" "${node_name}/bin/node" "${node_name}/LICENSE"
    cp "$work/${node_name}/bin/node" "$stage/node"
    chmod 755 "$stage/node"
    cp "$work/${node_name}/LICENSE" "$stage/licences/NODE"
    cp -R "$work/server/." "$stage/server/"
    cat > "$stage/licences/NOTICE" <<EOF
Yori browser tools package (${plat})

- Node.js v${node_ver}: https://nodejs.org/dist/v${node_ver}/ (includes minimatch under Blue Oak 1.0.0; see licences/NODE)
- chrome-devtools-mcp v${server_ver}: https://www.npmjs.com/package/chrome-devtools-mcp (bundles axe-core under MPL-2.0; source: https://github.com/dequelabs/axe-core)
EOF

    out_file="$out_dir/yori-browser-tools-${plat}.tar.zst"
    pack_args=(--source "$stage" --output "$out_file" --level "$level")
    if [ "$skip_id_check" = 0 ] && [ -n "$tools_id" ]; then
        pack_args+=(--expect-id "$tools_id")
    fi
    packed_id="$("$packer" "${pack_args[@]}")"
    echo "${plat}: ${out_file} (tools_id=${packed_id})"
done
