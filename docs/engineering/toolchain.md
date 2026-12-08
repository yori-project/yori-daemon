# Toolchain: Zig and Ghostty

How libghostty-vt is built: the pinned Zig, the Ghostty submodule and its
pins, and the cache every checkout shares. The rest of the toolchain is
[standards.md](standards.md)'s.

- Zig, pinned to the version the Ghostty submodule's commit needs, for
  building libghostty-vt (`vendor/ghostty`, a git submodule updated only on
  purpose, in its own pull request). Today: Ghostty v1.4.0 (commit
  `83fb956`) and Zig 0.17.0. `crates/vt/pins.env` pins the Ghostty
  commit and the SHA-256 of its tree's content, which a published `yori-vt`
  checks the source it downloads against; `crates/zig/zig.env` (linked
  into `crates/vt`) pins the Zig version and a SHA-256 per platform.
  Moving a pin moves the submodule in the same pull request: `yori-pins
  check` prints the Ghostty lines, `yori-zig zig-checksums <version>` the
  Zig lines, each tarball's signature verified, and `just check` fails
  while the submodule and the pins differ. `yori-zig zig` (`just zig`,
  which `just build` runs first, and the release workflow) installs that
  Zig into `~/.cache/yori/zig/<version>/` after checking its SHA-256. Clone
  with `git clone --recursive`, or run `git submodule update --init` in an
  existing clone.
- `crates/vt/build.rs` builds libghostty-vt (`zig build -Demit-lib-vt
  -Doptimize=ReleaseFast -Dcpu=baseline -Dvt-features=-kitty_graphics
  -Demit-xcframework=false` in the source `YORI_VT_GHOSTTY` names, here
  `vendor/ghostty` through `.cargo/config.toml`; the last option means
  macOS never needs a full Xcode) into a cache every checkout and worktree
  shares, `${YORI_VT_CACHE:-~/.cache/yori/ghostty-vt}/<target>/<hash>/`,
  once per Ghostty commit, Zig version and set of options, shared by every
  profile; a cold build takes about a minute on the dev server (plus
  fetching Ghostty's packages the first time), and nothing is rebuilt
  until one of those changes. A build appears in the cache in one rename,
  so builds in two worktrees at once never see half of one. Edits inside
  `vendor/ghostty` that aren't a new commit aren't seen (the commit names
  the build); move the submodule to a commit to try one. It finds Zig where `yori-zig zig` puts it (or
  `YORI_ZIG`, a path to a Zig binary), and installs it there itself if it
  isn't; every `just` recipe that compiles runs `just zig` first, which
  shows the download's progress where cargo would hide it.
- The Ghostty build writes nothing into the submodule: Zig's caches
  (`--cache-dir`, `--pkg-dir`) are in the build's own folder beside the
  cache entry, removed before the entry is renamed into place. A checkout
  built before this may still hold `zig-pkg/` and `.zig-cache/` (hundreds
  of MB); Ghostty's `.gitignore` covers them, and they can be removed.
  Ghostty's packages are fetched into `ZIG_GLOBAL_CACHE_DIR`.
