"""VirtioVsock QUIC UDP bridge, host clock sync, and control loop for
Yori's Linux ARM64 sandbox guest init."""

from collections.abc import Callable
from dataclasses import dataclass
import json, math, os, pwd, selectors, socket, stat, struct, tempfile, threading, time

from yori_sandbox_clone import (
    CloneOptions,
    MAX_CLONE_BYTES,
    _dir_size_at,
    _is_valid_project_name,
    _safe_text,
    _unpack_project_archive,
    _validate_tar_archive,
    cleanup_abandoned_project_staging,
    handle_clone_project,
)
from yori_sandbox_git import _clone_git_bundle, _git_tree_bytes

HOST_CID, VSOCK_QUIC_PORT, VSOCK_CTRL_PORT, MAX_DGRAM = 2, 4710, 4711, 65507
MAX_UDP_SOCKETS, UDP_IDLE_SECS, CLONE_STREAM_TIMEOUT_SECS, MAX_CONTROL_LINE_BYTES = 256, 120.0, 30.0, 16_384
CLONE_CACHE_DIR = "/var/tmp/yori-clone"
MIN_VALID_EPOCH = 1_577_836_800.0  # 2020-01-01T00:00:00Z
CLOCK_SYNC_THRESHOLD_SECS = 2.0


@dataclass(frozen=True)
class ControlRuntime:
    shutdown_event: threading.Event
    yori_user: str
    run_as_yori: Callable
    log: Callable[[str], None]
    diagnostics: object | None = None


def read_exact(sock: socket.socket, n: int) -> bytes | None:
    chunks, remaining = [], n
    while remaining > 0:
        data = sock.recv(remaining)
        if not data:
            return None
        chunks.append(data)
        remaining -= len(data)
    return b"".join(chunks)


def close_udp_entry(sel: selectors.BaseSelector, sock: socket.socket) -> None:
    try:
        sel.unregister(sock)
    except (KeyError, ValueError):
        pass
    sock.close()


def prune_idle_udp(sel: selectors.BaseSelector, table: dict[int, tuple[socket.socket, float]], now: float) -> None:
    for port in [p for p, (_, ts) in table.items() if now - ts > UDP_IDLE_SECS]:
        close_udp_entry(sel, table.pop(port)[0])


def get_or_open_udp(
    sel: selectors.BaseSelector,
    table: dict[int, tuple[socket.socket, float]],
    lock: threading.Lock,
    cport: int,
) -> socket.socket | None:
    now = time.monotonic()
    with lock:
        entry = table.get(cport)
        if entry is not None:
            table[cport] = (entry[0], now)
            return entry[0]
        if len(table) >= MAX_UDP_SOCKETS:
            prune_idle_udp(sel, table, now)
        if len(table) >= MAX_UDP_SOCKETS:
            # Evict the least-recently-active mapping under connection churn so
            # bursts of short-lived QUIC clients cannot starve new connections.
            oldest_port = min(table, key=lambda p: table[p][1])
            close_udp_entry(sel, table.pop(oldest_port)[0])
        us = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        us.setblocking(False)
        us.connect(("127.0.0.1", 4710))
        table[cport] = (us, now)
        sel.register(us, selectors.EVENT_READ, cport)
        return us


def read_active_udp_event(
    table: dict[int, tuple[socket.socket, float]],
    lock: threading.Lock,
    us: socket.socket,
    cport: int,
    now: float,
) -> bytes | None:
    with lock:
        cur = table.get(cport)
        if cur is None or cur[0] is not us:
            return None
    try:
        data = us.recv(MAX_DGRAM)
    except OSError:
        return None
    if not data:
        return None
    with lock:
        cur = table.get(cport)
        if cur is None or cur[0] is not us:
            return None
        table[cport] = (us, now)
    return data


def pump_quic_bridge(vs: socket.socket, shutdown_event: threading.Event) -> None:
    sel, udp_by_port, lock, stop_local = selectors.DefaultSelector(), {}, threading.Lock(), threading.Event()

    def udp_reader() -> None:
        while not stop_local.is_set() and not shutdown_event.is_set():
            try:
                events = sel.select(timeout=0.2)
            except OSError:
                continue
            now = time.monotonic()
            for key, _ in events:
                us, cport = key.fileobj, key.data
                data = read_active_udp_event(udp_by_port, lock, us, cport, now)
                if data is None:
                    continue
                try:
                    vs.sendall(struct.pack("!HH", cport, len(data)) + data)
                except OSError:
                    stop_local.set()
                    return
            with lock:
                prune_idle_udp(sel, udp_by_port, now)

    threading.Thread(target=udp_reader, daemon=True).start()
    try:
        while not stop_local.is_set() and not shutdown_event.is_set():
            hdr = read_exact(vs, 4)
            if not hdr:
                break
            cport, plen = struct.unpack("!HH", hdr)
            payload = read_exact(vs, plen) if 0 < plen <= MAX_DGRAM else None
            if payload is None:
                break
            us = get_or_open_udp(sel, udp_by_port, lock, cport)
            if us is not None:
                try:
                    us.send(payload)
                except OSError:
                    pass
    finally:
        stop_local.set()
        vs.close()
        with lock:
            for us, _ in udp_by_port.values():
                close_udp_entry(sel, us)
            udp_by_port.clear()
        sel.close()


