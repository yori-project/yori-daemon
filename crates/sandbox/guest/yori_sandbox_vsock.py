"""VirtioVsock QUIC UDP bridge, host clock sync, and clone responder for
Yori's Linux ARM64 sandbox guest init."""

from dataclasses import dataclass
import ctypes, errno, json, math, os, pwd, selectors, shutil, socket, struct, tarfile, tempfile, threading, time
from collections.abc import Callable

HOST_CID, VSOCK_QUIC_PORT, VSOCK_CTRL_PORT, MAX_DGRAM = 2, 4710, 4711, 65507
MAX_UDP_SOCKETS, UDP_IDLE_SECS, MAX_CLONE_BYTES, MAX_ARCHIVE_MEMBERS = 256, 120.0, 2 * 1024 * 1024 * 1024, 200_000
CLONE_DEADLINE_SECS, CLONE_STREAM_TIMEOUT_SECS = 75.0, 30.0
MIN_VALID_EPOCH = 1_577_836_800.0  # 2020-01-01T00:00:00Z
CLOCK_SYNC_THRESHOLD_SECS = 2.0


@dataclass(frozen=True)
class ControlRuntime:
    shutdown_event: threading.Event
    yori_user: str
    run_as_yori: Callable
    log: Callable[[str], None]

def read_exact(sock: socket.socket, n: int) -> bytes | None:
    chunks, remaining = [], n
    while remaining > 0:
        data = sock.recv(remaining)
        if not data: return None
        chunks.append(data); remaining -= len(data)
    return b"".join(chunks)

def close_udp_entry(sel: selectors.BaseSelector, sock: socket.socket) -> None:
    try: sel.unregister(sock)
    except (KeyError, ValueError): pass
    sock.close()

def prune_idle_udp(sel: selectors.BaseSelector, table: dict[int, tuple[socket.socket, float]], now: float) -> None:
    for port in [p for p, (_, ts) in table.items() if now - ts > UDP_IDLE_SECS]:
        close_udp_entry(sel, table.pop(port)[0])


def get_or_open_udp(sel: selectors.BaseSelector, table: dict[int, tuple[socket.socket, float]], lock: threading.Lock, cport: int) -> socket.socket | None:
    now = time.monotonic()
    with lock:
        entry = table.get(cport)
        if entry is not None: table[cport] = (entry[0], now); return entry[0]
        if len(table) >= MAX_UDP_SOCKETS: prune_idle_udp(sel, table, now)
        if len(table) >= MAX_UDP_SOCKETS: return None
        us = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); us.connect(("127.0.0.1", 4710))
        table[cport] = (us, now); sel.register(us, selectors.EVENT_READ, cport)
        return us

def pump_quic_bridge(vs: socket.socket, shutdown_event: threading.Event) -> None:
    sel, udp_by_port, lock, stop_local = selectors.DefaultSelector(), {}, threading.Lock(), threading.Event()
    def udp_reader() -> None:
        while not stop_local.is_set() and not shutdown_event.is_set():
            try: events = sel.select(timeout=0.2)
            except OSError: continue
            now = time.monotonic()
            for key, _ in events:
                us, cport = key.fileobj, key.data
                try: data = us.recv(MAX_DGRAM)
                except OSError: continue
                if not data: continue
                with lock:
                    if cport in udp_by_port: udp_by_port[cport] = (us, now)
                try: vs.sendall(struct.pack("!HH", cport, len(data)) + data)
                except OSError: stop_local.set(); return
            with lock: prune_idle_udp(sel, udp_by_port, now)
    threading.Thread(target=udp_reader, daemon=True).start()
    try:
        while not stop_local.is_set() and not shutdown_event.is_set():
            hdr = read_exact(vs, 4)
            if not hdr: break
            cport, plen = struct.unpack("!HH", hdr)
            payload = read_exact(vs, plen) if 0 < plen <= MAX_DGRAM else None
            if payload is None: break
            us = get_or_open_udp(sel, udp_by_port, lock, cport)
            if us is not None:
                try: us.send(payload)
                except OSError: pass
    finally:
        stop_local.set(); vs.close()
        with lock:
            for us, _ in udp_by_port.values(): close_udp_entry(sel, us)
            udp_by_port.clear()
        sel.close()


def run_vsock_quic_bridge(shutdown_event: threading.Event, log: Callable[[str], None]) -> None:
    while not shutdown_event.is_set():
        try:
            vs = socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM)
            vs.connect((HOST_CID, VSOCK_QUIC_PORT)); pump_quic_bridge(vs, shutdown_event)
        except OSError as exc: log(f"quic vsock retry: {exc}"); time.sleep(0.5)


