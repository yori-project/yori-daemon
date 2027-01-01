"""Bounded Git bundle checkout, branch restoration, and HEAD ref verification
for Yori's Linux ARM64 sandbox guest clone."""

from collections.abc import Callable
import os, signal, time

import yori_sandbox_clone as clone_base

CHECKOUT_BATCH_FILES = 8192


def _parse_ls_tree_record(raw: bytes | str) -> tuple[int, bytes] | None:
    data = raw if isinstance(raw, bytes) else raw.encode("utf-8", errors="surrogateescape")
    if b"\t" not in data:
        return None
    meta_b, path_b = data.split(b"\t", 1)
    meta = meta_b.split()
    return (int(meta[3]) if len(meta) >= 4 and meta[3].isdigit() else 0), path_b


def _git_tree_bytes(
    repo_dir: str,
    run_as_yori: Callable,
    limit: int,
    deadline: float,
    max_members: int = clone_base.MAX_ARCHIVE_MEMBERS,
) -> tuple[int | None, str | None]:
    total, members = 0, 0

    def check_line(raw: bytes | str) -> str | None:
        nonlocal total, members
        if not raw:
            return None
        members += 1
        if members > max_members:
            return "git checkout exceeds file count limit"
        parsed = _parse_ls_tree_record(raw)
        if parsed is not None:
            total += parsed[0]
            if total > limit:
                return "expanded git checkout exceeds 2 GiB limit"
        return None

    res = clone_base._run_bounded(run_as_yori, ["git", "-C", repo_dir, "ls-tree", "-r", "-l", "HEAD"], deadline, {"on_line": check_line})
    if res.returncode != 0:
        return None, clone_base._safe_text(res.stderr) or "failed to measure git checkout size"
    if members == 0 and res.stdout:
        for line in clone_base._raw_output(res.stdout).splitlines():
            if err := check_line(line):
                return None, err
    return total, None


def _collect_git_tree_entries(staging_fd: int, run_as_yori: Callable, limit: int, deadline: float) -> tuple[list[tuple[int, bytes]] | None, str | None]:
    entries: list[tuple[int, bytes]] = []
    total = 0

    def on_rec(raw: bytes | str) -> str | None:
        nonlocal total
        if not raw:
            return None
        if len(entries) >= clone_base.MAX_ARCHIVE_MEMBERS:
            return "git checkout exceeds file count limit"
        parsed = _parse_ls_tree_record(raw)
        if parsed is None:
            return None
        total += parsed[0]
        if total > limit:
            return "expanded git checkout exceeds 2 GiB limit"
        entries.append(parsed)
        return None

    opts = {"cwd_fd": staging_fd, "on_line": on_rec, "sep": b"\x00"}
    res = clone_base._run_bounded(run_as_yori, ["git", "-C", "project", "ls-tree", "-r", "-l", "-z", "HEAD"], deadline, opts)
    if res.returncode != 0:
        return None, clone_base._safe_text(res.stderr) or "failed to measure git checkout size"
    if not entries and res.stdout:
        for rec in clone_base._raw_output(res.stdout).split(b"\x00"):
            if err := on_rec(rec):
                return None, err
    return entries, None


