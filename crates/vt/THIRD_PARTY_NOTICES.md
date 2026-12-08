# Third-party code outside Cargo, in `yori-vt`

`cargo deny check` covers every Rust crate `yori-vt` depends on. It can't
see code that reaches a binary another way, so that code is listed here,
with its licence. This file goes with the crate, so whoever ships a binary
built from it has the list.

## Linked through libghostty-vt

`yori-vt`'s build downloads Ghostty's source at the commit pinned in
`pins.env` (Ghostty v1.4.0, commit
`83fb95624b0439ee660c2679b43b38c8b63769cd`; the crate doesn't ship it),
builds libghostty-vt from it with the Zig pinned there, and links the
static archive into every binary that uses the crate. The build options
are in `build/stamp.rs`; with them the archive holds exactly the code below
(checked with `ar t` on the archive and against Ghostty's `build.zig.zon`
files, 2026-11-03).

| Code | Version | Licence | Notes |
|---|---|---|---|
| Ghostty (libghostty-vt) | v1.4.0 | MIT | Ghostty's `LICENSE`. Includes code adapted from the Zig standard library (MIT), Björn Höhrmann's UTF-8 decoder (MIT) and the X11 colour names (MIT/X11). |
| Zig standard library and compiler-rt | Zig 0.17.0 | MIT | Compiled into the archive by Zig. |
| uucode | 0.2.0 (`ea62149`) | MIT, with Unicode data under Unicode-3.0 | Unicode tables and grapheme breaks. Fetched by the build into Zig's package cache. |
| simdutf | 9.0.0 | Apache-2.0 OR MIT | Ghostty's `pkg/simdutf/vendor`. Its CPU feature detection is adapted from PyTorch under BSD-3-Clause, whose notice (in `simdutf.h`) must be carried too. The package manifest says 5.2.8; the vendored source is 9.0.0. |
| Highway | `66486a1` | Apache-2.0 OR BSD-3-Clause | SIMD dispatch. Fetched by the build. |

Not linked:

- **wuffs** (image decoding) is left out: the build turns Kitty graphics
  off (`-Dvt-features=-kitty_graphics`), since Yori doesn't show images in
  terminals yet. Turning it back on adds wuffs (Apache-2.0 OR MIT) to this
  table.
- **zlib** and Ghostty's colour themes are fetched by the build but not
  compiled into the archive; **aro** and **translate-c** are build tools.

No C++ runtime is linked: the C++ parts (simdutf, Highway, Ghostty's SIMD
code) are built without it. The archive needs only libc and libm.

A distributed build must carry these licences' notices. The full texts
come from each project's own licence file.
