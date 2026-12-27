# yori-daemon: rules for agents

This repository is Yori's daemon and `yori`, the command line, with the
crates other parts of Yori build on: the protocol, the client crate, the
terminal core and the scenario harness's core. Read `docs/README.md` and
`docs/product.md` before your first change, then the docs your task
touches.

## Before you start

0. **Check the gate.** Work only on a milestone whose gate in `docs/gates/`
   is **Locked** by the owner. No locked gate, no code (see
   `docs/stage-gates.md`). If the gate doesn't answer something you need,
   stop that piece of work, add the question to the gate's "Open during
   build" section, and ask the owner. Never assume.
1. Pick a task within that gate from `docs/roadmap.md`. One task, one
   branch, one pull request.
2. **Design it first.** Write `docs/designs/<task>.md` from
   `docs/designs/TEMPLATE.md` (states, formats, messages, promises, how it
   fails) and have it reviewed before any code (`docs/stage-gates.md`,
   step 4).
3. Find its scenarios in `docs/engineering/scenarios.md`. Write or extend
   them first and see them fail.
4. Read `docs/engineering/standards.md`, `docs/engineering/testing.md` and
   `docs/engineering/daemon-testing.md`.

## Hard rules

- **Use the vocabulary in `docs/product.md`** in code, messages and docs.
  New concept → glossary entry in the same pull request.
- **The daemon decides; clients ask.** Never enforce a permission only in
  a client. What each layer owns is D27 (`docs/decisions.md`): the daemon
  has authority, the facts only it knows (sent as structured values, never
  guessed by a client), lasting state and races; the client crate the
  shared plumbing; a client the experience. A fact a client lacks is a
  protocol addition here (raised in the gate first), never a client-side
  workaround.
- **Roles come from the transport**, never from a message (D3).
- **What this repository publishes is a contract.** The app's repository
  takes `yori-proto`, `yori-client`, `yori-vt` and the scenario harness's
  core from crates.io by a compatible range, and machines of other
  releases speak the protocol: a change to one says what an older peer
  does with it, in the doc that holds it.
- **Clean implementation (D12).** Build from these docs. Don't copy code,
  text, names, icons or visual design from other products, and don't name
  other products in code or docs.
  D24 allows program names in data-driven agent catalogs only, including
  the kept-chat and agent-setup `agents.toml` files. Keep program-specific
  names, paths and detection rules there, outside Rust.
- **Permissive dependencies only (D11).**
- **Never touch the real setup.** Run everything with `YORI_HOME` set to a
  scratch directory (`mktemp -d /tmp/yori-XXXX`; keep the path short).
  Never connect to, signal or stop a daemon you didn't start.
- **Docs move with code.** A behaviour change updates the matching doc in
  the same pull request.
- **This repository stands alone.** It uses another repository only as a
  published package, a crate by its name and version or a released
  program, never by a path or link into its files: say what it needs in
  words. The relay is `yori-relay`, the program: the one
  `YORI_RELAY_BIN` names, else a published release's.
- **Cite only what this repository holds**: its own gates, designs,
  roadmap tasks and decisions. A record that isn't here is restated in
  words, with its reason.

## Build and check

```sh
just build          # cargo build, after installing the pinned Zig (`just zig`)
just test           # unit and integration tests, in a capped scope on Linux
just quick          # while working: fmt, clippy and tests for the crates changed since main
just check          # fmt check, clippy -D warnings, tests, cargo deny, the pins, what each crate may reach: once before merging
just scenarios      # every scenario in scratch homes (`just scenarios fast`: only the fast ones)
just scenario run <id> --json   # the runner with any arguments (`just scenario list`)
just protos         # the generated Protocol Buffers code and capability constants, written again
just schema-baseline   # at each release: the schemas and capabilities as they are become the baseline
just slow-tests     # the tests too slow for `just check`
just root-tests     # the tests that need root, through passwordless sudo
just server-builds  # the static Linux builds `yori connect` installs on servers
just worktree ../yori-daemon-<task> <branch> [base]   # a worktree for a task, ready to build at once
```

**One integration test binary for each crate.** Every file in a crate's
`tests/` is a module of `tests/main.rs`: a new test file needs its `mod`
line there, or it isn't built. A test's name starts with its file's, so
one file's tests are `cargo nextest run -E 'package(yori-daemon) &
test(/^private::/)'` (`docs/engineering/testing.md`, "One test binary for
each crate").

