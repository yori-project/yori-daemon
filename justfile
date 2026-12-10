# The daemon's developer commands. `just` lists them.
#
# Everything here that starts Yori uses a scratch YORI_HOME, never your real
# one, except `install`, which is for your own setup.
#
# The recipes are in parts: just/workspace.just and just/zig.just, which
# every Yori repository shares (zig.just where a build uses the pinned
# Zig), and just/daemon.just, the daemon's own, named for it. This imports
# them and gives the daemon's their plain names.

import "just/workspace.just"
import "just/zig.just"
import "just/daemon.just"

# Where `just install` puts `yori`. Override with YORI_INSTALL_DIR or
# `just install_dir=/some/dir install`.

install_dir := env("YORI_INSTALL_DIR", home_directory() / ".local" / "bin")

alias build := workspace-build
alias test := workspace-test
alias slow-tests := daemon-slow-tests
alias root-tests := daemon-root-tests
alias server-builds := daemon-server-builds
alias protos := daemon-protos
alias schema-baseline := daemon-schema-baseline

# Every recipe that compiles runs `zig` first (just/daemon.just says why).
[private]
before-build: zig

# The static Linux build some tests install (daemon-test-builds).
[private]
before-tests: daemon-test-builds

# The daemon's rules, then fmt, clippy, tests and cargo-deny over the
# whole workspace. The test build also makes the `yori` and scenario
# runner the tests, `just scenarios` and `just slow-tests` then run.
# Everything a pull request must pass except scenarios: fmt, clippy, tests, cargo-deny, the daemon's rules.
check: zig sweep daemon-rules workspace-check

# The runner (scripts/scenario.sh) and the `yori` and static Linux build
# it builds before it runs anything are the ones `just check` built, or
# rebuilt where the code changed since, so the scenarios test the current
# code. In a capped scope on Linux; each machine also gets a capped slice.
# Run scenarios: `just scenarios` for all of them, `just scenarios fast` for a tag.
scenarios tag="all": zig
    scripts/capped.sh scripts/scenario.sh run {{ if tag == "all" { "--all" } else { "--tag " + quote(tag) } }}

# The scenario runner with these arguments, built as `just scenarios`
# builds it: `just scenario run S-004 --json`, `just scenario list`
# (docs/engineering/scenarios.md, "Running"). In a capped scope on Linux.
scenario +args: zig
    scripts/capped.sh scripts/scenario.sh {{ args }}

# Build yori in release mode (no tests), install it into install_dir
# (~/.local/bin) atomically, and restart the daemon onto it, keeping
# every terminal; a build that can't take over (it doesn't speak a
# running holder's protocol major, or doesn't read a file the running
# daemon reads) is refused, `--force` or not. A trial install (another install_dir,
# YORI_HOME or HOME) must move both folders, neither a real one, or
# nothing is written. `just install --real`: The folders given are your
# real setup, not a trial install: install there even outside the
# defaults (a relative or empty folder is still refused).
# Install yori and restart the daemon onto it.
install *flags: zig
    scripts/install.sh {{ flags }} "{{ install_dir }}"
