"""Isolated guest project clone staging, archive validation, and git bundle
checkout for Yori's Linux ARM64 sandbox."""

from collections.abc import Callable
from dataclasses import dataclass
import ctypes, errno, os, pwd, secrets, tarfile, time

MAX_CLONE_BYTES = 2 * 1024 * 1024 * 1024
MAX_ARCHIVE_MEMBERS = 200_000
CLONE_DEADLINE_SECS = 75.0


@dataclass(frozen=True)
class CloneOptions:
    pw: pwd.struct_passwd | None = None
    max_expanded: int = MAX_CLONE_BYTES
    deadline: float | None = None
    head_ref: str | None = None


def _is_valid_project_name(name: str) -> bool:
    return bool(name) and name not in (".", "..") and "/" not in name and "\\" not in name and not name.startswith(".") and all(ord(c) >= 0x20 for c in name)


def _validate_tar_member(member: tarfile.TarInfo) -> str | None:
    norm = os.path.normpath(member.name)
    if os.path.isabs(member.name) or norm == ".." or norm.startswith("../"):
        return f"unsafe path in archive: {member.name}"
    if member.issym() or member.islnk():
        link = member.linkname
        if os.path.isabs(link) or os.path.normpath(os.path.join(os.path.dirname(norm), link)).startswith(".."):
            return f"unsafe link in archive: {member.name}"
    if member.isdev() or member.isfifo():
        return f"unsupported special file in archive: {member.name}"
    return None


class _DeadlineTimeout(Exception):
    pass

class _DeadlineFile:
    def __init__(self, f, dl: float):
        self._f, self._dl = f, dl

    def read(self, n: int = -1) -> bytes:
        if time.monotonic() >= self._dl:
            raise _DeadlineTimeout()
        return self._f.read(65536 if n < 0 or n > 65536 else n)


def _scan_tar_stream(tf: tarfile.TarFile, max_expanded: int, max_members: int, deadline: float | None) -> str | None:
    total, count = 0, 0
    for member in tf:
        if deadline is not None and time.monotonic() >= deadline:
            return "guest clone timed out"
        count += 1
        if count > max_members:
            return "archive exceeds file count limit"
        if err := _validate_tar_member(member):
            return err
        total += max(0, member.size)
        if total > max_expanded:
            return "expanded archive exceeds 2 GiB limit"
    return None


def _validate_tar_archive(tmp_path: str, max_expanded: int = MAX_CLONE_BYTES, max_members: int = MAX_ARCHIVE_MEMBERS, deadline: float | None = None) -> str | None:
    if deadline is not None and time.monotonic() >= deadline:
        return "guest clone timed out"
    try:
        with open(tmp_path, "rb") as raw:
            stream = _DeadlineFile(raw, deadline) if deadline is not None else raw
            with tarfile.open(fileobj=stream, mode="r|gz") as tf:
                return _scan_tar_stream(tf, max_expanded, max_members, deadline)
    except _DeadlineTimeout:
        return "guest clone timed out"
    except (tarfile.TarError, OSError) as exc:
        return f"invalid archive: {exc}"


def _verify_home_dev(pw: pwd.struct_passwd | None) -> int | None:
    if pw is None:
        return None
    home_abs = os.path.abspath(pw.pw_dir)
    if os.path.islink(home_abs) or os.path.realpath(home_abs) != home_abs:
        raise PermissionError("sandbox home directory must not be a symlink")
    return os.lstat(home_abs).st_dev


def _open_isolated_parent(parent: str, pw: pwd.struct_passwd | None) -> int:
    parent_abs = os.path.abspath(parent)
    home_dev = _verify_home_dev(pw)
    created = False
    try:
        os.mkdir(parent_abs, 0o755)
        created = True
    except FileExistsError:
        pass
    fd = os.open(parent_abs, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        fd_path = f"/proc/self/fd/{fd}"
        if os.path.exists(fd_path) and os.path.realpath(fd_path) != parent_abs:
            raise PermissionError("sandbox projects directory must not traverse symlinks")
        if home_dev is not None and os.fstat(fd).st_dev != home_dev:
            raise PermissionError("sandbox projects directory must reside on guest root disk")
        if created and pw is not None:
            os.fchown(fd, pw.pw_uid, pw.pw_gid)
        return fd
    except Exception:
        os.close(fd)
        raise


def _rmtree_at(parent_fd: int, name: str) -> None:
    try:
        fd = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=parent_fd)
    except OSError:
        return
    try:
        for entry in os.listdir(fd):
            try:
                os.unlink(entry, dir_fd=fd)
            except (IsADirectoryError, PermissionError):
                _rmtree_at(fd, entry)
            except OSError:
                pass
    finally:
        os.close(fd)
    try:
        os.rmdir(name, dir_fd=parent_fd)
    except OSError:
        pass