def handle_sync_clock(epoch_sec: object, log: Callable[[str], None], now_fn: Callable[[], float] = time.time, set_fn: Callable[[float], None] | None = None) -> bool:
    if isinstance(epoch_sec, bool) or not isinstance(epoch_sec, (int, float)): return False
    target = float(epoch_sec)
    if not math.isfinite(target) or target < MIN_VALID_EPOCH: return False
    drift = target - float(now_fn())
    if abs(drift) < CLOCK_SYNC_THRESHOLD_SECS: return False
    try: (set_fn or (lambda t: time.clock_settime(time.CLOCK_REALTIME, t)))(target)
    except OSError as exc: log(f"clock sync failed: {exc}"); return False
    log(f"clock synced (drift {drift:+.1f}s)")
    return True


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

class _DeadlineTimeout(Exception): pass
class _DeadlineFile:
    def __init__(self, f, dl: float): self._f, self._dl = f, dl
    def read(self, n: int = -1) -> bytes:
        if time.monotonic() >= self._dl: raise _DeadlineTimeout()
        return self._f.read(65536 if n < 0 or n > 65536 else n)

def _scan_tar_stream(tf: tarfile.TarFile, max_expanded: int, max_members: int, deadline: float | None) -> str | None:
    total, count = 0, 0
    for member in tf:
        if deadline is not None and time.monotonic() >= deadline: return "guest clone timed out"
        count += 1
        if count > max_members: return "archive exceeds file count limit"
        if err := _validate_tar_member(member): return err
        total += max(0, member.size)
        if total > max_expanded: return "expanded archive exceeds 2 GiB limit"
    return None

def _validate_tar_archive(tmp_path: str, max_expanded: int = MAX_CLONE_BYTES, max_members: int = MAX_ARCHIVE_MEMBERS, deadline: float | None = None) -> str | None:
    if deadline is not None and time.monotonic() >= deadline: return "guest clone timed out"
    try:
        with open(tmp_path, "rb") as raw:
            stream = _DeadlineFile(raw, deadline) if deadline is not None else raw
            with tarfile.open(fileobj=stream, mode="r|gz") as tf:
                return _scan_tar_stream(tf, max_expanded, max_members, deadline)
    except _DeadlineTimeout: return "guest clone timed out"
    except (tarfile.TarError, OSError) as exc: return f"invalid archive: {exc}"

def _publish_staged_dir(staging: str, dest: str) -> None:
    fn = getattr(ctypes.CDLL(None, use_errno=True), "renameat2", None)
    if fn is not None:
        fn.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
        fn.restype = ctypes.c_int
        if fn(-100, os.fsencode(staging), -100, os.fsencode(dest), 1) != 0:
            err = ctypes.get_errno()
            raise OSError(err, os.strerror(err), staging, None, dest)
        return
    if os.path.lexists(dest): raise FileExistsError(errno.EEXIST, os.strerror(errno.EEXIST), dest)
    os.rename(staging, dest)

def _stage_and_publish(dest: str, pw: pwd.struct_passwd | None, method: str, populate: Callable[[str], str | None]) -> dict:
    parent = os.path.dirname(dest)
    os.makedirs(parent, exist_ok=True)
    staging_root = tempfile.mkdtemp(prefix=".yori-clone-", dir=parent)
    if pw is not None: os.chown(staging_root, pw.pw_uid, pw.pw_gid)
    staging = os.path.join(staging_root, "project")
    try:
        err = populate(staging)
        if err: return {"ok": False, "error": err}
        _publish_staged_dir(staging, dest)
        return {"ok": True, "guest_path": dest, "method": method}
    except FileExistsError: return {"ok": False, "error": f"project folder already exists at {dest}"}
    except OSError as exc: return {"ok": False, "error": f"clone publish failed: {exc}"}
    finally: shutil.rmtree(staging_root, ignore_errors=True)

def _safe_text(val: bytes | str | None) -> str:
    if not val: return ""
    raw = val if isinstance(val, bytes) else val.encode("utf-8", errors="surrogateescape")
    return raw.decode("utf-8", errors="replace").strip()

def _raw_output(val: bytes | str | None) -> bytes:
    if not val: return b""
    return val if isinstance(val, bytes) else val.encode("utf-8", errors="surrogateescape")

