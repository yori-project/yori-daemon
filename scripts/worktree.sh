#!/usr/bin/env bash
# Make a git worktree for a task, ready to build at once (`just worktree`):
#
#   scripts/worktree.sh <dir> <branch> [base]
#
# A new <branch> starts at [base] (main when left out); an existing one is
# checked out as it is (giving a base too is refused). <dir> must not exist:
# nothing already there is ever touched. Each submodule the start pins is
# cloned from the objects this repository already has (the main
# checkout's, else this worktree's), never from the network: a pinned
# commit no local clone has stops it before anything is made, and says how
# to fetch it. Git hard-links those objects, so the clone takes seconds and
# almost no space.
#
# The new worktree's first build then compiles only the workspace's own
# crates: with sccache installed, the dependencies come from its cache
# (docs/engineering/standards.md), and what a build script caches outside
# the checkout is shared too.
set -euo pipefail

say() { echo "worktree: $*" >&2; }
die() {
    say "$*"
    exit 1
}

[ $# -ge 2 ] && [ $# -le 3 ] || die "usage: just worktree <dir> <branch> [base]"
dir="$1"
branch="$2"
base="${3:-}"
[ -n "$dir" ] && [ -n "$branch" ] || die "usage: just worktree <dir> <branch> [base]"
# Relative to where it was asked from (git -C below would take it from the repository).
case "$dir" in /*) ;; *) dir="$PWD/$dir" ;; esac

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [ -e "$dir" ] || [ -L "$dir" ]; then
    die "$dir already exists: give a folder that doesn't, nothing in it is touched"
fi

common="$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir)"

if git -C "$repo" show-ref --verify --quiet "refs/heads/$branch"; then
    [ -z "$base" ] || die "branch $branch already exists: leave out the base to check it out, or name a new branch"
    start="$branch"
    add=("$dir" "$branch")
else
    start="${base:-main}"
    git -C "$repo" rev-parse --verify --quiet "$start^{commit}" >/dev/null || die "no commit $start to start $branch from"
    add=(-b "$branch" "$dir" "$start")
fi

# A local clone of the submodule named `$1`, at `$2`, that has the commit
# `$3`: the main checkout's, else this worktree's; none when neither has it.
local_clone() {
    local name="$1" path="$2" pinned="$3" candidate
    for candidate in "$common/modules/$name" "$(git -C "$repo/$path" rev-parse --absolute-git-dir 2>/dev/null || true)"; do
        [ -n "$candidate" ] && [ -d "$candidate/objects" ] || continue
        if git --git-dir="$candidate" cat-file -e "$pinned^{commit}" 2>/dev/null; then
            echo "$candidate"
            return
        fi
    done
}

# Every submodule the start pins, with the clone it comes from, all found
# before anything is made.
names=()
paths=()
sources=()
while read -r key path; do
    name="${key#submodule.}"
    name="${name%.path}"
    pinned="$(git -C "$repo" rev-parse "$start:$path")"
    source="$(local_clone "$name" "$path" "$pinned")"
    if [ -z "$source" ]; then
        die "no local clone of $path has $pinned, which $start pins: fetch it once in the main checkout (git -C <main checkout>/$path fetch origin $pinned), then run this again"
    fi
    names+=("$name")
    paths+=("$path")
    sources+=("$source")
done < <(git -C "$repo" config --blob "$start:.gitmodules" --get-regexp '^submodule\..*\.path$' 2>/dev/null || true)

git -C "$repo" worktree add "${add[@]}"
for ((i = 0; i < ${#names[@]}; i++)); do
    url="$(git -C "$dir" config -f .gitmodules "submodule.${names[i]}.url")"
    say "cloning ${paths[i]} from ${sources[i]} (no network)"
    # The URL is overridden for this one clone only; the clone's origin is
    # then set back to the submodule's own, as a network clone would have it.
    git -C "$dir" -c protocol.file.allow=always -c "submodule.${names[i]}.url=${sources[i]}" \
        submodule update --init --no-fetch "${paths[i]}"
    git -C "$dir/${paths[i]}" remote set-url origin "$url"
    say "${paths[i]} at $(git -C "$dir/${paths[i]}" rev-parse --short HEAD)"
done
say "ready: $dir on $branch"
