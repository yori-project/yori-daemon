"""Isolated guest project clone staging, archive validation, and publication
for Yori's Linux ARM64 sandbox."""

from collections.abc import Callable
from dataclasses import dataclass
import ctypes, errno, gzip, os, pwd, secrets, stat, tarfile, time, zlib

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


def _escapes_root(path: str) -> bool:
    return path == ".." or path.startswith("../")


def _validate_tar_member(member: tarfile.TarInfo) -> str | None:
    norm = os.path.normpath(member.name)
    if os.path.isabs(member.name) or _escapes_root(norm):
        return f"unsafe path in archive: {member.name}"
    if member.issym() or member.islnk():
        link = member.linkname
        if os.path.isabs(link) or _escapes_root(os.path.normpath(os.path.join(os.path.dirname(norm), link))):
            return f"unsafe link in archive: {member.name}"
    if member.isdev() or member.isfifo():
        return f"unsupported special file in archive: {member.name}"
    return None


class _DeadlineTimeout(Exception): pass
class _InflatedLimitExceeded(Exception): pass


def _deadline_expired(deadline: float | None) -> bool:
    return deadline is not None and time.monotonic() >= deadline


class _BoundedStream:
    def __init__(self, f, limit: int, dl: float | None = None):
        self._f, self._limit, self._dl, self._read = f, limit, dl, 0

    def read(self, n: int = -1) -> bytes:
        if _deadline_expired(self._dl): raise _DeadlineTimeout()
        want = min(65536 if n < 0 or n > 65536 else n, self._limit - self._read + 1)
        chunk = self._f.read(want) if want > 0 else b""
        self._read += len(chunk)
        if self._read > self._limit: raise _InflatedLimitExceeded()
        return chunk


def _scan_tar_stream(tf: tarfile.TarFile, max_expanded: int, max_members: int, deadline: float | None) -> str | None:
    total, count = 0, 0
    for member in tf:
        if _deadline_expired(deadline): return "guest clone timed out"
        count += 1
        if count > max_members: return "archive exceeds file count limit"
        if err := _validate_tar_member(member): return err
        total += max(0, member.size)
        if total > max_expanded: return "expanded archive exceeds 2 GiB limit"
    return None


def _validate_tar_archive(tmp_path: str, max_expanded: int = MAX_CLONE_BYTES, max_members: int = MAX_ARCHIVE_MEMBERS, deadline: float | None = None) -> str | None:
    if _deadline_expired(deadline): return "guest clone timed out"
    max_inflated = max_expanded + max_members * 4096 + 65536
    try:
        with open(tmp_path, "rb") as raw:
            raw_stream = _BoundedStream(raw, 1 << 62, deadline) if deadline is not None else raw
            with gzip.GzipFile(fileobj=raw_stream, mode="rb") as gz, tarfile.open(fileobj=_BoundedStream(gz, max_inflated, deadline), mode="r|") as tf:
                return _scan_tar_stream(tf, max_expanded, max_members, deadline)
    except _DeadlineTimeout: return "guest clone timed out"
    except _InflatedLimitExceeded: return "expanded archive exceeds 2 GiB limit"
    except (tarfile.TarError, OSError, EOFError, zlib.error) as exc: return f"invalid archive: {exc}"


def _verify_home_dev(pw: pwd.struct_passwd | None) -> int | None:
    if pw is None:
        return None
    home_abs = os.path.abspath(pw.pw_dir)
    if os.path.islink(home_abs) or os.path.realpath(home_abs) != home_abs:
        raise PermissionError("sandbox home directory must not be a symlink")
    return os.lstat(home_abs).st_dev


def _open_isolated_parent(parent_abs: str, pw: pwd.struct_passwd | None) -> int:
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


def _verify_parent_unchanged(parent_abs: str, parent_fd: int) -> None:
    fd_path = f"/proc/self/fd/{parent_fd}"
    if os.path.exists(fd_path) and os.path.realpath(fd_path) != parent_abs:
        raise PermissionError("sandbox projects directory moved during clone")
    st_path, st_fd = os.lstat(parent_abs), os.fstat(parent_fd)
    if (st_path.st_dev, st_path.st_ino) != (st_fd.st_dev, st_fd.st_ino):
        raise PermissionError("sandbox projects directory changed during clone")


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