def _run_bounded(run_as_yori: Callable, cmd: list[str], deadline: float, on_line: Callable | None = None, input_bytes: bytes | None = None):
    rem = deadline - time.monotonic()
    if rem <= 0: return type("Res", (), {"returncode": 124, "stdout": "", "stderr": "guest clone timed out"})()
    kw = {"capture": True, "timeout": rem}
    if on_line is not None: kw["on_line"] = on_line
    if input_bytes is not None: kw["input_bytes"] = input_bytes
    try: return run_as_yori(cmd, **kw)
    except TypeError:
        return run_as_yori(cmd, capture=True, input_bytes=input_bytes) if input_bytes is not None else run_as_yori(cmd, capture=True)

def _unpack_project_archive(tmp_path: str, dest: str, pw: pwd.struct_passwd | None, run_as_yori: Callable, deadline: float | None = None) -> dict:
    dl = deadline if deadline is not None else time.monotonic() + CLONE_DEADLINE_SECS
    err = _validate_tar_archive(tmp_path, deadline=dl)
    if err: return {"ok": False, "error": err}
    def populate(staging: str) -> str | None:
        os.mkdir(staging, 0o755)
        if pw is not None: os.chown(staging, pw.pw_uid, pw.pw_gid)
        res = _run_bounded(run_as_yori, ["tar", "-xzf", tmp_path, "-C", staging], dl)
        return None if res.returncode == 0 else (_safe_text(res.stderr) or "tar extract failed")
    return _stage_and_publish(dest, pw, "copy", populate)

def _dir_size_bytes(root: str, limit: int) -> int | None:
    total = 0
    for base, _, files in os.walk(root):
        for fname in files:
            try: total += max(0, os.lstat(os.path.join(base, fname)).st_size)
            except OSError: continue
            if total > limit: return None
    return total

def _git_tree_bytes(repo_dir: str, run_as_yori: Callable, limit: int, deadline: float, max_members: int = MAX_ARCHIVE_MEMBERS) -> tuple[int | None, str | None]:
    total, members = 0, 0
    def check_line(raw: bytes | str) -> str | None:
        nonlocal total, members
        line = raw.decode("utf-8", errors="replace") if isinstance(raw, bytes) else raw
        if not line: return None
        members += 1
        if members > max_members: return "git checkout exceeds file count limit"
        meta = line.split("\t", 1)[0].split()
        if len(meta) >= 4 and meta[3].isdigit():
            total += int(meta[3])
            if total > limit: return "expanded git checkout exceeds 2 GiB limit"
        return None
    res = _run_bounded(run_as_yori, ["git", "-C", repo_dir, "ls-tree", "-r", "-l", "HEAD"], deadline, on_line=check_line)
    if res.returncode != 0: return None, _safe_text(res.stderr) or "failed to measure git checkout size"
    if members == 0 and res.stdout:
        for line in res.stdout.splitlines():
            if err := check_line(line): return None, err
    return total, None

def _checkout_git_within_budget(staging: str, run_as_yori: Callable, max_expanded: int, deadline: float) -> str | None:
    git_bytes = _dir_size_bytes(staging, max_expanded)
    if git_bytes is None: return "expanded git checkout exceeds 2 GiB limit"
    _, tree_err = _git_tree_bytes(staging, run_as_yori, max_expanded - git_bytes, deadline)
    if tree_err: return tree_err
    res = _run_bounded(run_as_yori, ["git", "-c", "core.hooksPath=/dev/null", "-C", staging, "checkout"], deadline)
    if res.returncode != 0: return _safe_text(res.stderr) or "git checkout failed"
    return "expanded git checkout exceeds 2 GiB limit" if _dir_size_bytes(staging, max_expanded) is None else None

def _build_branch_updates(refs_stdout: bytes | str | None, heads_stdout: bytes | str | None) -> bytes:
    existing = {r for r in _raw_output(heads_stdout).split(b"\n") if r}
    updates = []
    for rec in _raw_output(refs_stdout).split(b"\n"):
        if b" " not in rec: continue
        oid, branch = rec.split(b" ", 1)
        if branch and branch != b"HEAD" and branch not in existing:
            updates.append(b"create refs/heads/" + branch + b"\x00" + oid + b"\x00")
    return b"".join(updates)

