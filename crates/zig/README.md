# yori-zig

The Zig that libghostty-vt is built with, pinned in `zig.env`: its
version and the SHA-256 of its tarball for each system it is pinned for.
Never published.

```sh
cargo run --locked --quiet --bin yori-zig -- zig                    # `just zig`
cargo run --locked --quiet --bin yori-zig -- zig-checksums 0.17.0
```

- `zig` finds the pinned Zig, else installs it, the way `yori-vt`'s build
  does, and prints its path, the only thing on standard output. The
  release workflow and the static builds for servers run it too.
- `zig-checksums VERSION` prints the lines for `zig.env`. Each tarball and
  its signature are downloaded, the signature verified against the Zig
  Software Foundation's key and checked to name that tarball, and
  ziglang.org's index required to list the same SHA-256.

Its modules (finding and installing Zig, downloading, unpacking, the
cache's entries and the pins files) are the ones `yori-vt`'s build script
follows: that crate's `build/` holds links to them, and its `zig.env` a
link to `zig.env`, so each rule is written once, tested here, and packaged
with `yori-vt` as files. It depends on no Yori crate (`just check` holds
it), so building it never runs `yori-vt`'s build script, whose Zig it
installs. `scripts/zig-cc/zig-cc.sh` reads `zig.env` too.

## Adding a module

A rule `yori-vt`'s build follows about Zig, or that a Zig module needs,
goes here as a module of its own, declared in `main.rs`. If the build
script uses it, link it into that crate's `build/` (from the crate,
`ln -s ../../zig/src/<name>.rs build/<name>.rs`) and declare it in
`build.rs` with `#[path]`. A module every user compiles must use all of
it outside its tests: clippy refuses what one of them leaves unused.

## Tests

```sh
cargo nextest run -E 'package(yori-zig)'
```
