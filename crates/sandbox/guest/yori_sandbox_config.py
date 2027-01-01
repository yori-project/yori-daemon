"""Merge managed sandbox settings into guest ~/.yori/config.toml safely."""

from __future__ import annotations

import datetime
import json
import os
import secrets
import stat
import tomllib

MAX_GUEST_CONFIG_BYTES = 64 * 1024


def load_seed_config(seed_dir: str) -> tuple[dict, str]:
    """Load required `sandbox-config.json` and `host.pub` from the mounted seed share."""
    cfg_path = os.path.join(seed_dir, "sandbox-config.json")
    try:
        with open(cfg_path, "r", encoding="utf-8") as f:
            loaded = json.load(f)
    except (OSError, json.JSONDecodeError) as exc:
        raise RuntimeError(f"failed to read required {cfg_path}: {exc}") from exc
    if not isinstance(loaded, dict):
        raise RuntimeError(f"invalid {cfg_path}: expected JSON object")
    cfg = {"name": "Mac Sandbox", "host_name": "mac", "network": "internet", "rosetta": True, "mounts": []}
    cfg.update(loaded)
    host_pub_path = os.path.join(seed_dir, "host.pub")
    try:
        with open(host_pub_path, "r", encoding="utf-8") as f:
            host_pub = f.read().strip()
    except OSError as exc:
        raise RuntimeError(f"failed to read required {host_pub_path}: {exc}") from exc
    if not host_pub:
        raise RuntimeError(f"missing host public key in {host_pub_path}")
    return cfg, host_pub


def _open_regular_config_fd(path: str, target: str) -> int:
    flags = os.O_RDONLY | getattr(os, "O_NONBLOCK", 0)
    try:
        fd = os.open(target, flags)
    except OSError as exc:
        raise RuntimeError(f"cannot read existing guest config {path}: {exc}") from exc
    st = os.fstat(fd)
    if not stat.S_ISREG(st.st_mode):
        os.close(fd)
        raise RuntimeError(f"existing guest config {path} is not a regular file")
    if st.st_size > MAX_GUEST_CONFIG_BYTES:
        os.close(fd)
        raise RuntimeError(f"existing guest config {path} exceeds {MAX_GUEST_CONFIG_BYTES} bytes")
    return fd


def _read_existing_config(path: str) -> tuple[dict, str]:
    if not os.path.lexists(path):
        return {}, path
    target = os.path.realpath(path) if os.path.islink(path) else path
    fd = _open_regular_config_fd(path, target)
    try:
        raw = os.read(fd, MAX_GUEST_CONFIG_BYTES + 1)
        if len(raw) > MAX_GUEST_CONFIG_BYTES:
            raise RuntimeError(f"existing guest config {path} exceeds {MAX_GUEST_CONFIG_BYTES} bytes")
        parsed = tomllib.loads(raw.decode("utf-8"))
        if not isinstance(parsed, dict):
            raise RuntimeError(f"existing guest config {path} is not a TOML table")
        return parsed, target
    except RuntimeError:
        raise
    except Exception as exc:
        raise RuntimeError(f"existing guest config {path} could not be parsed: {exc}") from exc
    finally:
        os.close(fd)


def _format_key(key: str) -> str:
    if key and all((c.isascii() and c.isalnum()) or c in "-_" for c in key):
        return key
    return json.dumps(key, ensure_ascii=False)


def _format_scalar(val: object) -> str | None:
    if isinstance(val, bool):
        return "true" if val else "false"
    if isinstance(val, int):
        return str(val)
    if isinstance(val, float):
        return repr(val)
    if isinstance(val, str):
        return json.dumps(val, ensure_ascii=False)
    if isinstance(val, (datetime.datetime, datetime.date, datetime.time)):
        return val.isoformat()
    return None


def _format_value(val: object, compact: bool = False) -> str:
    scalar = _format_scalar(val)
    if scalar is not None:
        return scalar
    sep = "," if compact else ", "
    eq = "=" if compact else " = "
    if isinstance(val, list):
        return "[" + sep.join(_format_value(item, compact) for item in val) + "]"
    if isinstance(val, dict):
        inner = sep.join(f"{_format_key(k)}{eq}{_format_value(v, compact)}" for k, v in val.items())
        return ("{" + inner + "}") if compact else ("{ " + inner + " }")
    raise TypeError(f"unsupported TOML value type: {type(val).__name__}")