def _is_clone_staging_dir_name(name: str) -> bool:
    if not name.startswith(".yori-clone-"):
        return False
    parts = name[len(".yori-clone-") :].split("-")
    return len(parts) == 2 and parts[0].isdigit() and len(parts[1]) == 12 and all(c in "0123456789abcdef" for c in parts[1])


def cleanup_abandoned_project_staging(projects_dir: str, pw: pwd.struct_passwd | None = None) -> None:
    parent_abs = os.path.abspath(projects_dir)
    if not os.path.exists(parent_abs):
        return
    try:
        parent_fd = _open_isolated_parent(parent_abs, pw)
    except OSError:
        return
    try:
        for entry in os.listdir(parent_fd):
            if not _is_clone_staging_dir_name(entry):
                continue
            try:
                st = os.lstat(entry, dir_fd=parent_fd)
            except OSError:
                continue
            if os.path.stat.S_ISDIR(st.st_mode):
                _rmtree_at(parent_fd, entry)
    finally:
        os.close(parent_fd)


_UNSAFE_LINK = object()


def _read_staged_link(root_fd: int, rel_path: str) -> str | object | None:
    try:
        st = os.lstat(rel_path, dir_fd=root_fd)
    except (FileNotFoundError, NotADirectoryError):
        return None
    except OSError:
        return _UNSAFE_LINK
    if not stat.S_ISLNK(st.st_mode):
        return None
    try:
        target = os.readlink(rel_path, dir_fd=root_fd)
    except OSError:
        return _UNSAFE_LINK
    return _UNSAFE_LINK if os.path.isabs(target) else target


def _staged_symlink_escapes(root_fd: int, rel_dir: str, link: str) -> bool:
    if os.path.isabs(link):
        return True
    cur = list(filter(None, rel_dir.split("/")))
    pending = list(reversed(link.split("/")))
    hops = 0
    while pending:
        part = pending.pop()
        if part in ("", "."):
            continue
        if part == "..":
            if not cur:
                return True
            cur.pop()
            continue
        cur.append(part)
        target = _read_staged_link(root_fd, "/".join(cur))
        if target is None:
            continue
        hops += 1
        if target is _UNSAFE_LINK or hops > 40:
            return True
        cur.pop()
        pending.extend(reversed(str(target).split("/")))
    return False


def _walk_staged_dir(root_fd: int, dir_fd: int, rel_dir: str, deadline: float | None) -> str | None:
    for entry in os.listdir(dir_fd):
        if _deadline_expired(deadline):
            return "guest clone timed out"
        rel = os.path.join(rel_dir, entry)
        st = os.lstat(entry, dir_fd=dir_fd)
        if stat.S_ISLNK(st.st_mode):
            if _staged_symlink_escapes(root_fd, rel_dir, os.readlink(entry, dir_fd=dir_fd)):
                return f"unsafe symlink in cloned project: {_safe_text(rel)}"
        elif stat.S_ISDIR(st.st_mode):
            sub_fd = os.open(entry, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=dir_fd)
            try:
                if err := _walk_staged_dir(root_fd, sub_fd, rel, deadline):
                    return err
            finally:
                os.close(sub_fd)
        elif not stat.S_ISREG(st.st_mode):
            return f"unsupported special file in cloned project: {_safe_text(rel)}"
    return None


def _validate_staged_tree(staging_fd: int, deadline: float | None = None) -> str | None:
    if _deadline_expired(deadline):
        return "guest clone timed out"
    root_fd = os.open("project", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=staging_fd)
    try:
        return _walk_staged_dir(root_fd, root_fd, "", deadline)
    finally:
        os.close(root_fd)


def _prepare_staging_dir(parent_fd: int, staging_name: str, pw: pwd.struct_passwd | None) -> int:
    os.mkdir(staging_name, 0o700, dir_fd=parent_fd)
    staging_fd = os.open(staging_name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=parent_fd)
    if pw is not None:
        os.fchown(staging_fd, pw.pw_uid, pw.pw_gid)
    return staging_fd