def run_vsock_quic_bridge(shutdown_event: threading.Event, log: Callable[[str], None]) -> None:
    while not shutdown_event.is_set():
        try:
            vs = socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM)
            vs.connect((HOST_CID, VSOCK_QUIC_PORT))
            pump_quic_bridge(vs, shutdown_event)
        except OSError as exc:
            log(f"quic vsock retry: {exc}")
            time.sleep(0.5)


def handle_sync_clock(epoch_sec: object, log: Callable[[str], None], now_fn: Callable[[], float] = time.time, set_fn: Callable[[float], None] | None = None) -> bool:
    if isinstance(epoch_sec, bool) or not isinstance(epoch_sec, (int, float)): return False
    target = float(epoch_sec)
    if not math.isfinite(target) or target < MIN_VALID_EPOCH: return False
    drift = target - float(now_fn())
    if abs(drift) < CLOCK_SYNC_THRESHOLD_SECS: return False
    try: (set_fn or (lambda t: time.clock_settime(time.CLOCK_REALTIME, t)))(target)
    except OSError as exc:
        log(f"clock sync failed: {exc}"); return False
    log(f"clock synced (drift {drift:+.1f}s)")
    return True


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
        frame = _encode_control_line({"event": "mem_stats", "total_kib": stats[0], "available_kib": stats[1]})
        with write_lock:
            try: vs.sendall(frame)
            except OSError: return


def _is_clone_cache_file(name: str) -> bool:
    return name.startswith("clone-") and (name.endswith(".bundle") or name.endswith(".tar.gz"))


def _apply_private_owner(target: int | str, mode: int, pw: pwd.struct_passwd | None) -> None:
    if isinstance(target, int):
        os.fchmod(target, mode)
        if pw is not None and os.geteuid() == 0: os.fchown(target, pw.pw_uid, pw.pw_gid)
    else:
        os.chmod(target, mode)
        if pw is not None and os.geteuid() == 0: os.chown(target, pw.pw_uid, pw.pw_gid)


