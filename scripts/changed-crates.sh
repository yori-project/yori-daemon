#!/usr/bin/env bash
# The crates changed since this branch left main, as cargo's `-p <name>`
# arguments, for `just quick`. Changes counted: commits since the merge
# base, staged, unstaged and untracked files. `--workspace` when a file
# every crate builds from changed (the root Cargo.toml, Cargo.lock, the
# pinned toolchain, vendored code or a crate's `.env` pins, which build
# scripts read); nothing when no crate changed. A crate that compiles
# another's files in place, through a `#[path]` or a link, counts as
# changed with the folder they are in.
#
#   scripts/changed-crates.sh          # say, -p yori-one -p yori-other
#   scripts/changed-crates.sh other    # against another base branch
set -euo pipefail

# The path `target` names from the folder `from`, without `.` or `..`.
resolve() {
    local part
    local -a raw parts=()
    IFS=/ read -ra raw <<<"$1/$2"
    for part in "${raw[@]}"; do
        case "$part" in
        '' | .) ;;
        ..) unset "parts[$((${#parts[@]} - 1))]" ;;
        *) parts+=("$part") ;;
        esac
    done
    (
        IFS=/
        echo "${parts[*]}"
    )
}

# The folders of other crates that the crate in `dir` compiles from in place:
# where its `#[path]`s and links lead, each as `crates/<crate>/<folder>/`.
outside_folders() {
    local dir="${1%/}" file target resolved
    {
        grep -rHoE '#\[path = "[^"]+"' "$dir" --include='*.rs' | sed -E 's/:#\[path = "/ /; s/"$//' || true
        find "$dir" -type l | while read -r file; do echo "$file $(readlink "$file")"; done
    } | while read -r file target; do
        resolved="$(resolve "$(dirname "$file")" "$target")"
        case "$resolved" in
        "$dir"/*) ;;
        crates/*) echo "$(dirname "$resolved")/" ;;
        esac
    done | sort -u
}

base="$(git merge-base HEAD "${1:-main}")"
files="$(
    {
        git diff --name-only "$base"
        git ls-files --others --exclude-standard
    } | sort -u
)"

if grep -qxE 'Cargo\.toml|Cargo\.lock|rust-toolchain\.toml|crates/[^/]+/[^/]+\.env|vendor/[^/]+' <<<"$files"; then
    echo --workspace
    exit 0
fi

dirs="$(grep -oE '^crates/[^/]+' <<<"$files" || true)"
for dir in crates/*/; do
    while read -r folder; do
        if [ -n "$folder" ] && grep -q "^$folder" <<<"$files"; then
            dirs+=$'\n'"${dir%/}"
            break
        fi
    done <<<"$(outside_folders "$dir")"
done

args=()
for dir in $(sort -u <<<"$dirs"); do
    [ -f "$dir/Cargo.toml" ] || continue
    name="$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$dir/Cargo.toml" | head -1)"
    args+=(-p "$name")
done
echo "${args[@]}"
