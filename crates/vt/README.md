# yori-vt

Yori's terminal core: a safe Rust wrapper over libghostty-vt, Ghostty's
terminal library. A `Screen` is fed a program's output and answers what a
person would see: rows, scrollback, cursor, title, a redraw for someone
joining late, a snapshot to restore from, and the bytes each key, mouse
event or paste should send. The crate's own docs describe the API.

## How it is built

The crate holds no Ghostty source. Its build script builds libghostty-vt
from Ghostty's source at the commit pinned in `pins.env`, with the Zig
version pinned in `zig.env`, and links it statically. With nothing set:

1. If the library for that commit, Zig, target and options is already in
   the cache, it is linked and nothing is fetched.
2. Else Ghostty's source is downloaded from GitHub
   (`https://github.com/ghostty-org/ghostty/archive/<commit>.tar.gz`,
   about 40 MB), unpacked, and checked against `GHOSTTY_TREE_SHA256`, the
   SHA-256 of the tree's content (each file's path, mode and bytes), so a
   change in how GitHub compresses its archives can't break the build,
   and any other tree is refused. It is kept in the cache by commit.
3. Zig is found (below), else the pinned Zig is downloaded from Zig's
   community mirrors in random order, then ziglang.org, and refused unless
   its SHA-256 is the pinned one.
4. Zig builds the library, fetching Ghostty's own packages into Zig's
   global cache (`ZIG_GLOBAL_CACHE_DIR`, by default `~/.cache/zig`), each
   checked against Ghostty's `build.zig.zon`.

The first build downloads about 100 MB and takes a few minutes; later
builds of the same commit take the library from the cache. Cargo hides a
build script's output: `cargo build -vv` shows what it is waiting for.

## Settings

- `YORI_VT_GHOSTTY`: an absolute folder of Ghostty's source, used instead of
  the download. A folder holding `.git` is a git checkout, built at its
  own commit (a commit other than the pin is warned about). Any other
  folder must hold exactly the pinned tree, and is refused otherwise; make
  one from GitHub's archive of the commit, unchanged, or else with
  `git -c core.autocrlf=false -c core.eol=lf -c core.attributesFile=/dev/null archive <commit>`.
  The folder is only read, so it may be read-only.
- `YORI_VT_CACHE`: an absolute folder for built libraries and downloaded
  sources, instead of `${XDG_CACHE_HOME:-~/.cache}/yori/ghostty-vt`.
- `YORI_ZIG`: a Zig binary of the pinned version, used instead of finding
  or installing one. Otherwise Zig is looked for in
  `$YORI_ZIG_PREINSTALLED/<version>/zig`, then
  `${YORI_ZIG_ROOT:-${XDG_CACHE_HOME:-~/.cache}/yori/zig}/<version>/zig`,
  where a downloaded one is put.
- `ZIG_MIRROR`: one server to download Zig from instead of the mirrors and
  ziglang.org, as a base URL the tarball's name goes straight after
  (`<ZIG_MIRROR>/zig-x86_64-linux-0.17.0.tar.xz`), as in Zig's mirror
  list. Before, Yori's install script put the version between them
  (`<base>/<version>/<file>`); a value set for that form needs the version
  added to it.
- `CARGO_NET_OFFLINE=true`: nothing is downloaded. A source or Zig that is
  missing fails at once, naming the setting that supplies it. (Cargo's
  `--offline` flag doesn't reach build scripts; this variable does.)
- `DOCS_RS`: set by docs.rs, which builds with no network: nothing is
  fetched or linked, so only the documentation builds.

Only Linux and macOS, x86_64 and aarch64, have a pinned Zig; elsewhere
`YORI_ZIG` names one.

## Building offline

Set `YORI_VT_GHOSTTY` to a copy of Ghostty's source at the pinned commit,
and have Zig installed (or `YORI_ZIG`). Zig also needs Ghostty's packages
in its global cache, which any online build of that commit leaves there;
Zig has no switch that forbids fetching, so without them it tries the
network and fails, naming the package. To fill the cache ahead of time,
run `zig build --fetch=all --cache-dir <scratch> --pkg-dir <scratch>/pkg`
in the source while online.

## The cache

- `<cache>/<target>/<hash>/`: a built library, its headers and the stamp
  naming what it was built from, about 12 MB each;
- `<cache>/ghostty-src/<commit>/`: a downloaded source tree, about 93 MB;
- the pinned Zig, about 420 MB per version, in its folder above.

Each appears whole, in one rename, and is never changed afterwards, so
builds in several projects at once share them safely. Remove any of them
whenever no build is running; they are made again when needed.

## One version per build

The crate links a native library (`links = "ghostty-vt"`), so a dependency
graph can hold only one semver-major version of `yori-vt`.

## Tests

```sh
cargo nextest run -E 'package(yori-vt)'
```

The build script's modules (`build/`) are tested in this repository's
`yori-pins` crate, which compiles the same files; those linked from
`crates/zig` (finding and installing Zig, and `zig.env`) are tested in
`yori-zig`: `cargo nextest run -E 'package(yori-pins) | package(yori-zig)'`.
