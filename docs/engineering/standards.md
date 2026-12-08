# Coding standards

Status: **Agreed**

## Toolchain

- Stable Rust, edition 2024, `resolver = "3"`, pinned in
  `rust-toolchain.toml` to an exact version (1.99.1) with rustfmt and
  clippy; rustup installs it on first use. Moving to a newer Rust is its
  own pull request, once `just check` passes on it.
- Formatting follows `rustfmt.toml` (120 columns, short expressions kept
  on one line).
- Code that reaches Yori outside Cargo (a C library a crate builds and
  links, say) is listed with its licence in `THIRD_PARTY_NOTICES.md`, because
  cargo-deny can't see it.
- `just` runs everything (`justfile`; `just` alone lists the recipes):
  `just build`, `just test`, `just quick`, `just check`, and each
  repository's own.
- While working: `just quick` (fmt, then clippy and tests for only the
  crates changed since `main`). Before merging: `just check`
  (`cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo nextest run`, `cargo test --doc`, `cargo deny check`) and the
  scenarios your change touches. `cargo fmt --all` fixes formatting;
  install cargo-deny, cargo-nextest and just at the pinned versions
  with
  `cargo install --locked cargo-deny@0.20.2 cargo-nextest@0.9.151 just@1.45.0`
  (a version moves in its own pull request, here, in AGENTS.md and in
  README.md),
  and sccache, recommended, with
  `cargo install --locked sccache`: every cargo command in the repository
  then compiles through it (`.cargo/config.toml`). cargo-sweep is
  recommended too, with
  `cargo install --locked cargo-sweep@0.8.0`: `just check` then first
  deletes the build files nothing has read for two days (`just sweep`),
  as cargo itself never removes an old build.
- Debug and test builds keep only line tables for our crates and no debug
  info for dependencies (`[profile.dev]` in `Cargo.toml`): a backtrace
  still says file and line, and `yori` is about 100 MB rather than over
  250. Release builds are unchanged. Linking is by rust-lld, Rust's
  default on x86_64 Linux.
- Fix lints rather than allowing them. An `#[allow]` needs a comment
  saying why.
- `cargo deny check` (`deny.toml`) allows only D11's licences; fails on
  known vulnerabilities, yanked crates and unmaintained crates anywhere in
  the dependency graph (direct or transitive); allows crates.io as the only
  source; and warns about duplicate versions.

## Layout

- One crate per responsibility. A crate's `lib.rs` starts with a `//!`
  comment saying what it owns and what it doesn't.
- Binaries are thin: parse arguments, call library code, print. Logic lives
  in libraries so tests and the scenario harness can use it.
- Platform-specific code goes in one module per concern (`platform/*.rs`),
  never `#[cfg]` scattered through shared code. A one-line `cfg!` next to a
  quirk is fine, with a comment saying why.

## Naming and words

- Use product.md's vocabulary exactly, in identifiers, messages and UI copy.
  A new concept gets a glossary entry in the same PR.
- Types are nouns (`Session`, `Member`), functions are verbs
  (`hand_to`, `take_control`). Booleans read as questions (`can_drive`, `is_owner`).
- User-facing text is plain, short and specific: "only an owner can end
  sessions", not "permission denied (code 3)".

## Errors

- Libraries return `Result` with context (`anyhow::Context` for now; switch
  to typed errors with `thiserror` where callers need to branch on them).
- Error messages are lower case, have no trailing period, and name the
  thing: `no session called "demo"`.
- No `unwrap`/`expect` outside tests, except `Mutex::lock().unwrap()` (a
  poisoned lock is already a bug) and truly impossible cases with a comment.
- A request error goes back to that client as `Error`; it never ends the
  connection or the daemon.

## Async and concurrency

- tokio for I/O. Never block in async code: PTY reads and other blocking
  calls go on their own thread or `spawn_blocking`.
- Never hold a `std::sync::Mutex` across `.await`. Keep critical sections
  short. Document lock ordering when a function takes two locks.
- Anything used in `tokio::select!` must be cancel-safe (framed readers
  are; `read_exact` is not). Say so in a doc comment.
- Each connection has one writer task fed by a channel, so frames never interleave.
- Every spawned task has an owner that aborts or awaits it.

## Comments and docs

- Comments say *why* and what's non-obvious. They don't narrate the code.
- Every public item has a doc comment. Invariants are stated where they
  are enforced (for example: output is applied and broadcast under one lock).
- A change to behaviour updates the matching doc in `docs/` in the same PR.

## Dependencies

- Prefer the standard library and a few well-known crates. Each new
  dependency needs a reason in the PR description.
- Only licenses allowed by D11. Check before adding.
- No code copied from other projects unless its license allows it and the
  file says where it came from. Never copy from other products in Yori's
  space (D12).

## Security

- Treat every byte from the network and from programs as hostile: bound
  sizes, validate before use, never panic on bad input.
- Authorisation is checked in the daemon, at the operation, every time.
- No secrets in logs, errors or panics. Print fingerprints.
- Files Yori creates in `YORI_HOME` are private (0700 dirs, 0600 files).

## Logging

- `tracing` with structured fields (`session`, `terminal`, `member`).
  Errors at `warn` or `error` with context; per-byte or per-frame logs only at `trace`.
- Logs never contain terminal content or input.

## Git and PRs

- Work on a branch, open a PR to `main`. Before merging, `just check`
  passes once, and so do the scenarios and smoke checks the change
  touches; every suite runs in the coordinator's soak (testing.md,
  "Where tests run"). There are no CI or nightly workflows.
- Commit messages: lowercase conventional commits, one line
  (`feat: hand over control from the attach client`).
- A PR does one thing, says what it changes for users, lists the tests and
  scenarios that prove it, and links its roadmap task.

## Definition of done

1. The behaviour matches the docs (or the docs were updated and reviewed).
2. Unit and integration tests cover the new code, including failure paths.
3. The task's scenarios pass locally, and the report is attached to the PR.
4. fmt, clippy, tests, deny are clean.
5. No new warnings, `TODO`s without an issue, or debug output.