**One worktree per task, made with `just worktree`.** It refuses a folder
that exists, starts a new branch from `base` (main when left out), and
clones `vendor/ghostty` from this repository's own objects, never the
network. Every worktree keeps its own `target/` (never share
`CARGO_TARGET_DIR` between them: cargo goes by file times, and a shared
one builds stale), but what doesn't depend on the checkout is shared, so a
new worktree's first build compiles only this repository's own crates:
libghostty-vt in `~/.cache/yori/ghostty-vt` (`crates/vt/build.rs`, keyed
on the Ghostty commit, Zig version, target and options), the pinned Zig in
`~/.cache/yori/zig`, and, with sccache installed, compiled dependencies.

**Sharing the machine with another builder:** set
`NEXTEST_TEST_THREADS=4` (each, on 12 CPUs) so your tests don't take every
CPU; the heavy tests already take several slots each
(`.config/nextest.toml`; `docs/engineering/testing.md`, "Sharing the
machine").

There are no CI or nightly workflows: before merging, `just check` once,
and the scenarios the task touches once; every suite (the slow tests, the
root tests and the full scenario set too) runs in the coordinator's soak
(`docs/engineering/testing.md`, "Where tests run").

The scenario runner builds `yori` first and runs each scenario in scratch
homes; its commands, JSON lines and exit codes are in
`docs/engineering/scenarios.md`, "Running".

**One build.** Every recipe and test runs what `just check` built, so
straight after it `just scenarios` and `just slow-tests` compile nothing,
and after an edit only what changed. That holds only while every cargo
command asks for the same thing: select the whole workspace and pick with
`--bin`, `--test` or a nextest filter (`-E 'package(yori-daemon) & …'`),
never `-p` (it resolves features for that package alone and builds
everything it reaches again), and run the scenario runner through `just
scenario`, not `cargo run -p yori-daemon-scenarios`. A new dev-dependency
feature goes in `yori-daemon-scenarios`' `[dependencies]` too (its test
`one_build` says which) (`docs/engineering/testing.md`, "One build").

`cargo fmt --all` fixes formatting. The toolchain is pinned in
`rust-toolchain.toml`; cargo-deny, cargo-nextest and just, at the pinned
versions, come from
`cargo install --locked cargo-deny@0.20.2 cargo-nextest@0.9.151 just@1.45.0`.
sccache is recommended (`cargo install --locked sccache`): with it, every
cargo command compiles through it (`.cargo/config.toml`'s
`build.rustc-wrapper`; `YORI_SCCACHE=0` turns it off, and a
`RUSTC_WRAPPER` you set wins), so compiled dependencies are shared by
every worktree. It never shares this repository's own crates between
worktrees: sccache keys a Rust compile on the checkout's absolute path.
Don't set `CARGO_INCREMENTAL`, or any other `CARGO_*` variable, in a
recipe: sccache hashes them into every key, and every dependency then
misses. cargo-sweep is recommended too (`cargo install --locked
cargo-sweep@0.8.0`): `just check` first deletes the build files nothing
has read for two days (`just sweep`). Ghostty is the `vendor/ghostty`
submodule: `git submodule update --init`; the pinned Zig and the Ghostty
pins are `docs/engineering/toolchain.md`'s.

Don't run `just install` while developing: it installs into your real
`~/.local/bin` and restarts your real daemon onto your build. To try it,
point both folders at scratch:
`s=$(mktemp -d /tmp/yori-XXXX); YORI_HOME=$s/home just install_dir=$s/bin install`.
An install with only one of `YORI_HOME` and the install folder moved, or
with either at (or inside, or linked to) a real default folder, is
refused before anything is written, and says why.
Programs run in holders, which outlive daemons on purpose: when you're
done with a scratch daemon, end its terminals (each holder exits once its
last one has) and stop the daemon (`YORI_HOME=$s/home yori stop`);
`YORI_HOME=$s/home yori holders` shows the pids.

## Done means

Tests and the task's scenarios pass, once: a test that passes only some
runs is fixed, never repeated into passing
(`docs/engineering/testing.md`, "Where tests run"), `just check` is clean,
docs are updated, and the pull request says what changed for users and
lists the scenarios that prove it. Commit messages: lowercase
conventional commits, one line.

## Agent skills

### Issue tracker

Issues live in GitHub Issues (`yori-project/yori-daemon`, via `gh`);
gates and the roadmap still decide what gets built. See
`docs/agents/issue-tracker.md`.

### Triage labels

The five default labels: `needs-triage`, `needs-info`, `ready-for-agent`,
`ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: the glossary is `docs/product.md` (Vocabulary) and
decisions are `docs/decisions.md` (D-numbered). See
`docs/agents/domain.md`.