def _publish_staged_dir(staging_fd: int, parent_fd: int, leaf: str) -> None:
    fn = getattr(ctypes.CDLL(None, use_errno=True), "renameat2", None)
    if fn is not None:
        fn.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
        fn.restype = ctypes.c_int
        if fn(staging_fd, b"project", parent_fd, os.fsencode(leaf), 1) != 0:
            err = ctypes.get_errno()
            raise OSError(err, os.strerror(err), "project", None, leaf)
        return
    try:
        os.lstat(leaf, dir_fd=parent_fd)
        raise FileExistsError(errno.EEXIST, os.strerror(errno.EEXIST), leaf)
    except FileNotFoundError:
        pass
    os.rename("project", leaf, src_dir_fd=staging_fd, dst_dir_fd=parent_fd)


def _stage_and_publish(dest: str, pw: pwd.struct_passwd | None, method: str, populate: Callable[[str, int], str | None]) -> dict:
    parent, leaf = os.path.dirname(dest), os.path.basename(dest)
    try:
        parent_fd = _open_isolated_parent(parent, pw)
    except OSError as exc:
        return {"ok": False, "error": f"clone destination rejected: {exc}"}
    staging_name, staging_fd = f".yori-clone-{os.getpid()}-{secrets.token_hex(6)}", -1
    try:
        try:
            os.lstat(leaf, dir_fd=parent_fd)
            return {"ok": False, "error": f"project folder already exists at {dest}"}
        except FileNotFoundError:
            pass
        os.mkdir(staging_name, 0o700, dir_fd=parent_fd)
        staging_fd = os.open(staging_name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=parent_fd)
        if pw is not None:
            os.fchown(staging_fd, pw.pw_uid, pw.pw_gid)
        err = populate(os.path.join(os.path.abspath(parent), staging_name, "project"), staging_fd)
        if err:
            return {"ok": False, "error": err}
        _publish_staged_dir(staging_fd, parent_fd, leaf)
        return {"ok": True, "guest_path": dest, "method": method}
    except FileExistsError:
        return {"ok": False, "error": f"project folder already exists at {dest}"}
    except OSError as exc:
        return {"ok": False, "error": f"clone publish failed: {exc}"}
    finally:
        if staging_fd >= 0:
            os.close(staging_fd)
        _rmtree_at(parent_fd, staging_name)
        os.close(parent_fd)


def _safe_text(val: bytes | str | None) -> str:
    if not val:
        return ""
    raw = val if isinstance(val, bytes) else val.encode("utf-8", errors="surrogateescape")
    return raw.decode("utf-8", errors="replace").strip()


def _raw_output(val: bytes | str | None) -> bytes:
    if not val:
        return b""
    return val if isinstance(val, bytes) else val.encode("utf-8", errors="surrogateescape")


def _run_bounded(
    run_as_yori: Callable,
    cmd: list[str],
    deadline: float,
    on_line: Callable | None = None,
    input_bytes: bytes | None = None,
):
    rem = deadline - time.monotonic()
    if rem <= 0:
        return type("Res", (), {"returncode": 124, "stdout": "", "stderr": "guest clone timed out"})()
    kw: dict = {"capture": True, "timeout": rem}
    if on_line is not None:
        kw["on_line"] = on_line
    if input_bytes is not None:
        kw["input_bytes"] = input_bytes
    try:
        return run_as_yori(cmd, **kw)
    except TypeError:
        return run_as_yori(cmd, capture=True, input_bytes=input_bytes) if input_bytes is not None else run_as_yori(cmd, capture=True)


