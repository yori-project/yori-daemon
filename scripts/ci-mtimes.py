#!/usr/bin/env python3
"""Keep Cargo's view of unchanged sources across CI runs (the release
workflow; the repository's doc on releases, Caching).

Cargo rebuilds one of the workspace's crates when a source file of it is
newer than the build it kept. A fresh checkout gives every file the time
of the checkout, so every crate looks edited even with the build cache
restored. This gives each file back the time it had when the cached build
was made, but only when its content is exactly what it was then: a file
that differs keeps its checkout time, so its crate is rebuilt. Content is
compared, never times taken from git history (a merge or a rebase can
bring in a change older than the cached build, which would then look
unchanged).

    scripts/ci-mtimes.py record target/source-stamps.tsv
    scripts/ci-mtimes.py restore target/source-stamps.tsv

`record` writes the SHA-256 and modification time of each tracked file.
`restore` puts back the times of those whose content is the same now.
The pins tool handles directories and Git metadata watched by Cargo. A missing record restores nothing.
"""

import hashlib
import os
import subprocess
import sys


def tracked():
    """Each tracked file's path and the SHA-256 of what is in it now (on
    disk, whatever the index says)."""
    out = subprocess.run(["git", "ls-files", "-s", "-z"], check=True, capture_output=True).stdout
    paths = []
    for entry in out.split(b"\0"):
        if not entry:
            continue
        meta, path = entry.split(b"\t", 1)
        if meta.split(b" ")[0] == b"160000":
            continue
        paths.append(os.fsdecode(path))
    for path in paths:
        try:
            # Cargo watches the link itself. Its target is tracked separately.
            if os.path.islink(path):
                yield path, hashlib.sha256(b"link\0" + os.fsencode(os.readlink(path))).hexdigest()
                continue
            with open(path, "rb") as f:
                yield path, hashlib.sha256(f.read()).hexdigest()
        except OSError:
            pass


def record(stamps):
    os.makedirs(os.path.dirname(stamps) or ".", exist_ok=True)
    tmp = stamps + ".tmp"
    with open(tmp, "w", encoding="utf-8") as out:
        for path, content in tracked():
            try:
                mtime = os.lstat(path).st_mtime_ns
            except OSError:
                continue
            out.write(f"{content}\t{mtime}\t{path}\n")
    os.replace(tmp, stamps)


def restore(stamps):
    try:
        with open(stamps, encoding="utf-8") as f:
            kept = {}
            for line in f:
                content, mtime, path = line.rstrip("\n").split("\t", 2)
                kept[path] = (content, int(mtime))
    except FileNotFoundError:
        print(f"ci-mtimes: no {stamps}: every file keeps its checkout time")
        return
    same = differs = 0
    for path, content in tracked():
        was = kept.get(path)
        if was and was[0] == content:
            os.utime(path, ns=(was[1], was[1]), follow_symlinks=False)
            same += 1
        else:
            differs += 1
    print(f"ci-mtimes: {same} files as the cached build had them, {differs} changed or new")


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in ("record", "restore"):
        sys.exit("usage: ci-mtimes.py record|restore <stamps file>")
    (record if sys.argv[1] == "record" else restore)(sys.argv[2])


if __name__ == "__main__":
    main()