def _next_checkout_batch(entries: list[tuple[int, bytes]], idx: int, remaining: int) -> tuple[list[bytes], int]:
    batch: list[bytes] = []
    raw_sum, max_sz, cap = 0, 0, max(1, remaining // 4)
    while idx < len(entries) and len(batch) < CHECKOUT_BATCH_FILES:
        sz, path_b = entries[idx]
        next_n = len(batch) + 1
        next_max = max(max_sz, sz)
        if batch and (raw_sum + sz > cap or next_max * 4 > remaining // next_n):
            break
        batch.append(path_b)
        raw_sum, max_sz = raw_sum + sz, next_max
        idx += 1
    return batch, idx


def _batch_written_bytes(project_fd: int, batch: list[bytes]) -> int:
    written = 0
    for path_b in batch:
        try:
            written += max(0, os.lstat(os.fsdecode(path_b), dir_fd=project_fd).st_size)
        except OSError:
            continue
    return written


def _is_fsize_error(res) -> bool:
    stderr = clone_base._safe_text(res.stderr)
    return res.returncode in (-signal.SIGXFSZ, 128 + signal.SIGXFSZ) or "unable to write file" in stderr or "File too large" in stderr


def _checkout_batch_error(res) -> str:
    return "expanded git checkout exceeds 2 GiB limit" if _is_fsize_error(res) else (clone_base._safe_text(res.stderr) or "git checkout failed")


def _run_checkout_index(staging_fd: int, batch: list[bytes], run_as_yori: Callable, fsize_limit: int, dl: float):
    opts = {"cwd_fd": staging_fd, "input_bytes": b"\x00".join(batch) + b"\x00", "fsize_limit": max(0, fsize_limit)}
    return clone_base._run_bounded(run_as_yori, ["git", "-c", "core.hooksPath=/dev/null", "-C", "project", "checkout-index", "--stdin", "-z", "-f"], dl, opts)


def _materialize_bisect(fds: tuple[int, int], batch: list[bytes], run_as_yori: Callable, used: int, limit_dl: tuple[int, float]) -> tuple[int, str | None]:
    mid = len(batch) // 2
    used, err = _materialize_batch(fds, batch[:mid], run_as_yori, used, limit_dl)
    if err:
        return used, err
    return _materialize_batch(fds, batch[mid:], run_as_yori, used, limit_dl)


def _unlink_batch_paths(project_fd: int, batch: list[bytes]) -> None:
    for path_b in batch:
        try:
            os.unlink(os.fsdecode(path_b), dir_fd=project_fd)
        except OSError:
            pass


def _materialize_batch(fds: tuple[int, int], batch: list[bytes], run_as_yori: Callable, used: int, limit_dl: tuple[int, float]) -> tuple[int, str | None]:
    staging_fd, project_fd = fds
    max_expanded, dl = limit_dl
    remaining = max_expanded - used
    if remaining < 0:
        return used, "expanded git checkout exceeds 2 GiB limit"
    # Bound aggregate writes across all files in `batch`: N * (remaining // N) <= remaining.
    per_file_cap = remaining // max(1, len(batch))
    res = _run_checkout_index(staging_fd, batch, run_as_yori, per_file_cap, dl)
    if res.returncode != 0:
        if len(batch) > 1 and _is_fsize_error(res):
            _unlink_batch_paths(project_fd, batch)
            return _materialize_bisect(fds, batch, run_as_yori, used, limit_dl)
        return used, _checkout_batch_error(res)
    used += _batch_written_bytes(project_fd, batch)
    if used > max_expanded:
        return used, "expanded git checkout exceeds 2 GiB limit"
    return used, None


def _materialize_git_batches(staging_fd: int, entries: list[tuple[int, bytes]], run_as_yori: Callable, used: int, limit_dl: tuple[int, float]) -> str | None:
    max_expanded, _dl = limit_dl
    ordered = sorted(entries, key=lambda item: item[0])
    project_fd = os.open("project", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=staging_fd)
    try:
        idx = 0
        while idx < len(ordered):
            remaining = max_expanded - used
            if remaining < 0:
                return "expanded git checkout exceeds 2 GiB limit"
            batch, idx = _next_checkout_batch(ordered, idx, remaining)
            used, err = _materialize_batch((staging_fd, project_fd), batch, run_as_yori, used, limit_dl)
            if err:
                return err
        return None
    finally:
        os.close(project_fd)


def _read_tree_within_budget(staging_fd: int, run_as_yori: Callable, fsize_limit: int, deadline: float) -> str | None:
    rt = clone_base._run_bounded(
        run_as_yori,
        ["git", "-C", "project", "read-tree", "HEAD"],
        deadline,
        {"cwd_fd": staging_fd, "fsize_limit": max(0, fsize_limit)},
    )
    if rt.returncode == 0:
        return None
    if rt.returncode in (-signal.SIGXFSZ, 128 + signal.SIGXFSZ):
        return "expanded git checkout exceeds 2 GiB limit"
    return clone_base._safe_text(rt.stderr) or "git read-tree failed"


def _checkout_git_within_budget(staging_fd: int, run_as_yori: Callable, max_expanded: int, deadline: float) -> str | None:
    initial_git_bytes = clone_base._dir_size_at(staging_fd, "project", max_expanded)
    if initial_git_bytes is None:
        return "expanded git checkout exceeds 2 GiB limit"
    # Enforce member-count and total-size limits BEFORE materializing `.git/index`.
    entries, tree_err = _collect_git_tree_entries(staging_fd, run_as_yori, max_expanded - initial_git_bytes, deadline)
    if tree_err or entries is None:
        return tree_err or "failed to measure git checkout size"
    if err := _read_tree_within_budget(staging_fd, run_as_yori, max_expanded - initial_git_bytes, deadline):
        return err
    # Re-measure `.git` AFTER `read-tree HEAD` so `.git/index` is counted in the write-time budget.
    git_bytes = clone_base._dir_size_at(staging_fd, "project", max_expanded)
    if git_bytes is None or sum(sz for sz, _ in entries) > max_expanded - git_bytes:
        return "expanded git checkout exceeds 2 GiB limit"
    if err := _materialize_git_batches(staging_fd, entries, run_as_yori, git_bytes, (max_expanded, deadline)):
        return err
    clone_base._run_bounded(run_as_yori, ["git", "-C", "project", "update-index", "-q", "--refresh"], deadline, {"cwd_fd": staging_fd})
    return "expanded git checkout exceeds 2 GiB limit" if clone_base._dir_size_at(staging_fd, "project", max_expanded) is None else None


_REF_BATCH_SIZE = 32
_MIN_LOOSE_REF_BYTES = 41


def _stream_git_lines(staging_fd: int, run_as_yori: Callable, args: list[str], dl: float, fail_msg: str) -> tuple[list[bytes] | None, str | None]:
    lines: list[bytes] = []
    def on_rec(raw: bytes | str) -> str | None:
        if not raw: return None
        if len(lines) >= clone_base.MAX_ARCHIVE_MEMBERS: return "expanded git checkout exceeds 2 GiB limit"
        lines.append(clone_base._raw_output(raw)); return None
    res = clone_base._run_bounded(run_as_yori, args, dl, {"cwd_fd": staging_fd, "on_line": on_rec})
    if res.returncode != 0: return None, clone_base._safe_text(res.stderr) or fail_msg
    if not lines and res.stdout:
        for rec in clone_base._raw_output(res.stdout).split(b"\n"):
            if err := on_rec(rec): return None, err
    return lines, None


def _build_branch_updates(ref_lines: list[bytes], head_lines: list[bytes]) -> list[tuple[bytes, bytes]]:
    existing, updates = set(head_lines), []
    for rec in ref_lines:
        if b" " not in rec: continue
        oid, branch = rec.split(b" ", 1)
        if branch and branch != b"HEAD" and branch not in existing:
            updates.append((branch, b"create refs/heads/" + branch + b"\x00" + oid + b"\x00"))
    return updates


def _verify_head_ref_matches(staging_fd: int, run_as_yori: Callable, dl: float, head_ref: str) -> str | None:
    head_oid = clone_base._run_bounded(run_as_yori, ["git", "-C", "project", "rev-parse", "--verify", "--quiet", "HEAD^{commit}"], dl, {"cwd_fd": staging_fd})
    ref_oid = clone_base._run_bounded(run_as_yori, ["git", "-C", "project", "rev-parse", "--verify", "--quiet", f"{head_ref}^{{commit}}"], dl, {"cwd_fd": staging_fd})
    if head_oid.returncode != 0 or ref_oid.returncode != 0:
        return "cloned branch ref does not match bundled HEAD"
    if clone_base._raw_output(head_oid.stdout).strip() != clone_base._raw_output(ref_oid.stdout).strip():
        return "cloned branch ref does not match bundled HEAD"
    return None


def _restore_head_ref(staging_fd: int, run_as_yori: Callable, dl: float, head_ref: str | None) -> str | None:
    if head_ref is None:
        return None
    if head_ref == "":
        res = clone_base._run_bounded(run_as_yori, ["git", "-c", "core.hooksPath=/dev/null", "-c", "core.logAllRefUpdates=false", "-C", "project", "checkout", "--detach", "HEAD"], dl, {"cwd_fd": staging_fd})
        return None if res.returncode == 0 else (clone_base._safe_text(res.stderr) or "git detach HEAD failed")
    if not isinstance(head_ref, str) or not head_ref.startswith("refs/heads/"):
        return "invalid cloned HEAD branch ref"
    if err := _verify_head_ref_matches(staging_fd, run_as_yori, dl, head_ref):
        return err
    res = clone_base._run_bounded(run_as_yori, ["git", "-c", "core.logAllRefUpdates=false", "-C", "project", "symbolic-ref", "HEAD", head_ref], dl, {"cwd_fd": staging_fd})
    return None if res.returncode == 0 else (clone_base._safe_text(res.stderr) or "git symbolic-ref HEAD failed")


def _apply_branch_chunk(staging_fd: int, run_as_yori: Callable, dl: float, chunk: list[bytes], fsize_limit: int) -> str | None:
    opts = {"cwd_fd": staging_fd, "input_bytes": b"".join(chunk), "fsize_limit": max(0, fsize_limit)}
    upd = clone_base._run_bounded(run_as_yori, ["git", "-c", "core.logAllRefUpdates=false", "-C", "project", "update-ref", "--stdin", "-z"], dl, opts)
    if upd.returncode == 0: return None
    return "expanded git checkout exceeds 2 GiB limit" if _is_fsize_error(upd) else (clone_base._safe_text(upd.stderr) or "git branch restore failed")


def _file_size_at(staging_fd: int, rel_path: str) -> int:
    try: return max(0, os.lstat(rel_path, dir_fd=staging_fd).st_size)
    except OSError: return 0


def _git_ref_store_bytes(staging_fd: int, limit: int) -> int | None:
    total = _file_size_at(staging_fd, "project/.git/packed-refs")
    for sub in ("project/.git/refs", "project/.git/reftable"):
        if total > limit: return None
        try: os.lstat(sub, dir_fd=staging_fd)
        except OSError: continue
        sz = clone_base._dir_size_at(staging_fd, sub, limit - total)
        if sz is None: return None
        total += sz
    return None if total > limit else total


def _measure_branch_chunk(staging_fd: int, branches: list[bytes], used: int, packed_prev: int, base_limit: tuple[int, int]) -> tuple[int | None, int]:
    base_non_refs, max_expanded = base_limit
    delta, missing = 0, False
    for branch in branches:
        try:
            delta += max(_MIN_LOOSE_REF_BYTES, os.lstat(f"project/.git/refs/heads/{os.fsdecode(branch)}", dir_fd=staging_fd).st_size)
        except OSError:
            missing = True
    packed_now = _file_size_at(staging_fd, "project/.git/packed-refs")
    if missing:
        refs_now = _git_ref_store_bytes(staging_fd, max_expanded - base_non_refs)
        return (None if refs_now is None else base_non_refs + refs_now), packed_now
    next_used = used + delta + max(0, packed_now - packed_prev)
    return (None if next_used > max_expanded else next_used), packed_now


def _apply_branch_updates(staging_fd: int, run_as_yori: Callable, records: list[tuple[bytes, bytes]], used: int, limit_dl: tuple[int, float]) -> str | None:
    max_expanded, dl = limit_dl
    refs_base = _git_ref_store_bytes(staging_fd, max_expanded)
    if refs_base is None or len(records) * _MIN_LOOSE_REF_BYTES > max_expanded - used:
        return "expanded git checkout exceeds 2 GiB limit"
    base_non_refs, packed_prev = max(0, used - refs_base), _file_size_at(staging_fd, "project/.git/packed-refs")
    for start in range(0, len(records), _REF_BATCH_SIZE):
        chunk = records[start : start + _REF_BATCH_SIZE]
        remaining = max_expanded - used
        if len(chunk) * _MIN_LOOSE_REF_BYTES > remaining:
            return "expanded git checkout exceeds 2 GiB limit"
        if err := _apply_branch_chunk(staging_fd, run_as_yori, dl, [c for _, c in chunk], remaining // len(chunk)):
            return err
        used, packed_prev = _measure_branch_chunk(staging_fd, [b for b, _ in chunk], used, packed_prev, (base_non_refs, max_expanded))
        if used is None:
            return "expanded git checkout exceeds 2 GiB limit"
    return None


def _restore_bundle_branches(staging_fd: int, run_as_yori: Callable, used: int, limit_dl: tuple[int, float], head_ref: str | None = None) -> str | None:
    _max_expanded, dl = limit_dl
    ref_lines, err = _stream_git_lines(staging_fd, run_as_yori, ["git", "-C", "project", "for-each-ref", "--format=%(objectname) %(refname:lstrip=3)", "refs/remotes/origin"], dl, "git for-each-ref failed")
    if err is not None or ref_lines is None: return err or "git for-each-ref failed"
    head_lines, err = _stream_git_lines(staging_fd, run_as_yori, ["git", "-C", "project", "for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"], dl, "git heads listing failed")
    if err is not None or head_lines is None: return err or "git heads listing failed"
    if records := _build_branch_updates(ref_lines, head_lines):
        if err := _apply_branch_updates(staging_fd, run_as_yori, records, used, limit_dl): return err
    rem = clone_base._run_bounded(run_as_yori, ["git", "-C", "project", "remote", "remove", "origin"], dl, {"cwd_fd": staging_fd})
    if rem.returncode != 0: return clone_base._safe_text(rem.stderr) or "git remote remove origin failed"
    return _restore_head_ref(staging_fd, run_as_yori, dl, head_ref)


def _read_bundle_header(f, max_expanded: int) -> tuple[tuple[int, int] | None, str | None]:
    header = f.readline(256)
    if not header.startswith((b"# v2 git bundle", b"# v3 git bundle")):
        return None, "invalid git bundle header"
    count, ref_bytes, hash_len = 0, 0, 20
    while (line := f.readline(65536)) not in (b"\n", b"\r\n"):
        if not line or (len(line) == 65536 and not line.endswith(b"\n")):
            return None, "invalid or truncated git bundle header"
        if line.startswith(b"@"):
            hash_len = 32 if line.strip() == b"@object-format=sha256" else hash_len
            continue
        if line.startswith(b"-"):
            return None, "git bundle has prerequisites and is not self-contained"
        count, ref_bytes = count + 1, ref_bytes + len(line)
        if count > clone_base.MAX_ARCHIVE_MEMBERS or ref_bytes > max_expanded:
            return None, "expanded git checkout exceeds 2 GiB limit"
    return (ref_bytes, hash_len), None


def _check_bundle_budget(tmp_path: str, max_expanded: int) -> tuple[int | None, str | None]:
    try:
        with open(tmp_path, "rb") as f:
            bundle_size = os.fstat(f.fileno()).st_size
            parsed, err = _read_bundle_header(f, max_expanded)
            if err is not None or parsed is None:
                return None, err or "invalid git bundle header"
            pack_bytes, pack_hdr = max(0, bundle_size - f.tell()), f.read(12)
    except OSError as exc:
        return None, f"failed to inspect git bundle: {exc}"
    if len(pack_hdr) < 12 or pack_hdr[:4] != b"PACK":
        return None, "invalid git bundle pack payload"
    ref_bytes, hash_len = parsed
    idx_bytes = 1032 + (hash_len + 8) * int.from_bytes(pack_hdr[8:12], "big") + 2 * hash_len
    refs_and_meta = 2 * ref_bytes + 512 + len(os.fsencode(tmp_path))
    if pack_bytes + idx_bytes + refs_and_meta > max_expanded:
        return None, "expanded git checkout exceeds 2 GiB limit"
    return min(max_expanded, max(pack_bytes, idx_bytes, refs_and_meta, 1024)), None


def _clone_git_bundle(tmp_path: str, dest: str, run_as_yori: Callable, opts: clone_base.CloneOptions | None = None) -> dict:
    o = opts or clone_base.CloneOptions()
    dl = o.deadline if o.deadline is not None else time.monotonic() + clone_base.CLONE_DEADLINE_SECS
    git_clone = [
        "git", "-c", "core.hooksPath=/dev/null", "-c", "core.logAllRefUpdates=false",
        "-c", "transfer.unpackLimit=1", "-c", "fetch.unpackLimit=1", "-c", "gc.auto=0",
        "clone", "--template=", "--origin", "origin", "--no-checkout", tmp_path, "project",
    ]

    def populate(staging_fd: int) -> str | None:
        fsize_cap, err = _check_bundle_budget(tmp_path, o.max_expanded)
        if err is not None:
            return err
        res = clone_base._run_bounded(run_as_yori, git_clone, dl, {"cwd_fd": staging_fd, "fsize_limit": max(0, fsize_cap or 0)})
        if res.returncode != 0:
            return "expanded git checkout exceeds 2 GiB limit" if _is_fsize_error(res) else (clone_base._safe_text(res.stderr) or "git clone failed")
        if err := _checkout_git_within_budget(staging_fd, run_as_yori, o.max_expanded, dl):
            return err
        used = clone_base._dir_size_at(staging_fd, "project", o.max_expanded)
        if used is None:
            return "expanded git checkout exceeds 2 GiB limit"
        if err := _restore_bundle_branches(staging_fd, run_as_yori, used, (o.max_expanded, dl), head_ref=o.head_ref):
            return err
        return "expanded git checkout exceeds 2 GiB limit" if clone_base._dir_size_at(staging_fd, "project", o.max_expanded) is None else None

    return clone_base._stage_and_publish(dest, o.pw, "git", populate, dl)