def _restore_head_ref(staging: str, run_as_yori: Callable, dl: float, head_ref: str | None) -> str | None:
    if head_ref is None: return None
    if head_ref == "":
        res = _run_bounded(run_as_yori, ["git", "-c", "core.hooksPath=/dev/null", "-C", staging, "checkout", "--detach", "HEAD"], dl)
        return None if res.returncode == 0 else (_safe_text(res.stderr) or "git detach HEAD failed")
    if isinstance(head_ref, str) and head_ref.startswith("refs/heads/") and _run_bounded(run_as_yori, ["git", "-C", staging, "show-ref", "--verify", "--quiet", head_ref], dl).returncode == 0:
        res = _run_bounded(run_as_yori, ["git", "-C", staging, "symbolic-ref", "HEAD", head_ref], dl)
        return None if res.returncode == 0 else (_safe_text(res.stderr) or "git symbolic-ref HEAD failed")
    return None

def _restore_bundle_branches(staging: str, run_as_yori: Callable, dl: float, head_ref: str | None = None) -> str | None:
    refs = _run_bounded(run_as_yori, ["git", "-C", staging, "for-each-ref", "--format=%(objectname) %(refname:lstrip=3)", "refs/remotes/origin"], dl)
    if refs.returncode != 0: return _safe_text(refs.stderr) or "git for-each-ref failed"
    heads = _run_bounded(run_as_yori, ["git", "-C", staging, "for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"], dl)
    if heads.returncode != 0: return _safe_text(heads.stderr) or "git heads listing failed"
    if payload := _build_branch_updates(refs.stdout, heads.stdout):
        upd = _run_bounded(run_as_yori, ["git", "-C", staging, "update-ref", "--stdin", "-z"], dl, input_bytes=payload)
        if upd.returncode != 0: return _safe_text(upd.stderr) or "git branch restore failed"
    rem = _run_bounded(run_as_yori, ["git", "-C", staging, "remote", "remove", "origin"], dl)
    if rem.returncode != 0: return _safe_text(rem.stderr) or "git remote remove origin failed"
    return _restore_head_ref(staging, run_as_yori, dl, head_ref)

def _clone_git_bundle(tmp_path: str, dest: str, run_as_yori: Callable, pw: pwd.struct_passwd | None = None, max_expanded: int = MAX_CLONE_BYTES, deadline: float | None = None, head_ref: str | None = None) -> dict:
    dl = deadline if deadline is not None else time.monotonic() + CLONE_DEADLINE_SECS
    def populate(staging: str) -> str | None:
        res = _run_bounded(run_as_yori, ["git", "-c", "core.hooksPath=/dev/null", "clone", "--no-checkout", tmp_path, staging], dl)
        if res.returncode != 0: return _safe_text(res.stderr) or "git clone failed"
        err = _checkout_git_within_budget(staging, run_as_yori, max_expanded, dl)
        return err or _restore_bundle_branches(staging, run_as_yori, dl, head_ref=head_ref)
    return _stage_and_publish(dest, pw, "git", populate)

def handle_clone_project(header: dict, tmp_path: str, runtime: ControlRuntime) -> dict:
    name, is_git = header.get("project_name", ""), bool(header.get("is_git", True))
    if not _is_valid_project_name(name): return {"ok": False, "error": "invalid project name"}
    pw = pwd.getpwnam(runtime.yori_user)
    dest = os.path.join(pw.pw_dir, "projects", name)
    if os.path.exists(dest): return {"ok": False, "error": f"project folder already exists at {dest}"}
    os.chmod(tmp_path, 0o644)
    dl = time.monotonic() + CLONE_DEADLINE_SECS
    if not is_git: return _unpack_project_archive(tmp_path, dest, pw, runtime.run_as_yori, deadline=dl)
    return _clone_git_bundle(tmp_path, dest, runtime.run_as_yori, pw=pw, deadline=dl, head_ref=header.get("git_head_ref"))

def stream_to_disk(vs: socket.socket, initial: bytes, size: int, is_git: bool) -> tuple[str, bytes]:
    cache_dir = "/var/tmp/yori-clone"
    os.makedirs(cache_dir, mode=0o755, exist_ok=True)
    fd, tmp_path = tempfile.mkstemp(prefix="clone-", suffix=".bundle" if is_git else ".tar.gz", dir=cache_dir)
    written = 0
    vs.settimeout(CLONE_STREAM_TIMEOUT_SECS)
    try:
        with os.fdopen(fd, "wb") as f:
            take = min(len(initial), size)
            if take: f.write(initial[:take]); written += take
            leftover = initial[take:]
            while written < size:
                chunk = vs.recv(min(65536, size - written))
                if not chunk: raise OSError("unexpected EOF while streaming clone archive")
                f.write(chunk); written += len(chunk)
    except Exception:
        if os.path.exists(tmp_path): os.unlink(tmp_path)
        raise
    finally:
        vs.settimeout(None)
    return tmp_path, leftover


