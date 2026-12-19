# Design T10a.1 — Release throughput

[M10a](../gates/M10a.md) · Reviewed, 2026-12-19

## Promises

Each Linux architecture builds concurrently with the other and macOS.
Verify the packages in parallel in a read-only job before any publishing
approval. Check the schema against the previous tag and the current
baseline, and check the x86_64 and Mac versions. Use the same pinned
actions, compiler, flags, version, source and checks as before.

## State, messages and transitions

Use one Linux matrix with the existing architecture selector, independent
Cargo caches and distinctly named artifacts. Keep the schema check on
x86_64. Cache native libraries by their pinned inputs and target. Start
the dry run from the same SHA with submodules, no credentials or OIDC.
Require all build and verification jobs for draft and crate publication.
The release environment still gates publishing from a clean checkout at
that SHA. Draft takes only the named binaries. Do not restore executable
build caches in the publishing job.

A main push changing just workspace versions in the lockfile need not
duplicate tag builds. Retain warming on dependency and build input
changes, plus manual dispatch. Non-tag builds cannot release.

## How it fails

Missing caches rebuild. A failed check or cancellation blocks both release
jobs. Retries do not combine outputs from different workflow runs.
Concurrent releases keep distinct refs. No changes to clients, wire or
disk formats, or recovery of a partial publication.

## Questions and review

Independent reviewer, 2026-12-19. Preserve architecture-specific checks,
keep publishing jobs behind all prerequisites and run branch tests without
release credentials. No open questions.

## Reuse after a fresh checkout

A warm Linux or Mac job must still run Cargo. The existing timestamp
helper misses directories under `crates/vt/build` and Git metadata the
native build watches. Equal file contents alone left the daemon building
again. Use the existing Rust pins tool and the native build's Git watch
list. Match only current paths with identical contents or directory
entries. Preserve ordinary source hashing, never trust paths supplied by
cache data. A missing stamp leaves inputs fresh. Edits, additions,
removals and submodule movement must still invalidate builds.

On Mac the native build script already locates and validates the pinned
Zig when needed. Avoid installing it separately on a warm build. Linux
still needs Zig for linking. Reuse third-party dev dependencies in a
separate verification cache, excluding all Yori outputs, packaged source
and staging. Always run the full locked publish dry run. Keep every
release check, permission and profile. Compare fresh and warm branch
jobs and verify fresh compilation of packaged Yori crates.

Independent review approved separate verification caches and the pins
helper subject to matching real inputs, respecting link boundaries and
checking every packaged crate on a warm run.

## Independent schema validation

The previous-tag schema comparison and committed-baseline check took
21 seconds on the x86_64 build for v0.1.26. Start them on a separate
read-only Linux runner with full history, on the exact same commit,
with the same pinned toolchain and checks. Both static builds need only
the checked-out tag and its submodule. This also allows the native and
Cargo caches to restore immediately after toolchain installation.

Run the schema job for manual builds and tags. A failed, skipped or
cancelled schema job must prevent both drafting and publishing, including
on a retry. Neither static build nor any other job consumes files from
the schema job. Keep the warm-only push behaviour. Check the expanded
dependency graph, compare the schema commands and run a branch build.

Independent review, 2026-12-19. Keep both baseline checks, full history
and the clean-tree test. Both release jobs must depend on schema directly.

## T10a.3 — Joint packaging inputs

A clean, committed version can export the packages and index from
`cargo publish --workspace --locked --dry-run --no-verify` in a fresh
target directory. This is an extra local preparation step. Keep the
tag's full dry run, separate clean publication, draft and approval
unchanged. No credentials are needed for this export. A failed export
is discarded. Before signing, the release must independently confirm
the publication of the matching packages from the exact daemon tag.

Independent review, 2026-12-19. Bind the publication check to the
successful release workflow tag push, the exact commit and the draft.