def _append_header(lines: list[str], header: str, compact: bool = False) -> None:
    if not compact and lines and lines[-1] != "":
        lines.append("")
    lines.append(header)


def _emit_table_arrays(lines: list[str], prefix: list[str], arrays: list[tuple[str, list]], compact: bool = False) -> None:
    for k, items in arrays:
        child_prefix = [*prefix, k]
        header = ".".join(_format_key(p) for p in child_prefix)
        for item in items:
            _append_header(lines, f"[[{header}]]", compact)
            _emit_table(lines, child_prefix, item, emit_header=False, compact=compact)


def _emit_table(lines: list[str], prefix: list[str], table: dict, emit_header: bool = True, compact: bool = False) -> None:
    scalars = [(k, v) for k, v in table.items() if not isinstance(v, dict) and not _is_table_array(v)]
    subtables = [(k, v) for k, v in table.items() if isinstance(v, dict)]
    arrays = [(k, v) for k, v in table.items() if _is_table_array(v)]
    if prefix and emit_header:
        _append_header(lines, "[" + ".".join(_format_key(p) for p in prefix) + "]", compact)
    eq = "=" if compact else " = "
    for k, v in scalars:
        lines.append(f"{_format_key(k)}{eq}{_format_value(v, compact)}")
    for k, v in subtables:
        _emit_table(lines, [*prefix, k], v, compact=compact)
    _emit_table_arrays(lines, prefix, arrays, compact)


def _is_table_array(val: object) -> bool:
    return isinstance(val, list) and len(val) > 0 and all(isinstance(item, dict) for item in val)


def _render_table(merged: dict, compact: bool) -> str:
    lines: list[str] = []
    _emit_table(lines, [], merged, compact=compact)
    return "\n".join(lines).rstrip() + "\n"


def _merge_dict(name: str, data: dict) -> str:
    merged = dict(data)
    merged["name"] = str(name)
    net = dict(merged["network"]) if isinstance(merged.get("network"), dict) else {}
    net["listen"] = ["127.0.0.1"]
    net["port"] = 4710
    net["announce"] = False
    net["lan"] = False
    net["relay"] = "off"
    merged["network"] = net
    rendered = _render_table(merged, compact=False)
    if len(rendered.encode("utf-8")) > MAX_GUEST_CONFIG_BYTES:
        rendered = _render_table(merged, compact=True)
    if len(rendered.encode("utf-8")) > MAX_GUEST_CONFIG_BYTES:
        raise RuntimeError(
            f"merged guest config.toml exceeds {MAX_GUEST_CONFIG_BYTES} bytes; preserving existing config"
        )
    tomllib.loads(rendered)
    return rendered


def render_guest_config(name: str, existing_text: str | None = None) -> str:
    data: dict = {}
    if existing_text is not None:
        try:
            parsed = tomllib.loads(existing_text)
            if isinstance(parsed, dict):
                data = parsed
        except Exception:
            data = {}
    return _merge_dict(name, data)


def _create_exclusive_temp(target: str) -> tuple[str, int]:
    parent = os.path.dirname(target) or "."
    base = os.path.basename(target)
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0)
    for _ in range(64):
        candidate = os.path.join(parent, f".{base}.yori-tmp.{os.getpid()}.{secrets.token_hex(6)}")
        try:
            return candidate, os.open(candidate, flags, 0o600)
        except FileExistsError:
            continue
    raise RuntimeError(f"could not allocate exclusive temp file for {target}")


def write_guest_config(cfg_file: str, name: str, uid: int, gid: int) -> None:
    existing, target = _read_existing_config(cfg_file)
    rendered = _merge_dict(name, existing)
    tmp, fd = _create_exclusive_temp(target)
    replaced = False
    try:
        os.fchmod(fd, 0o600)
        os.fchown(fd, uid, gid)
        with os.fdopen(fd, "wb") as f:
            fd = -1
            f.write(rendered.encode("utf-8"))
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, target)
        replaced = True
    finally:
        if fd >= 0:
            os.close(fd)
        if not replaced:
            try:
                os.unlink(tmp)
            except OSError:
                pass