def parse_meminfo_kib(text: str) -> tuple[int, int] | None:
    vals = {p[0]: int(p[1]) for line in text.splitlines() if len(p := line.split()) >= 2 and p[0] in ("MemTotal:", "MemAvailable:") and p[1].isdigit()}
    total, available = vals.get("MemTotal:", 0), vals.get("MemAvailable:")
    return (total, min(available, total)) if total > 0 and available is not None else None

def read_meminfo_kib() -> tuple[int, int] | None:
    try:
        with open("/proc/meminfo", "r", encoding="utf-8") as f: return parse_meminfo_kib(f.read())
    except OSError: return None


def _send_mem_stats_loop(vs: socket.socket, write_lock: threading.Lock, stop_conn: threading.Event, runtime: ControlRuntime) -> None:
    while not stop_conn.wait(10.0) and not runtime.shutdown_event.is_set():
        stats = read_meminfo_kib()
        if stats is None: continue
        frame = (json.dumps({"event": "mem_stats", "total_kib": stats[0], "available_kib": stats[1]}) + "\n").encode()
        with write_lock:
            try: vs.sendall(frame)
            except OSError: return


def _dispatch_control_header(vs: socket.socket, header: dict, buf: bytes, runtime: ControlRuntime, write_lock: threading.Lock) -> tuple[bool, bytes]:
    cmd = header.get("cmd")
    if cmd == "shutdown": runtime.shutdown_event.set(); return False, buf
    if cmd == "sync_clock": handle_sync_clock(header.get("epoch_sec"), runtime.log); return True, buf
    if cmd != "clone_project": return True, buf
    size = int(header.get("size", 0))
    if size < 0 or size > MAX_CLONE_BYTES:
        with write_lock: vs.sendall((json.dumps({"ok": False, "error": "archive exceeds 2 GiB limit"}) + "\n").encode())
        return False, buf
    tmp_path, buf = stream_to_disk(vs, buf, size, bool(header.get("is_git", True)))
    try: reply = handle_clone_project(header, tmp_path, runtime)
    except Exception as exc: reply = {"ok": False, "error": _safe_text(f"guest clone failed: {exc}")}
    finally:
        if os.path.exists(tmp_path): os.unlink(tmp_path)
    with write_lock: vs.sendall((json.dumps(reply) + "\n").encode())
    return True, buf


def serve_control_stream(vs: socket.socket, runtime: ControlRuntime, write_lock: threading.Lock) -> None:
    buf = b""
    while not runtime.shutdown_event.is_set():
        chunk = vs.recv(4096)
        if not chunk: return
        buf += chunk
        while b"\n" in buf:
            raw_line, buf = buf.split(b"\n", 1)
            try: header = json.loads(raw_line.decode("utf-8"))
            except (UnicodeDecodeError, ValueError) as exc:
                runtime.log(f"ignoring malformed control frame: {exc}"); continue
            keep_going, buf = _dispatch_control_header(vs, header, buf, runtime, write_lock)
            if not keep_going: return


def run_vsock_control(pubkey: str, fingerprint: str, runtime: ControlRuntime) -> None:
    while not runtime.shutdown_event.is_set():
        try:
            with socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM) as vs:
                vs.connect((HOST_CID, VSOCK_CTRL_PORT))
                write_lock = threading.Lock()
                stop_conn = threading.Event()
                with write_lock:
                    vs.sendall((json.dumps({"event": "ready", "pubkey": pubkey, "fingerprint": fingerprint, "guest_protocol": 2}) + "\n").encode())
                threading.Thread(target=_send_mem_stats_loop, args=(vs, write_lock, stop_conn, runtime), daemon=True).start()
                try: serve_control_stream(vs, runtime, write_lock)
                finally: stop_conn.set()
        except OSError as exc:
            runtime.log(f"ctrl vsock retry: {exc}"); time.sleep(0.5)

def report_bootstrap_error(message: str, log: Callable[[str], None]) -> None:
    log(f"bootstrap error: {message}")
    for _ in range(10):
        try:
            with socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM) as vs:
                vs.connect((HOST_CID, VSOCK_CTRL_PORT))
                vs.sendall((json.dumps({"event": "error", "error": message}) + "\n").encode())
                return
        except OSError: time.sleep(0.3)
