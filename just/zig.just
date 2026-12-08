# The pinned Zig, for the repositories whose builds compile C with it
# (scripts/zig-cc, the static builds' C compiler and linker): copied into
# each with crates/zig, which pins and installs it, and imported by its
# justfile.

# Install the Zig pinned in crates/zig/zig.env (if it isn't yet) and print its path.
zig: rustup
    @cargo run --locked --quiet --bin yori-zig -- zig

# Fail if `yori-zig` reaches any Yori crate, through a normal, build or
# dev dependency alike: it installs the Zig other crates' builds use, so
# building it must never build one of them, and it must build where they
# aren't.
zig-stand-alone:
    cargo tree --locked -e normal,build,dev --prefix none -f '{p}' -p yori-zig | awk '/^yori-/ && $1 != "yori-zig" { print "yori-zig reaches " $1; found = 1 } END { exit found }'
