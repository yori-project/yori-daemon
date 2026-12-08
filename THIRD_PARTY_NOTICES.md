# Third-party code outside Cargo: the daemon and the `yori` command

`cargo deny check` covers every Rust crate the daemon depends on (D11). It
can't see code that reaches the `yori` binary another way, so that code is
listed here, with its licence. Each licence must be one D11 allows.

## Linked through libghostty-vt

`crates/vt` builds libghostty-vt from Ghostty's source at the commit
pinned in `crates/vt/pins.env` (here, the `vendor/ghostty` submodule) and
links the static archive into every `yori` binary.
What the archive holds, and each part's licence, is in the crate's own
[THIRD_PARTY_NOTICES.md](crates/vt/THIRD_PARTY_NOTICES.md), which goes
with the published crate.

## Linked into the static Linux builds

The static Linux builds of `yori` link musl libc into the binary: on
x86_64 the pinned Zig's copy, on aarch64 Rust's own (`.cargo/config.toml`).
musl is under the MIT licence; its copyright and licence, with the parts
under other permissive terms, are in [musl-COPYRIGHT](notices/musl-COPYRIGHT), as
musl gives them.
