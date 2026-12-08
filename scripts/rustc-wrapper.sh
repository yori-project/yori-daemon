#!/usr/bin/env bash
# The compiler wrapper every cargo command in this repository runs through
# (`.cargo/config.toml`, `build.rustc-wrapper`): cargo calls it as
# `rustc-wrapper.sh <rustc> <args…>`. It compiles through `sccache` when
# that is installed, and runs the compiler as it is otherwise, so a
# machine without sccache builds as it always has. YORI_SCCACHE=0 leaves
# sccache out; a RUSTC_WRAPPER set in the environment replaces this
# script altogether (cargo prefers it to the config).
#
# sccache keeps compiled dependencies in one cache every checkout and
# worktree shares (~/.cache/sccache on Linux), so a new worktree doesn't
# compile them again. It doesn't cache crates built incrementally (our
# own, in debug builds), which is fine: it's the dependencies we want.
# Our own crates would gain nothing from it anyway: sccache keys a Rust
# compile on the checkout's absolute path (the folder cargo runs rustc
# in, and CARGO_MANIFEST_DIR), so one worktree never hits another's.
# Clippy's compiles of them aren't cached either (sccache counts the
# rustc path cargo passes clippy-driver as a second input file).
# sccache hashes every CARGO_* variable into every key, so setting one
# such as CARGO_INCREMENTAL in the environment makes the whole dependency
# cache miss: change a cargo setting with `--config` instead.
#
# sccache compiles in a server of its own, started by the first build
# that needs it and gone after 10 idle minutes. Started by a build, it
# would live in that build's capped scope: every other builder's
# compiles would then count against that scope's caps, and stopping it
# would kill them. So on Linux with a systemd user manager the server is
# started here, in a capped scope of its own (`yori-sccache.scope`).
#
# bash, never sh: dash (Ubuntu's sh) drops environment variables whose
# names aren't shell names, such as cargo's CARGO_BIN_EXE_<a-program>, so a
# test using env!("CARGO_BIN_EXE_…") wouldn't compile through it.
if [ "${YORI_SCCACHE:-1}" = 0 ] || ! command -v sccache >/dev/null 2>&1; then
    exec "$@"
fi

if [ "$(uname -s)" = Linux ] && command -v systemd-run >/dev/null 2>&1 &&
    ! systemctl --user is-active --quiet yori-sccache.scope 2>/dev/null; then
    # Fails harmlessly when another build has just started it, or a server
    # started some other way already runs: either is then used.
    systemd-run --user --scope --quiet --unit=yori-sccache -p TasksMax=4096 -p MemoryMax=8G \
        -- sccache --start-server >/dev/null 2>&1 || true
fi
exec sccache "$@"
