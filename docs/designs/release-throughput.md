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