def _stage_and_publish(dest: str, pw: pwd.struct_passwd | None, method: str, populate: Callable[[int], str | None], deadline: float | None = None) -> dict:
    parent_abs, leaf = os.path.abspath(os.path.dirname(dest)), os.path.basename(dest)
    try:
        parent_fd = _open_isolated_parent(parent_abs, pw)
    except OSError as exc:
        return {"ok": False, "error": f"clone destination rejected: {exc}"}
    staging_name, staging_fd = f".yori-clone-{os.getpid()}-{secrets.token_hex(6)}", -1
    try:
        try:
            os.lstat(leaf, dir_fd=parent_fd)
            return {"ok": False, "error": f"project folder already exists at {dest}"}
        except FileNotFoundError:
            pass
        staging_fd = _prepare_staging_dir(parent_fd, staging_name, pw)
        if err := populate(staging_fd):
            return {"ok": False, "error": err}
        if err := _validate_staged_tree(staging_fd, deadline):
            return {"ok": False, "error": err}
        _verify_parent_unchanged(parent_abs, parent_fd)
        if _deadline_expired(deadline):
            return {"ok": False, "error": "guest clone timed out"}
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


MAX_ERROR_BYTES = 4096


def _safe_text(val: bytes | str | None, max_bytes: int = MAX_ERROR_BYTES) -> str:
    if not val:
        return ""
    raw = val if isinstance(val, bytes) else val.encode("utf-8", errors="surrogateescape")
    text = raw.decode("utf-8", errors="replace").strip()
    encoded = text.encode("utf-8")
    if len(encoded) <= max_bytes:
        return text
    return encoded[: max(0, max_bytes - 3)].decode("utf-8", errors="ignore").rstrip() + "..."


def _raw_output(val: bytes | str | None) -> bytes:
    if not val:
        return b""
    return val if isinstance(val, bytes) else val.encode("utf-8", errors="surrogateescape")


def _run_bounded(run_as_yori: Callable, cmd: list[str], deadline: float, opts: dict | None = None):
    rem = deadline - time.monotonic()
    if rem <= 0:
        return type("Res", (), {"returncode": 124, "stdout": "", "stderr": "guest clone timed out"})()
    try:
        return run_as_yori(cmd, capture=True, timeout=rem, opts=opts)
    except TypeError:
        return run_as_yori(cmd, capture=True)


def _dir_size_at(parent_fd: int, name: str, limit: int) -> int | None:
    try:
        fd = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=parent_fd)
    except OSError:
        return None
    total = 0
    try:
        for entry in os.listdir(fd):
            try:
                st = os.lstat(entry, dir_fd=fd)
            except OSError:
                continue
            if os.path.stat.S_ISDIR(st.st_mode):
                sub = _dir_size_at(fd, entry, limit - total)
                if sub is None:
                    return None
                total += sub
            else:
                total += max(0, st.st_size)
            if total > limit:
                return None
    finally:
        os.close(fd)
    return total


def _unpack_project_archive(tmp_path: str, dest: str, run_as_yori: Callable, opts: CloneOptions | None = None) -> dict:
    o = opts or CloneOptions()
    dl = o.deadline if o.deadline is not None else time.monotonic() + CLONE_DEADLINE_SECS
    if err := _validate_tar_archive(tmp_path, max_expanded=o.max_expanded, deadline=dl):
        return {"ok": False, "error": err}

    def populate(staging_fd: int) -> str | None:
        os.mkdir("project", 0o755, dir_fd=staging_fd)
        if o.pw is not None:
            os.chown("project", o.pw.pw_uid, o.pw.pw_gid, dir_fd=staging_fd, follow_symlinks=False)
        res = _run_bounded(run_as_yori, ["tar", "-xzf", tmp_path, "-C", "project"], dl, {"cwd_fd": staging_fd})
        return None if res.returncode == 0 else (_safe_text(res.stderr) or "tar extract failed")

    return _stage_and_publish(dest, o.pw, "copy", populate, dl)


def handle_clone_project(header: dict, tmp_path: str, runtime, git_clone: Callable) -> dict:
    name, is_git = header.get("project_name", ""), bool(header.get("is_git", True))
    if not _is_valid_project_name(name):
        return {"ok": False, "error": "invalid project name"}
    pw = pwd.getpwnam(runtime.yori_user)
    dest = os.path.join(pw.pw_dir, "projects", name)
    os.chmod(tmp_path, 0o600)
    if os.geteuid() == 0: os.chown(tmp_path, pw.pw_uid, pw.pw_gid)
    opts = CloneOptions(pw=pw, deadline=time.monotonic() + CLONE_DEADLINE_SECS, head_ref=header.get("git_head_ref"))
    if not is_git:
        return _unpack_project_archive(tmp_path, dest, runtime.run_as_yori, opts=opts)
    return git_clone(tmp_path, dest, runtime.run_as_yori, opts=opts)
