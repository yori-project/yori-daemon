#!/usr/bin/env bash
# Run a command inside a capped systemd scope (at most 8192 tasks, threads
# included, and 8 GiB of memory), so a runaway test can't take the machine
# down. Used by every recipe that runs tests or scenarios.
#
#   scripts/capped.sh cargo test
#
# On Linux with a systemd user manager (`systemd-run --user` works) the
# command runs in a transient scope; anywhere else (macOS, a container) it
# runs as it is, and says so. The scope goes in the slice the caller runs
# in, when that is a slice of its own under the user manager (say a capped
# `yori….slice`, or `yori.slice` when run from a Yori terminal), so the
# caller's caps still hold; otherwise in the user manager's default
# (`app.slice`). Holders the tests start run in slices of their own, with
# their own caps (docs/engineering/testing.md, Safety).
set -euo pipefail

tasks=8192
memory=8G

# The nearest slice above this process under the user manager, unless it is
# one of systemd's own (app.slice and the like).
callers_slice() {
    local path
    path="$(sed -n 's/^0:://p' /proc/self/cgroup 2>/dev/null)" || return 0
    case "$path" in */user@*.service/*) ;; *) return 0 ;; esac
    path="${path#*/user@*.service/}"
    local slice=""
    local part
    IFS=/ read -ra parts <<<"$path"
    for part in "${parts[@]}"; do
        case "$part" in *.slice) slice="$part" ;; esac
    done
    case "$slice" in "" | app.slice | session.slice | background.slice) return 0 ;; esac
    echo "$slice"
}

if [ "$(uname -s)" = Linux ] && command -v systemd-run >/dev/null 2>&1 &&
    systemd-run --user --scope --quiet -- true >/dev/null 2>&1; then
    slice="$(callers_slice)"
    # A unit name of its own: started with exec, it has the caller's pid,
    # which may already name the caller's own scope.
    exec systemd-run --user --scope --quiet --unit="yori-capped-$$-$RANDOM" ${slice:+--slice="$slice"} \
        -p TasksMax="$tasks" -p MemoryMax="$memory" -- "$@"
fi
echo "capped.sh: no systemd user manager here; running without a cap: $*" >&2
exec "$@"