def cleanup_abandoned_clone_cache(cache_dir: str = CLONE_CACHE_DIR, pw: pwd.struct_passwd | None = None) -> None:
    cache_abs = os.path.abspath(cache_dir)
    try:
        fd = os.open(cache_abs, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    except OSError:
        return
    try:
        fd_path = f"/proc/self/fd/{fd}"
        if os.path.exists(fd_path) and os.path.realpath(fd_path) != cache_abs:
            return
        _apply_private_owner(fd, 0o700, pw)
        for entry in os.listdir(fd):
            if not _is_clone_cache_file(entry):
                continue
            try:
                if stat.S_ISREG(os.lstat(entry, dir_fd=fd).st_mode):
                    os.unlink(entry, dir_fd=fd)
            except OSError:
                pass
    finally:
        os.close(fd)


def cleanup_abandoned_clone_artifacts(yori_user: str, log: Callable[[str], None]) -> None:
    try:
        pw = pwd.getpwnam(yori_user)
        cleanup_abandoned_clone_cache(pw=pw)
        cleanup_abandoned_project_staging(os.path.join(pw.pw_dir, "projects"), pw=pw)
    except Exception as exc:
        log(f"clone artifact cleanup skipped: {exc}")


def stream_to_disk(vs: socket.socket, initial: bytes, size: int, is_git: bool, pw: pwd.struct_passwd | None = None) -> tuple[str, bytes]:
    cache_dir = CLONE_CACHE_DIR
    if os.path.islink(cache_dir):
        raise PermissionError("clone cache directory must not be a symlink")
    os.makedirs(cache_dir, mode=0o700, exist_ok=True)
    _apply_private_owner(cache_dir, 0o700, pw)
    fd, tmp_path = tempfile.mkstemp(prefix="clone-", suffix=".bundle" if is_git else ".tar.gz", dir=cache_dir)
    _apply_private_owner(fd, 0o600, pw)
    written = 0
    vs.settimeout(CLONE_STREAM_TIMEOUT_SECS)
    try:
        with os.fdopen(fd, "wb") as f:
            take = min(len(initial), size)
            if take:
                f.write(initial[:take])
                written += take
            leftover = initial[take:]
            while written < size:
                chunk = vs.recv(min(65536, size - written))
                if not chunk:
                    raise OSError("unexpected EOF while streaming clone archive")
                f.write(chunk)
                written += len(chunk)
    except Exception:
        if os.path.exists(tmp_path):
            os.unlink(tmp_path)
        raise
    finally:
        vs.settimeout(None)
    return tmp_path, leftover


def _encode_control_line(payload: dict) -> bytes:
    line = (json.dumps(payload) + "\n").encode("utf-8")
    if len(line) <= MAX_CONTROL_LINE_BYTES:
        return line
    trimmed = dict(payload)
    for key in ("error", "rosetta_warning", "network_warning"):
        if isinstance(trimmed.get(key), str):
            trimmed[key] = _safe_text(trimmed[key], max_bytes=1024)
    line = (json.dumps(trimmed) + "\n").encode("utf-8")
    if len(line) <= MAX_CONTROL_LINE_BYTES:
        return line
    fallback = {"event": payload["event"], "error": "control frame truncated"} if "event" in payload else {"ok": False, "error": "guest reply exceeded control frame limit"}
    return (json.dumps(fallback) + "\n").encode("utf-8")


def _dispatch_control_header(
    vs: socket.socket,
    header: dict,
    buf: bytes,
    runtime: ControlRuntime,
    write_lock: threading.Lock,
) -> tuple[bool, bytes]:
    cmd = header.get("cmd")
    if cmd == "shutdown":
        runtime.shutdown_event.set(); return False, buf
    if cmd == "sync_clock":
        handle_sync_clock(header.get("epoch_sec"), runtime.log); return True, buf
    if cmd != "clone_project": return True, buf
    size = int(header.get("size", 0))
    if size < 0 or size > MAX_CLONE_BYTES:
        with write_lock: vs.sendall(_encode_control_line({"ok": False, "error": "archive exceeds 2 GiB limit"}))
        return False, buf
    pw = pwd.getpwnam(runtime.yori_user) if os.geteuid() == 0 else None
    tmp_path, buf = stream_to_disk(vs, buf, size, bool(header.get("is_git", True)), pw)
    try:
        reply = handle_clone_project(header, tmp_path, runtime, _clone_git_bundle)
    except Exception as exc:
        reply = {"ok": False, "error": _safe_text(f"guest clone failed: {exc}")}
    finally:
        if os.path.exists(tmp_path): os.unlink(tmp_path)
    with write_lock: vs.sendall(_encode_control_line(reply))
    return True, buf


def serve_control_stream(vs: socket.socket, runtime: ControlRuntime, write_lock: threading.Lock) -> None:
    buf = b""
    while not runtime.shutdown_event.is_set():
        chunk = vs.recv(4096)
        if not chunk:
            return
        buf += chunk
        while b"\n" in buf:
            raw_line, buf = buf.split(b"\n", 1)
            try:
                header = json.loads(raw_line.decode("utf-8"))
            except (UnicodeDecodeError, ValueError) as exc:
                runtime.log(f"ignoring malformed control frame: {exc}")
                continue
            keep_going, buf = _dispatch_control_header(vs, header, buf, runtime, write_lock)
            if not keep_going:
                return


def _send_diagnostics_frame(vs: socket.socket, write_lock: threading.Lock, payload: dict) -> None:
    try:
        with write_lock: vs.sendall(_encode_control_line({"event": "diagnostics", **payload}))
    except OSError: pass


def run_vsock_control(pubkey: str, fingerprint: str, runtime: ControlRuntime) -> None:
    while not runtime.shutdown_event.is_set():
        try:
            with socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM) as vs:
                vs.connect((HOST_CID, VSOCK_CTRL_PORT))
                write_lock = threading.Lock()
                stop_conn = threading.Event()
                push_diag = lambda payload: _send_diagnostics_frame(vs, write_lock, payload)
                with write_lock:
                    extra = runtime.diagnostics.attach_sender(push_diag) if runtime.diagnostics is not None else {}
                    ready = {"event": "ready", "pubkey": pubkey, "fingerprint": fingerprint, "guest_protocol": 2, **extra}
                    vs.sendall(_encode_control_line(ready))
                threading.Thread(target=_send_mem_stats_loop, args=(vs, write_lock, stop_conn, runtime), daemon=True).start()
                try:
                    serve_control_stream(vs, runtime, write_lock)
                finally:
                    if runtime.diagnostics is not None:
                        runtime.diagnostics.detach_sender(push_diag)
                    stop_conn.set()
        except OSError as exc:
            runtime.log(f"ctrl vsock retry: {exc}")
            time.sleep(0.5)


def report_bootstrap_error(message: str, log: Callable[[str], None]) -> None:
    log(f"bootstrap error: {message}")
    for _ in range(10):
        try:
            with socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM) as vs:
                vs.connect((HOST_CID, VSOCK_CTRL_PORT))
                vs.sendall(_encode_control_line({"event": "error", "error": _safe_text(message)}))
                return
        except OSError:
            time.sleep(0.3)