def _unpack_project_archive(tmp_path: str, dest: str, run_as_yori: Callable, opts: CloneOptions | None = None) -> dict:
    o = opts or CloneOptions()
    dl = o.deadline if o.deadline is not None else time.monotonic() + CLONE_DEADLINE_SECS
    err = _validate_tar_archive(tmp_path, max_expanded=o.max_expanded, deadline=dl)
    if err:
        return {"ok": False, "error": err}

    def populate(staging: str, staging_fd: int) -> str | None:
        os.mkdir("project", 0o755, dir_fd=staging_fd)
        if o.pw is not None:
            os.chown("project", o.pw.pw_uid, o.pw.pw_gid, dir_fd=staging_fd, follow_symlinks=False)
        res = _run_bounded(run_as_yori, ["tar", "-xzf", tmp_path, "-C", staging], dl)
        return None if res.returncode == 0 else (_safe_text(res.stderr) or "tar extract failed")

    return _stage_and_publish(dest, o.pw, "copy", populate)


def _dir_size_bytes(root: str, limit: int) -> int | None:
    total = 0
    for base, _, files in os.walk(root):
        for fname in files:
            try:
                total += max(0, os.lstat(os.path.join(base, fname)).st_size)
            except OSError:
                continue
            if total > limit:
                return None
    return total


def _git_tree_bytes(
    repo_dir: str,
    run_as_yori: Callable,
    limit: int,
    deadline: float,
    max_members: int = MAX_ARCHIVE_MEMBERS,
) -> tuple[int | None, str | None]:
    total, members = 0, 0

    def check_line(raw: bytes | str) -> str | None:
        nonlocal total, members
        line = raw.decode("utf-8", errors="replace") if isinstance(raw, bytes) else raw
        if not line:
            return None
        members += 1
        if members > max_members:
            return "git checkout exceeds file count limit"
        meta = line.split("\t", 1)[0].split()
        if len(meta) >= 4 and meta[3].isdigit():
            total += int(meta[3])
            if total > limit:
                return "expanded git checkout exceeds 2 GiB limit"
        return None

    res = _run_bounded(run_as_yori, ["git", "-C", repo_dir, "ls-tree", "-r", "-l", "HEAD"], deadline, on_line=check_line)
    if res.returncode != 0:
        return None, _safe_text(res.stderr) or "failed to measure git checkout size"
    if members == 0 and res.stdout:
        for line in res.stdout.splitlines():
            if err := check_line(line):
                return None, err
    return total, None


def _checkout_git_within_budget(staging: str, run_as_yori: Callable, max_expanded: int, deadline: float) -> str | None:
    git_bytes = _dir_size_bytes(staging, max_expanded)
    if git_bytes is None:
        return "expanded git checkout exceeds 2 GiB limit"
    _, tree_err = _git_tree_bytes(staging, run_as_yori, max_expanded - git_bytes, deadline)
    if tree_err:
        return tree_err
    res = _run_bounded(run_as_yori, ["git", "-c", "core.hooksPath=/dev/null", "-C", staging, "checkout"], deadline)
    if res.returncode != 0:
        return _safe_text(res.stderr) or "git checkout failed"
    return "expanded git checkout exceeds 2 GiB limit" if _dir_size_bytes(staging, max_expanded) is None else None


def _build_branch_updates(refs_stdout: bytes | str | None, heads_stdout: bytes | str | None) -> bytes:
    existing = {r for r in _raw_output(heads_stdout).split(b"\n") if r}
    updates = []
    for rec in _raw_output(refs_stdout).split(b"\n"):
        if b" " not in rec:
            continue
        oid, branch = rec.split(b" ", 1)
        if branch and branch != b"HEAD" and branch not in existing:
            updates.append(b"create refs/heads/" + branch + b"\x00" + oid + b"\x00")
    return b"".join(updates)


def _verify_head_ref_matches(staging: str, run_as_yori: Callable, dl: float, head_ref: str) -> str | None:
    head_oid = _run_bounded(run_as_yori, ["git", "-C", staging, "rev-parse", "--verify", "--quiet", "HEAD^{commit}"], dl)
    ref_oid = _run_bounded(run_as_yori, ["git", "-C", staging, "rev-parse", "--verify", "--quiet", f"{head_ref}^{{commit}}"], dl)
    if head_oid.returncode != 0 or ref_oid.returncode != 0:
        return "cloned branch ref does not match bundled HEAD"
    if _raw_output(head_oid.stdout).strip() != _raw_output(ref_oid.stdout).strip():
        return "cloned branch ref does not match bundled HEAD"
    return None


