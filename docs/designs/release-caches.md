# Design T10a.2 — Reduce verification and macOS cache costs

[M10a](../gates/M10a.md) · Reviewed 2026-12-19

## Promises

Every publishable crate still builds from its freshly packaged sources.
Only verification drops dev debug symbols and incremental state.
Production flags, verification semantics, schema checks, credentials and
the separate clean, approved publishing job stay unchanged.

## State and transitions

On macOS and native Linux verification the VT build reads an installed
library before asking for Zig. Cache the installed target stamp, archive
and headers under separate keys by OS, architecture, pinned toolchain,
sources, options and submodule. Keep Linux cross builds unchanged because
they need Zig to link. A miss installs the pinned Zig. Use a separate suffix on macOS Cargo
keys when the native cache hits so Cargo can refresh outputs if the
archive was newer than its first build. Keep same-commit fallback. Cache verification dependencies
separately from build jobs under a fresh namespace with the same toolchain
and lockfile fallback. Keep excluding all Yori crates and staging.
No changes to program inputs, network messages or storage on user machines.

## Failure and evidence

Misses and partial saves rebuild normally, any compile or check failure
blocks both publication and draft. Cache scope stays per GitHub ref.
No executable cache reaches the publishing job. Compare existing warm
job logs, an unprivileged branch build and a repeat. Check every workspace
package was verified, and compare cache bytes and elapsed time.

Independent review approved separate native namespaces and verification-only
settings. Check cache reuse after an initial native miss.
