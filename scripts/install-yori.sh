#!/usr/bin/env bash
# Install a `yori` for this user and restart the daemon onto it without
# ending any terminal, in steps, so an install script can install what
# else it installs between them: after `check`, before anything of
# `yori` is replaced.
#
#   scripts/install-yori.sh places <yori> <dir> [--real]
#   scripts/install-yori.sh check <yori> <dir> [--force] [--real]
#   scripts/install-yori.sh install <yori> <dir> [--force] [--real]
#
# places: <yori> itself says whether it may be installed into <dir> with
#   this environment's YORI_HOME and HOME (`yori check-install`), before
#   any daemon is asked or any home made. A trial install (HOME other than
#   your home, <dir> other than ~/.local/bin, or YORI_HOME other than
#   ~/.yori) must set YORI_HOME, and neither it nor <dir> may be at or
#   inside a real default folder, nor be or hold the real home, nor hold
#   HOME; a relative folder, or YORI_HOME set but empty, is always refused.
#   --real: The folders given are your real setup, not a trial install:
#   install there even outside the defaults (a relative or empty folder is
#   still refused). It writes nothing and asks no daemon. A yori from before the check is
#   refused, as is one that is missing or doesn't run.
# check: places, then the running daemon is asked whether it would hand
#   over to <yori> (`yori restart --check`): one that can't take over
#   (it doesn't speak a running holder's protocol major, or doesn't read
#   a file the running daemon reads) is refused, --force or not. When either fails it says why
#   and fails: nothing may be installed then.
# install: places again (each step is safe called alone), then <yori> is
#   written beside <dir>/yori and renamed over it, so a running `yori`
#   (the daemon, holders, attached clients) is never half-replaced: they
#   keep running the old file until they exit. Then `yori restart`: the
#   daemon saves its screens and hands over, the new build's daemon adopts
#   the holders (old holders drain) and attached clients reconnect by
#   themselves. It prints what happened, and fails with the restart's
#   status when the restart fails.
set -euo pipefail

usage="usage: scripts/install-yori.sh places|check|install <yori> <dir> [--force] [--real]"
step="${1:-}"
case "$step" in
    places | check | install) ;;
    *)
        echo "$usage" >&2
        exit 2
        ;;
esac
built="${2:?$usage}"
dir="${3:?$usage}"
shift 3
force=""
real=""
for flag in "$@"; do
    case "$flag" in
        --force) force=--force ;;
        --real) real=--real ;;
        *)
            echo "$usage" >&2
            exit 2
            ;;
    esac
done

not_a_yori() {
    echo "not installed: $built is missing or isn't a working yori binary" >&2
    exit 1
}

# `yori check-install` exits 1 having said why, and 2 only when it doesn't
# know the command (clap's usage error): a yori from before it. One that
# fails saying nothing (a crash, or no yori at all) isn't a working yori.
if [ ! -f "$built" ] || [ ! -x "$built" ]; then
    not_a_yori
fi
said=0
why="$("$built" check-install $real -- "$dir" 2>&1 >/dev/null)" || said=$?
case "$said" in
    0) ;;
    1)
        [ -n "$why" ] || not_a_yori
        echo "$why" >&2
        exit 1
        ;;
    2)
        echo "nothing installed: $built is a yori from before \`yori check-install\`, so it can't say whether it may be installed here" >&2
        exit 1
        ;;
    *) not_a_yori ;;
esac
if [ "$step" = places ]; then
    exit 0
fi

if [ "$step" = check ]; then
    # `yori restart` exits 3 when the running daemon is too old to hand over
    # at all (it predates holders): installing is fine, it just keeps the
    # old build until it stops.
    check=0
    "$built" restart --check $force || check=$?
    case "$check" in
        0 | 3) exit 0 ;;
        *)
            echo "not installed: the running daemon won't hand over to this build (see above); nothing was replaced" >&2
            exit 1
            ;;
    esac
fi

mkdir -p "$dir"
dest="$dir/yori"
before=""
if [ -x "$dest" ]; then
    # Its first line: a line about a newer release may follow it.
    before="$("$dest" --version 2>/dev/null)"
    before="${before%%$'\n'*}"
    [ -n "$before" ] || before="an unknown version"
fi

# Same directory as the destination, so the rename below is atomic.
tmp="$(mktemp "$dir/.yori.new.XXXXXX")"
trap 'rm -f "$tmp"' EXIT
cp "$built" "$tmp"
chmod 755 "$tmp"
mv -f "$tmp" "$dest"
trap - EXIT

after="$("$dest" --version)"
after="${after%%$'\n'*}"
if [ -n "$before" ]; then
    echo "installed $after to $dest (replaced $before)"
else
    echo "installed $after to $dest"
fi

case ":$PATH:" in
    *":$dir:"*) ;;
    *) echo "note: $dir is not on your PATH" ;;
esac

# Prints "restarted onto 0.2.0 (build …); 7 terminals kept", or that no
# daemon is running (the next yori command starts the new build). The 3
# of a daemon too old to hand over is no failure, as in `check`.
restarted=0
"$dest" restart $force || restarted=$?
case "$restarted" in
    0 | 3) ;;
    *) exit "$restarted" ;;
esac
