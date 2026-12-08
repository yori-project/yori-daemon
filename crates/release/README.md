# yori-release

Yori's published releases: where they are, fetching one, and
checking it before anything of it is used.

A release is a version in the public releases repository. It has a build per
system, `SHA256SUMS` listing each build's SHA-256, and `SHA256SUMS.minisig`,
the list's minisign signature. The signature's trusted comment names the
program, the version and the commit (`yori 0.2.0 a1b2c3d…`), so a signed
list can't be passed off as another version's, nor as another program's
(a relay release's, once the relay has its own, signed `yori-relay`). Only the list is signed; each build is checked against it by its
SHA-256.

This crate holds:
- the key every release is signed with (`release.pub`, minisign's format),
  built in;
- reading and checking a signed list against a key, as a given
  program's;
- the latest release's list fetched by one version throughout
  (`fetch_sums_pinned`: the latest's signature alone, for its version,
  then the list and signature of that version), so a release published
  between two fetches can't give a list and a signature of two;
- fetching files with the system's `curl` (else `wget`) and checking each
  against the list;
- which build a system takes.

Where releases are fetched from and which key checks them are the caller's
to say:
- `yori` (`crates/yori/src/release.rs`) takes stand-ins for both in a
  debug build, for the scenarios' stand-in releases.
- The scenarios check a real published release with the built-in key alone,
  through their fetcher (`crates/scenario/src/fetching.rs`, `yori_scenario::fetching`), which keeps
  what it fetches in a cache, renamed into place once it checks.

How releases are made and signed, and how the key is replaced, is in
[releases](../../docs/engineering/releases.md).

## Tests

The unit tests (`src/tests.rs`) cover reading a signed list, refusing one
signed by another key, changed, signed as another version or as another
program's, the latest fetched by one version while a release is
mid-publish (from a releases' host laid out in a folder and reached by
`file://`), the built-in key's presence, and which build each system takes.

```sh
cargo nextest run -E 'package(yori-release)'
```
