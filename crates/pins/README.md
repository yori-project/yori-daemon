# yori-pins

This repository's tooling for `crates/vt/pins.env`: the Ghostty commit and
its tree's SHA-256 that libghostty-vt is built from. The Zig it is built
with is pinned and installed by [`yori-zig`](../zig/README.md).

```sh
cargo run --locked --quiet --bin yori-pins -- check            # in `just check`
cargo run --locked --quiet --bin yori-pins -- package          # in `just check`
```

- `check` reads the commit at HEAD of the Ghostty checkout
  `YORI_VT_GHOSTTY` names (`vendor/ghostty`, through `.cargo/config.toml`)
  from its own objects, refuses a tree GitHub's archive wouldn't hold
  unchanged or that some file system can't hold, and fails unless the
  commit and its tree's SHA-256 are the pinned ones, printing the lines
  to paste.
- `package` packages `yori-vt` without building it, and fails unless the
  crate is under crates.io's 10 MB and holds what its build reads and no
  Ghostty source.

It compiles `crates/vt/build/`'s modules in place with `#[path]`, and the
`crates/zig` modules they use, so each rule the build follows is written
once, and runs their tests. It never depends on `yori-vt` (`just check`
holds it), so its checks build nothing of `yori-vt`.

## Adding a command

Write it as a module of its own here, named after what it does, and add
its line to `main.rs`'s match and to the list above. A rule the build
script follows too goes in `crates/vt/build/` (or, if it is about Zig, in
`crates/zig`), taken here with `#[path]`. Take a build module only if the
command uses all of it; one only tests use is taken under `#[cfg(test)]`.

## Tests

```sh
cargo nextest run -E 'package(yori-pins)'
```