def _restore_head_ref(staging: str, run_as_yori: Callable, dl: float, head_ref: str | None) -> str | None:
    if head_ref is None:
        return None
    if head_ref == "":
        res = _run_bounded(run_as_yori, ["git", "-c", "core.hooksPath=/dev/null", "-C", staging, "checkout", "--detach", "HEAD"], dl)
        return None if res.returncode == 0 else (_safe_text(res.stderr) or "git detach HEAD failed")
    if not isinstance(head_ref, str) or not head_ref.startswith("refs/heads/"):
        return "invalid cloned HEAD branch ref"
    if err := _verify_head_ref_matches(staging, run_as_yori, dl, head_ref):
        return err
    res = _run_bounded(run_as_yori, ["git", "-C", staging, "symbolic-ref", "HEAD", head_ref], dl)
    return None if res.returncode == 0 else (_safe_text(res.stderr) or "git symbolic-ref HEAD failed")


def _restore_bundle_branches(staging: str, run_as_yori: Callable, dl: float, head_ref: str | None = None) -> str | None:
    refs = _run_bounded(run_as_yori, ["git", "-C", staging, "for-each-ref", "--format=%(objectname) %(refname:lstrip=3)", "refs/remotes/origin"], dl)
    if refs.returncode != 0:
        return _safe_text(refs.stderr) or "git for-each-ref failed"
    heads = _run_bounded(run_as_yori, ["git", "-C", staging, "for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"], dl)
    if heads.returncode != 0:
        return _safe_text(heads.stderr) or "git heads listing failed"
    if payload := _build_branch_updates(refs.stdout, heads.stdout):
        upd = _run_bounded(run_as_yori, ["git", "-C", staging, "update-ref", "--stdin", "-z"], dl, input_bytes=payload)
        if upd.returncode != 0:
            return _safe_text(upd.stderr) or "git branch restore failed"
    rem = _run_bounded(run_as_yori, ["git", "-C", staging, "remote", "remove", "origin"], dl)
    if rem.returncode != 0:
        return _safe_text(rem.stderr) or "git remote remove origin failed"
    return _restore_head_ref(staging, run_as_yori, dl, head_ref)


def _clone_git_bundle(tmp_path: str, dest: str, run_as_yori: Callable, opts: CloneOptions | None = None) -> dict:
    o = opts or CloneOptions()
    dl = o.deadline if o.deadline is not None else time.monotonic() + CLONE_DEADLINE_SECS

    def populate(staging: str, _staging_fd: int) -> str | None:
        res = _run_bounded(run_as_yori, ["git", "-c", "core.hooksPath=/dev/null", "clone", "--no-checkout", tmp_path, staging], dl)
        if res.returncode != 0:
            return _safe_text(res.stderr) or "git clone failed"
        err = _checkout_git_within_budget(staging, run_as_yori, o.max_expanded, dl)
        return err or _restore_bundle_branches(staging, run_as_yori, dl, head_ref=o.head_ref)

    return _stage_and_publish(dest, o.pw, "git", populate)


def handle_clone_project(header: dict, tmp_path: str, runtime) -> dict:
    name, is_git = header.get("project_name", ""), bool(header.get("is_git", True))
    if not _is_valid_project_name(name):
        return {"ok": False, "error": "invalid project name"}
    pw = pwd.getpwnam(runtime.yori_user)
    dest = os.path.join(pw.pw_dir, "projects", name)
    os.chmod(tmp_path, 0o644)
    opts = CloneOptions(pw=pw, deadline=time.monotonic() + CLONE_DEADLINE_SECS, head_ref=header.get("git_head_ref"))
    if not is_git:
        return _unpack_project_archive(tmp_path, dest, runtime.run_as_yori, opts=opts)
    return _clone_git_bundle(tmp_path, dest, runtime.run_as_yori, opts=opts)
