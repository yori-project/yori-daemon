# The recipes every Yori repository has, over whatever workspace it runs
# in, copied into each and imported by its justfile, so it names nothing
# of one repository. What a repository needs done first, its justfile
# gives as two recipes these depend on, each empty where there is nothing
# to do:
#
# - `before-build`, before every recipe here that compiles: the pinned
#   Zig, where a crate's build or a static build uses it.
# - `before-tests`, before the tests in `workspace-check`: the builds some
#   tests start for themselves that the test build doesn't make, made out
#   of the tests' slots so no test waits on a compile while it holds them.
#
# One build (docs/engineering/testing.md): every recipe and test asks
# cargo for the whole workspace (never `-p`), and picks binaries and tests
# with `--bin`, `--test` or a nextest filter, so each gets exactly what
# `just check` built: straight after it nothing compiles, and after an
# edit only what changed. (`-p` would resolve features for that package
# alone and build every crate it reaches again.) A crate's integration
# tests are one binary, so one file's tests are picked by a nextest
# filter on the test's name, which starts with its file's:
# `test(/^sharing::/)`.

set shell := ["bash", "-euo", "pipefail", "-c"]
set ignore-comments := true

# List the recipes.
default:
    @just --list

# The toolchain is pinned in rust-toolchain.toml, which only rustup reads.
rustup:
    @command -v rustup >/dev/null 2>&1 || { echo "cargo isn't from rustup: the pinned toolchain in rust-toolchain.toml needs rustup (https://rustup.rs)" >&2; exit 1; }
    @cargo fmt --version >/dev/null 2>&1 || { echo "cargo fmt is missing: run \`rustup show\` in this repo to install the pinned toolchain" >&2; exit 1; }

# Build every crate (debug).
workspace-build: rustup before-build
    cargo build

# The workspace's tests, in a capped scope on Linux (scripts/capped.sh),
# with the programs they run (scripts/with-test-yori.sh). cargo-nextest
# runs every test binary's tests at once, each test in a process of its
# own; it doesn't run doc tests, so `cargo test --doc` does.
# Every test but the ignored ones.
workspace-test: rustup before-build
    scripts/capped.sh scripts/with-test-yori.sh cargo nextest run
    cargo test --doc

# The tests run as `workspace-test` runs them, after the builds they
# start for themselves (`before-tests`). `cargo deny` fails a crate of
# ours with no licence, which it would otherwise only warn of. A
# repository's `check` runs this and its own rules.
# fmt, clippy, tests and cargo-deny over the whole workspace.
workspace-check: rustup before-build sweep workspace-lint before-tests
    scripts/capped.sh scripts/with-test-yori.sh cargo nextest run --locked --no-fail-fast
    cargo test --locked --doc
    cargo deny check -D no-license-field

# Formatting, and clippy over every target, warnings denied.
[private]
workspace-lint:
    cargo fmt --all --check
    cargo clippy --all-targets --locked -- -D warnings

# Fail, naming each one, if `root` reaches a Yori crate beyond itself and
# `allowed`, through a normal, build or dev dependency alike. `cargo tree`
# builds nothing.
reaches-only root *allowed:
    #!/usr/bin/env bash
    set -euo pipefail
    allowed=$(printf '%s\n' "{{ root }}" {{ allowed }} | sort)
    # Its own assignment, so a failing `cargo tree` fails the recipe (in a
    # loop's list, its status is lost and nothing would be found).
    reached=$(cargo tree --locked -e normal,build,dev --prefix none -f '{p}' -p "{{ root }}" | awk '/^yori-/ { print $1 }' | sort -u)
    failed=0
    for crate in $(comm -23 <(echo "$reached") <(echo "$allowed")); do
        echo "{{ root }} reaches $crate"
        failed=1
    done
    exit "$failed"

# Fail, naming what was found, if `packages` (what a repository ships)
# turn on a `harness` feature of any crate, for any system's dependencies,
# not only this host's, and without the dev edges through which their own
# tests turn it on: a harness build is for tests and the scenario harness
# alone. `cargo tree` builds nothing.
ships-without-harness +packages:
    #!/usr/bin/env bash
    set -euo pipefail
    roots=()
    for package in {{ packages }}; do roots+=(-p "$package"); done
    # `{f}` lists each package's features, the roots' own too (`-e features` leaves those out).
    tree=$(cargo tree --locked -e normal,build --target all "${roots[@]}" --prefix none -f '{p} {f}')
    found=$(printf '%s\n' "$tree" | grep -E '[ ,]harness(,|$)' | sort -u || true)
    if [ -n "$found" ]; then
        printf 'what ships turns on a harness feature:\n%s\n' "$found"
        exit 1
    fi

# The crates come from scripts/changed-crates.sh (every crate when the
# workspace's own files changed); no doc tests. Clippy and the test build
# are `just check`'s own, so neither undoes the other's builds: clippy
# lints what changed and every crate built on it; only the changed
# crates' tests run. Run `just check` once before merging.
# While working: fmt, then clippy and tests for the crates changed since main.
quick: rustup before-build
    #!/usr/bin/env bash
    set -euo pipefail
    cargo fmt --all --check
    read -ra crates <<<"$(scripts/changed-crates.sh)"
    if [ ${#crates[@]} -eq 0 ]; then
        echo "no crate changed since main: fmt only"
        exit 0
    fi
    echo "clippy and tests for: ${crates[*]}"
    # `-p a -p b` as the filter `package(a) | package(b)`; none for `--workspace`.
    expr=""
    for ((i = 1; i < ${#crates[@]}; i += 2)); do
        expr+="${expr:+ | }package(${crates[i]})"
    done
    cargo clippy --all-targets --locked -- -D warnings
    scripts/capped.sh scripts/with-test-yori.sh cargo nextest run --locked ${expr:+-E "$expr"}

# Cargo keeps every build it ever made: each change of code, flags or a
# dependency makes a test binary of its own (one can be hundreds of MB)
# next to the old one, and nothing removes them, so a worktree's target/
# grew to 68 GB in a week. cargo-sweep goes by each file's last read, which the disk
# (relatime) updates about once a day, so two days never removes a file
# still in use; one removed by mistake is only built again. With it also
# go the scenario runs' builds left by a run that was killed (a run
# removes its own when it exits). Without cargo-sweep it says how to
# install it and changes nothing.
# Delete the build files nothing has read for two days (`just check` runs it first).
sweep:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cargo-sweep >/dev/null; then
        echo "sweep: cargo-sweep isn't installed, so old builds stay (cargo install --locked cargo-sweep@0.8.0)"
        exit 0
    fi
    cargo sweep --time 2 2>&1 | grep -v "^\[INFO\] Searching" || true
    builds=target/scenario-builds
    if [ -d "$builds" ]; then
        find "$builds" -mindepth 1 -maxdepth 1 ! -name sshd-image -mtime +2 -exec rm -rf {} +
    fi

# A git worktree for a task, at <dir> (which must not exist) on <branch>
# (new from [base], main when left out; an existing branch as it is), with
# each submodule cloned from this repository's own objects, never the
# network. Its first build then takes the dependencies (with sccache)
# from the shared caches.
# Make a worktree that builds from the shared caches at once.
worktree dir branch base="":
    cd {{ quote(invocation_directory()) }} && {{ quote(justfile_directory() / "scripts" / "worktree.sh") }} {{ quote(dir) }} {{ quote(branch) }} {{ if base == "" { "" } else { quote(base) } }}
