"""Unit tests for sandbox guest init binary staging and clock sync."""

import importlib.machinery, importlib.util, io, os, sys, tarfile, tempfile, unittest

GUEST_DIR = os.path.dirname(os.path.abspath(__file__))
if GUEST_DIR not in sys.path:
    sys.path.insert(0, GUEST_DIR)

import yori_sandbox_vsock as vsock


def load_init_module():
    path = os.path.join(GUEST_DIR, "yori-sandbox-init")
    loader = importlib.machinery.SourceFileLoader("yori_sandbox_init", path)
    spec = importlib.util.spec_from_loader(loader.name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


init_mod = load_init_module()


class InstallYoriBinaryTests(unittest.TestCase):
    def test_migrates_legacy_root_binary_to_user_local_bin_and_symlinks(self):
        with tempfile.TemporaryDirectory() as tmp:
            seed = os.path.join(tmp, "seed")
            home = os.path.join(tmp, "home")
            legacy = os.path.join(tmp, "usr", "local", "bin", "yori")
            os.makedirs(seed)
            os.makedirs(home)
            os.makedirs(os.path.dirname(legacy))
            with open(legacy, "wb") as f:
                f.write(b"v0.2.4-binary")

            target = init_mod.install_yori_binary(seed, home, legacy)
            self.assertEqual(target, os.path.join(home, ".local", "bin", "yori"))
            self.assertTrue(os.path.isfile(target))
            with open(target, "rb") as f:
                self.assertEqual(f.read(), b"v0.2.4-binary")
            self.assertTrue(os.path.islink(legacy))
            self.assertEqual(os.readlink(legacy), target)

    def test_preserves_updated_binary_across_reboots_when_no_seed_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            seed = os.path.join(tmp, "seed")
            home = os.path.join(tmp, "home")
            legacy = os.path.join(tmp, "usr", "local", "bin", "yori")
            target = os.path.join(home, ".local", "bin", "yori")
            os.makedirs(seed)
            os.makedirs(os.path.dirname(target))
            os.makedirs(os.path.dirname(legacy))
            with open(target, "wb") as f:
                f.write(b"v0.2.6-updated")
            with open(legacy, "wb") as f:
                f.write(b"v0.2.4-old")

            init_mod.install_yori_binary(seed, home, legacy)
            with open(target, "rb") as f:
                self.assertEqual(f.read(), b"v0.2.6-updated")
            self.assertTrue(os.path.islink(legacy))
            self.assertEqual(os.readlink(legacy), target)

    def test_staged_seed_binary_overrides_existing_target(self):
        with tempfile.TemporaryDirectory() as tmp:
            seed = os.path.join(tmp, "seed")
            home = os.path.join(tmp, "home")
            legacy = os.path.join(tmp, "usr", "local", "bin", "yori")
            target = os.path.join(home, ".local", "bin", "yori")
            os.makedirs(seed)
            os.makedirs(os.path.dirname(target))
            with open(target, "wb") as f:
                f.write(b"v0.2.4-old")
            with open(os.path.join(seed, "yori-linux-aarch64"), "wb") as f:
                f.write(b"v0.2.7-staged")

            init_mod.install_yori_binary(seed, home, legacy)
            with open(target, "rb") as f:
                self.assertEqual(f.read(), b"v0.2.7-staged")
            self.assertEqual(os.readlink(legacy), target)


class SyncClockTests(unittest.TestCase):
    def test_steps_clock_when_drifted_beyond_threshold(self):
        applied = []
        logs = []
        ok = vsock.handle_sync_clock(
            1_798_665_304.5,
            logs.append,
            now_fn=lambda: 1_798_596_694.0,
            set_fn=applied.append,
        )
        self.assertTrue(ok)
        self.assertEqual(applied, [1_798_665_304.5])
        self.assertTrue(any("clock synced" in line for line in logs))

    def test_ignores_small_drift_and_invalid_values(self):
        applied = []
        self.assertFalse(vsock.handle_sync_clock(1_798_665_301.0, lambda _: None, now_fn=lambda: 1_798_665_300.0, set_fn=applied.append))
        self.assertFalse(vsock.handle_sync_clock(0, lambda _: None, now_fn=lambda: 1_798_665_300.0, set_fn=applied.append))
        self.assertFalse(vsock.handle_sync_clock(True, lambda _: None, now_fn=lambda: 1_798_665_300.0, set_fn=applied.append))
        self.assertFalse(vsock.handle_sync_clock(float("nan"), lambda _: None, now_fn=lambda: 1_798_665_300.0, set_fn=applied.append))
        self.assertEqual(applied, [])


class TarValidationTests(unittest.TestCase):
    def _write_tar(self, tmp, name, entries):
        path = os.path.join(tmp, name)
        with tarfile.open(path, "w:gz") as tf:
            for info, data in entries:
                tf.addfile(info, io.BytesIO(data) if data is not None else None)
        return path

    def test_accepts_safe_archive_and_rejects_traversal_symlinks_and_oversize(self):
        with tempfile.TemporaryDirectory() as tmp:
            ok_file = tarfile.TarInfo("src/main.rs")
            ok_file.size = 5
            safe = self._write_tar(tmp, "safe.tar.gz", [(ok_file, b"hello")])
            self.assertIsNone(vsock._validate_tar_archive(safe, max_expanded=1024))

            # Exceeds expanded byte budget
            err = vsock._validate_tar_archive(safe, max_expanded=4)
            self.assertIsNotNone(err)
            self.assertIn("limit", err)

            # Path traversal
            trav = tarfile.TarInfo("../escape.txt")
            trav.size = 1
            trav_path = self._write_tar(tmp, "trav.tar.gz", [(trav, b"x")])
            self.assertIsNotNone(vsock._validate_tar_archive(trav_path))

            # Absolute path
            abs_entry = tarfile.TarInfo("/etc/passwd")
            abs_entry.size = 1
            abs_path = self._write_tar(tmp, "abs.tar.gz", [(abs_entry, b"x")])
            self.assertIsNotNone(vsock._validate_tar_archive(abs_path))

            # Escaping symlink
            sym = tarfile.TarInfo("sub/link")
            sym.type = tarfile.SYMTYPE
            sym.linkname = "../../etc/passwd"
            sym_path = self._write_tar(tmp, "sym.tar.gz", [(sym, None)])
            self.assertIsNotNone(vsock._validate_tar_archive(sym_path))

    def test_validates_large_compressible_member_fast_and_rejects_inflated_or_truncated_gzip(self):
        import gzip, time

        with tempfile.TemporaryDirectory() as tmp:
            # 64 MiB zero-filled member must validate quickly without O(N^2) buffer copying.
            big_path = os.path.join(tmp, "zeros.tar.gz")
            with tarfile.open(big_path, "w:gz") as tf:
                info = tarfile.TarInfo("zeros.bin")
                info.size = 64 * 1024 * 1024
                tf.addfile(info, io.BytesIO(b"\0" * info.size))
                tail = tarfile.TarInfo("tail.txt")
                tail.size = 5
                tf.addfile(tail, io.BytesIO(b"hello"))
            t0 = time.monotonic()
            self.assertIsNone(vsock._validate_tar_archive(big_path, max_expanded=128 * 1024 * 1024, deadline=t0 + 10.0))
            self.assertLess(time.monotonic() - t0, 3.0)

            # Truncated gzip must return an invalid archive error cleanly (catching EOFError/zlib.error).
            trunc_path = os.path.join(tmp, "trunc.tar.gz")
            with open(big_path, "rb") as f:
                raw = f.read()
            with open(trunc_path, "wb") as f:
                f.write(raw[: max(10, len(raw) // 2)])
            err = vsock._validate_tar_archive(trunc_path, max_expanded=128 * 1024 * 1024)
            self.assertIsNotNone(err)
            self.assertIn("invalid archive", err)

            # Huge inflated PAX header must hit the bounded gzip inflation cap before reading unbounded bytes.
            bomb_path = os.path.join(tmp, "pax-bomb.tar.gz")
            with gzip.open(bomb_path, "wb") as gz:
                pax_payload = b"200000 comment=" + b"A" * 199984 + b"\n"
                pax_hdr = tarfile.TarInfo("PaxHeader/x")
                pax_hdr.type = tarfile.XHDTYPE
                pax_hdr.size = len(pax_payload)
                gz.write(pax_hdr.tobuf())
                gz.write(pax_payload + b"\0" * ((512 - len(pax_payload) % 512) % 512))
                gz.write(b"\0" * 1024)
            err = vsock._validate_tar_archive(bomb_path, max_expanded=1024, max_members=10)
            self.assertEqual(err, "expanded archive exceeds 2 GiB limit")


class MemInfoTests(unittest.TestCase):
    def test_parses_total_and_available_kib_and_handles_missing_fields(self):
        sample = "MemTotal:       8388608 kB\nMemFree:        1024000 kB\nMemAvailable:   6291456 kB\n"
        self.assertEqual(vsock.parse_meminfo_kib(sample), (8388608, 6291456))
        self.assertIsNone(vsock.parse_meminfo_kib("MemTotal: 0 kB\nMemAvailable: 0 kB\n"))


def _run_local_cmd(cmd, capture=True, timeout=None, opts=None):
    import subprocess
    o = opts or {}
    cwd_fd, fsize_limit, on_line, input_bytes = o.get("cwd_fd"), o.get("fsize_limit"), o.get("on_line"), o.get("input_bytes")
    spawn_args = init_mod._wrap_child_exec(cmd, cwd_fd, fsize_limit)
    pass_fds = (cwd_fd,) if cwd_fd is not None else ()
    if on_line is not None:
        proc = subprocess.Popen(
            spawn_args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True, pass_fds=pass_fds,
        )
        return init_mod._communicate_streamed(proc, cmd, timeout, on_line, sep=o.get("sep", b"\n"))
    res = subprocess.run(
        spawn_args, check=False, input=input_bytes, capture_output=capture, text=False, timeout=timeout, pass_fds=pass_fds,
    )
    return subprocess.CompletedProcess(
        cmd, res.returncode, init_mod._decode_os_output(res.stdout), init_mod._decode_os_output(res.stderr)
    )


class GitBundleCloneLimitTests(unittest.TestCase):
    def test_rejects_oversized_git_bundle_and_cleans_up_staging(self):
        import subprocess

        run_local = _run_local_cmd

        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "src")
            os.makedirs(src)
            run_local(["git", "-C", src, "init", "-q"])
            run_local(["git", "-C", src, "config", "user.email", "test@example.com"])
            run_local(["git", "-C", src, "config", "user.name", "Test"])
            with open(os.path.join(src, "big.bin"), "wb") as f:
                f.write(b"A" * 65536)
            run_local(["git", "-C", src, "add", "big.bin"])
            run_local(["git", "-C", src, "commit", "-q", "-m", "init"])
            bundle = os.path.join(tmp, "src.bundle")
            run_local(["git", "-C", src, "bundle", "create", bundle, "--all"])

            dest_fail = os.path.join(tmp, "dest-fail")
            res = vsock._clone_git_bundle(bundle, dest_fail, run_local, opts=vsock.CloneOptions(max_expanded=10_000))
            self.assertFalse(res["ok"])
            self.assertIn("limit", res["error"])
            self.assertFalse(os.path.exists(dest_fail))
            self.assertEqual([n for n in os.listdir(tmp) if "dest-fail" in n], [])

            # Pre-existing sibling with predictable name must never be touched.
            untouched = os.path.join(tmp, f"dest-ok.yori-clone-{os.getpid()}")
            os.makedirs(untouched)
            with open(os.path.join(untouched, "keep.txt"), "w", encoding="utf-8") as f:
                f.write("keep")

            dest_ok = os.path.join(tmp, "dest-ok")
            res_ok = vsock._clone_git_bundle(bundle, dest_ok, run_local, opts=vsock.CloneOptions(max_expanded=1_000_000))
            self.assertTrue(res_ok["ok"], res_ok)
            self.assertTrue(os.path.isfile(os.path.join(dest_ok, "big.bin")))
            self.assertTrue(os.path.isfile(os.path.join(untouched, "keep.txt")))

            # Failing `git ls-tree` must abort before checkout instead of treating size as 0.
            def failing_ls_tree(cmd, capture=True, timeout=None, opts=None):
                if "ls-tree" in cmd:
                    return subprocess.CompletedProcess(cmd, 128, "", "fatal: corrupt object")
                return run_local(cmd, capture=capture, timeout=timeout, opts=opts)

            dest_err = os.path.join(tmp, "dest-err")
            res_err = vsock._clone_git_bundle(bundle, dest_err, failing_ls_tree, opts=vsock.CloneOptions(max_expanded=1_000_000))
            self.assertFalse(res_err["ok"])
            self.assertIn("corrupt object", res_err["error"])
            self.assertFalse(os.path.exists(dest_err))


class GuestConfigRenderTests(unittest.TestCase):
    def test_non_bmp_emoji_name_renders_valid_toml(self):
        import tomllib

        for name in ["Dev 🚀", 'Mac "Sandbox" \\ Test', "日本語サンドボックス 🦊"]:
            rendered = init_mod.render_guest_config(name)
            parsed = tomllib.loads(rendered)
            self.assertEqual(parsed["name"], name)
            self.assertEqual(parsed["network"]["listen"], ["127.0.0.1"])
            self.assertEqual(parsed["network"]["relay"], "off")


class ManagedHostKeyRotationTests(unittest.TestCase):
    def test_rotation_revokes_previous_managed_host_key_and_keeps_unrelated_devices(self):
        import json, subprocess

        devices = [
            {"name": "mac", "fingerprint": "1111222233334444", "key": "yori-key-old"},
            {"name": "laptop", "fingerprint": "aaaabbbbccccdddd", "key": "yori-key-other"},
        ]
        calls = []

        def fake_run(cmd, capture=True):
            calls.append(cmd)
            if cmd[1:3] == ["trust", "add"]:
                key = cmd[cmd.index("--device") + 1]
                if not any(d["key"] == key for d in devices):
                    devices.append({"name": "mac", "fingerprint": f"{len(devices):016x}", "key": key})
                return subprocess.CompletedProcess(cmd, 0, "", "")
            if cmd[1:3] == ["trust", "ls"]:
                return subprocess.CompletedProcess(cmd, 0, json.dumps({"devices": devices}), "")
            if cmd[1:3] == ["trust", "rm"]:
                fp = cmd[-1]
                devices[:] = [d for d in devices if d["fingerprint"] != fp]
                return subprocess.CompletedProcess(cmd, 0, "", "")
            raise AssertionError(f"unexpected cmd: {cmd}")

        with tempfile.TemporaryDirectory() as tmp:
            init_mod.reconcile_managed_host_key(tmp, "yori-key-old", "mac", "yori", fake_run)
            self.assertEqual([d["key"] for d in devices], ["yori-key-old", "yori-key-other"])

            init_mod.reconcile_managed_host_key(tmp, "yori-key-new", "mac", "yori", fake_run)
            self.assertEqual([d["key"] for d in devices], ["yori-key-other", "yori-key-new"])
            self.assertTrue(any(c == ["yori", "trust", "rm", "--yes", "1111222233334444"] for c in calls))
            with open(os.path.join(tmp, "sandbox-managed-host.pub"), "r", encoding="utf-8") as f:
                self.assertEqual(f.read().strip(), "yori-key-new")

            # Unrelated failure containing "already" must abort before revoking previous key.
            def unrelated_already_run(cmd, capture=True):
                if cmd[1:3] == ["trust", "add"]:
                    return subprocess.CompletedProcess(cmd, 1, "", "device name already reserved")
                return fake_run(cmd, capture=capture)

            with self.assertRaises(RuntimeError):
                init_mod.reconcile_managed_host_key(tmp, "yori-key-third", "mac", "yori", unrelated_already_run)
            self.assertEqual([d["key"] for d in devices], ["yori-key-other", "yori-key-new"])
            with open(os.path.join(tmp, "sandbox-managed-host.pub"), "r", encoding="utf-8") as f:
                self.assertEqual(f.read().strip().splitlines(), ["yori-key-new", "yori-key-third"])

            # Interrupted double rotation: crash after trust add of key-interm, then rotate to key-final.
            def crash_before_rm(cmd, capture=True):
                if cmd[1:3] == ["trust", "rm"]:
                    raise RuntimeError("simulated power loss")
                return fake_run(cmd, capture=capture)

            with self.assertRaises(RuntimeError):
                init_mod.reconcile_managed_host_key(tmp, "yori-key-interm", "mac", "yori", crash_before_rm)
            # Both yori-key-new and yori-key-interm are now in devices; rotating to yori-key-final revokes both.
            init_mod.reconcile_managed_host_key(tmp, "yori-key-final", "mac", "yori", fake_run)
            self.assertEqual([d["key"] for d in devices], ["yori-key-other", "yori-key-final"])
            with open(os.path.join(tmp, "sandbox-managed-host.pub"), "r", encoding="utf-8") as f:
                self.assertEqual(f.read().strip().splitlines(), ["yori-key-final"])

            # Upgrading a v0.2.x disk with no marker file retires prior seed keys passed via retired_keys.
            v02_home = os.path.join(tmp, "v02-home")
            os.makedirs(v02_home)
            devices[:] = [
                {"name": "mac", "fingerprint": "1111222233334444", "key": "yori-key-v02"},
                {"name": "laptop", "fingerprint": "aaaabbbbccccdddd", "key": "yori-key-other"},
            ]
            init_mod.reconcile_managed_host_key(
                v02_home, "yori-key-v03", "mac", "yori", fake_run, retired_keys=["yori-key-v02"]
            )
            self.assertEqual([d["key"] for d in devices], ["yori-key-other", "yori-key-v03"])


class StagedArchiveCloneTests(unittest.TestCase):
    def test_unpack_stages_privately_and_never_replaces_existing_destination(self):
        run_local = _run_local_cmd

        with tempfile.TemporaryDirectory() as tmp:
            archive = os.path.join(tmp, "proj.tar.gz")
            with tarfile.open(archive, "w:gz") as tf:
                info = tarfile.TarInfo("hello.txt")
                info.size = 5
                tf.addfile(info, io.BytesIO(b"hello"))

            projects = os.path.join(tmp, "projects")
            os.makedirs(projects)
            existing = os.path.join(projects, "existing")
            os.mkdir(existing)  # Even an empty directory must never be replaced or deleted!
            res = vsock._unpack_project_archive(archive, existing, run_local)
            self.assertFalse(res["ok"])
            self.assertTrue(os.path.isdir(existing))
            self.assertEqual(os.listdir(projects), ["existing"])

            fresh = os.path.join(projects, "fresh")
            ok_res = vsock._unpack_project_archive(archive, fresh, run_local)
            self.assertTrue(ok_res["ok"])
            with open(os.path.join(fresh, "hello.txt"), "r", encoding="utf-8") as f:
                self.assertEqual(f.read(), "hello")
            self.assertEqual(sorted(os.listdir(projects)), ["existing", "fresh"])

            expired = os.path.join(projects, "expired")
            timeout_res = vsock._unpack_project_archive(archive, expired, run_local, opts=vsock.CloneOptions(deadline=0.0))
            self.assertFalse(timeout_res["ok"])
            self.assertIn("timed out", timeout_res["error"])
            self.assertFalse(os.path.exists(expired))

    def test_host_label_and_project_name_normalization(self):
        self.assertEqual(init_mod.normalize_host_label("🚀 Mac"), "Mac")
        self.assertEqual(init_mod.normalize_host_label("---"), "mac")
        self.assertEqual(init_mod.normalize_host_label("-"), "mac")
        self.assertEqual(init_mod.normalize_host_label("Alice-Mac_01"), "Alice-Mac_01")
        self.assertTrue(vsock._is_valid_project_name("release..candidate"))
        self.assertFalse(vsock._is_valid_project_name(".."))
        self.assertFalse(vsock._is_valid_project_name(".hidden"))
        self.assertFalse(vsock._is_valid_project_name("a/b"))

    def test_bootstrap_yori_daemon_reads_retired_keys_and_returns_identity(self):
        import json
        import types
        from unittest import mock

        with tempfile.TemporaryDirectory() as tmp:
            seed_dir = os.path.join(tmp, "seed")
            yori_home = os.path.join(tmp, "home", ".yori")
            os.makedirs(seed_dir)
            with open(os.path.join(seed_dir, "retired-hosts.pub"), "w", encoding="utf-8") as f:
                f.write("yori-key-old\n")
            fake_bin = os.path.join(tmp, "yori")
            with open(fake_bin, "w", encoding="utf-8") as f:
                f.write("#!/bin/sh\n")
            os.chmod(fake_bin, 0o755)
            devices = [{"name": "mac", "fingerprint": "1111222233334444", "key": "yori-key-old"}]

            def fake_run(cmd, capture=True):
                if cmd[1:] == ["ls"]:
                    return types.SimpleNamespace(returncode=0, stdout="", stderr="")
                if cmd[1:3] == ["trust", "add"]:
                    devices.append({"name": cmd[6], "fingerprint": "5555666677778888", "key": cmd[4]})
                    return types.SimpleNamespace(returncode=0, stdout="", stderr="")
                if cmd[1:4] == ["trust", "ls", "--json"]:
                    return types.SimpleNamespace(returncode=0, stdout=json.dumps({"devices": devices}), stderr="")
                if cmd[1:4] == ["trust", "rm", "--yes"]:
                    devices[:] = [d for d in devices if d["fingerprint"] != cmd[4]]
                    return types.SimpleNamespace(returncode=0, stdout="", stderr="")
                if cmd[1:] == ["key", "--json"]:
                    out = json.dumps({"key": "yori-guest-pub", "fingerprint": "aabbccdd11223344"})
                    return types.SimpleNamespace(returncode=0, stdout=out, stderr="")
                raise AssertionError(f"unexpected cmd: {cmd}")

            fake_pw = types.SimpleNamespace(pw_dir=os.path.join(tmp, "home"), pw_uid=1000, pw_gid=1000)
            with (
                mock.patch.object(init_mod, "SEED_DIR", seed_dir),
                mock.patch.object(init_mod, "YORI_HOME", yori_home),
                mock.patch.object(init_mod, "run_as_yori", side_effect=fake_run),
                mock.patch.object(init_mod.pwd, "getpwnam", return_value=fake_pw),
                mock.patch.object(init_mod.os, "chown"),
            ):
                pub, fp = init_mod.bootstrap_yori_daemon({"name": "Mac Sandbox", "host_name": "Mac"}, "yori-key-new", fake_bin)
            self.assertEqual((pub, fp), ("yori-guest-pub", "aabbccdd11223344"))
            self.assertEqual([d["key"] for d in devices], ["yori-key-new"])

    def test_reconcile_managed_host_key_rotates_at_trust_capacity_limit(self):
        import json, types

        with tempfile.TemporaryDirectory() as tmp:
            yori_home = os.path.join(tmp, "yori")
            os.makedirs(yori_home, exist_ok=True)
            marker = os.path.join(yori_home, "sandbox-managed-host.pub")
            with open(marker, "w", encoding="utf-8") as f:
                f.write("yori-key-old\n")
            devices = [
                {"name": "Mac", "fingerprint": "1111222233334444", "key": "yori-key-old"},
                {"name": "Peer", "fingerprint": "9999888877776666", "key": "yori-key-peer"},
            ]

            def fake_run(cmd, capture=True):
                if cmd[1:4] == ["trust", "add", "--device"]:
                    if len(devices) >= 2:
                        return types.SimpleNamespace(
                            returncode=1, stdout="", stderr="this machine already trusts 2 devices and members: remove one first"
                        )
                    devices.append({"name": cmd[6], "fingerprint": "5555666677778888", "key": cmd[4]})
                    return types.SimpleNamespace(returncode=0, stdout="", stderr="")
                if cmd[1:4] == ["trust", "ls", "--json"]:
                    return types.SimpleNamespace(returncode=0, stdout=json.dumps({"devices": devices}), stderr="")
                if cmd[1:4] == ["trust", "rm", "--yes"]:
                    devices[:] = [d for d in devices if d["fingerprint"] != cmd[4]]
                    return types.SimpleNamespace(returncode=0, stdout="", stderr="")
                raise AssertionError(f"unexpected cmd: {cmd}")

            init_mod.reconcile_managed_host_key(yori_home, "yori-key-new", "Mac", "/bin/yori", fake_run)
            self.assertEqual([d["key"] for d in devices], ["yori-key-peer", "yori-key-new"])
            with open(marker, encoding="utf-8") as f:
                self.assertEqual(f.read().strip(), "yori-key-new")

    def test_streamed_git_tree_bytes_aborts_on_member_limit(self):
        import subprocess, sys, time

        def run_streamed(cmd, capture=True, timeout=None, opts=None):
            script = "for i in range(10000): print(f'100644 blob 0000000 1\\tf{i}')"
            proc = subprocess.Popen([sys.executable, "-c", script], stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
            return init_mod._communicate_streamed(proc, cmd, timeout, (opts or {}).get("on_line"))

        total, err = vsock._git_tree_bytes("/tmp", run_streamed, limit=1_000_000, deadline=time.monotonic() + 5.0, max_members=10)
        self.assertIsNone(total)
        self.assertIn("file count limit", err)

    def test_clone_git_bundle_removes_temporary_origin_remote(self):
        import subprocess

        run_local = _run_local_cmd

        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "src")
            os.makedirs(src)
            for args in (
                ["git", "-C", src, "init", "-q"],
                ["git", "-C", src, "config", "user.email", "t@example.com"],
                ["git", "-C", src, "config", "user.name", "T"],
            ):
                subprocess.run(args, check=True)
            with open(os.path.join(src, "README.md"), "w", encoding="utf-8") as f:
                f.write("hello\n")
            subprocess.run(["git", "-C", src, "add", "README.md"], check=True)
            subprocess.run(["git", "-C", src, "commit", "-q", "-m", "init"], check=True)
            subprocess.run(["git", "-C", src, "branch", "feature"], check=True)
            bundle = os.path.join(tmp, "repo.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle, "--all"], check=True)

            dest = os.path.join(tmp, "projects", "repo")
            os.makedirs(os.path.dirname(dest))
            reply = vsock._clone_git_bundle(bundle, dest, run_local)
            self.assertTrue(reply["ok"], reply)
            os.unlink(bundle)
            remotes = subprocess.run(["git", "-C", dest, "remote"], check=True, capture_output=True, text=True).stdout.strip()
            self.assertEqual(remotes, "")
            branches = subprocess.run(
                ["git", "-C", dest, "for-each-ref", "--format=%(refname:short)", "refs/heads"],
                check=True,
                capture_output=True,
                text=True,
            ).stdout.splitlines()
            self.assertIn("feature", branches)
            self.assertGreaterEqual(len(branches), 2)
            self.assertTrue(os.path.isfile(os.path.join(dest, "README.md")))

            # Detached HEAD bundle must also preserve its local branches after removing origin.
            subprocess.run(["git", "-C", src, "checkout", "-q", "--detach", "HEAD"], check=True)
            bundle2 = os.path.join(tmp, "detached.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle2, "--all"], check=True)
            dest2 = os.path.join(tmp, "projects", "detached")
            reply2 = vsock._clone_git_bundle(bundle2, dest2, run_local)
            self.assertTrue(reply2["ok"], reply2)
            branches2 = subprocess.run(
                ["git", "-C", dest2, "for-each-ref", "--format=%(refname:short)", "refs/heads"],
                check=True,
                capture_output=True,
                text=True,
            ).stdout.splitlines()
            self.assertIn("feature", branches2)
            self.assertGreaterEqual(len(branches2), 2)

    def test_clone_git_bundle_handles_non_utf8_branch_and_aborts_on_cleanup_failure(self):
        import json, socket, subprocess, threading
        from unittest import mock

        run_local = _run_local_cmd

        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "src")
            os.makedirs(src)
            for args in (
                ["git", "-C", src, "init", "-q"],
                ["git", "-C", src, "config", "user.email", "t@example.com"],
                ["git", "-C", src, "config", "user.name", "T"],
            ):
                subprocess.run(args, check=True)
            with open(os.path.join(src, "f.txt"), "w", encoding="utf-8") as f:
                f.write("ok\n")
            subprocess.run(["git", "-C", src, "add", "f.txt"], check=True)
            subprocess.run(["git", "-C", src, "commit", "-q", "-m", "init"], check=True)
            head = subprocess.run(["git", "-C", src, "rev-parse", "HEAD"], check=True, capture_output=True).stdout.strip()
            non_utf8_ref = b"refs/heads/bad-\xff-branch"
            subprocess.run(["git", "-C", src, "update-ref", os.fsdecode(non_utf8_ref), head.decode("ascii")], check=True)
            bundle = os.path.join(tmp, "nonutf8.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle, "--all"], check=True)

            dest = os.path.join(tmp, "cloned-nonutf8")
            reply = vsock._clone_git_bundle(bundle, dest, run_local)
            self.assertTrue(reply["ok"], reply)
            raw_refs = subprocess.run(
                ["git", "-C", dest, "for-each-ref", "--format=%(refname)", "refs/heads"],
                check=True,
                capture_output=True,
            ).stdout.splitlines()
            self.assertIn(non_utf8_ref, raw_refs)

            # Preserves checked-out branch when multiple branches point at HEAD, and detached HEAD when "".
            subprocess.run(["git", "-C", src, "checkout", "-q", "-b", "feature"], check=True)
            b2 = os.path.join(tmp, "feature.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", b2, "HEAD", "--branches", "--tags"], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            dest_feat = os.path.join(tmp, "cloned-feature")
            r_feat = vsock._clone_git_bundle(b2, dest_feat, run_local, opts=vsock.CloneOptions(head_ref="refs/heads/feature"))
            self.assertTrue(r_feat["ok"], r_feat)
            sym = subprocess.run(["git", "-C", dest_feat, "symbolic-ref", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()
            self.assertEqual(sym, "refs/heads/feature")
            dest_det = os.path.join(tmp, "cloned-detached")
            r_det = vsock._clone_git_bundle(b2, dest_det, run_local, opts=vsock.CloneOptions(head_ref=""))
            self.assertTrue(r_det["ok"], r_det)
            self.assertNotEqual(subprocess.run(["git", "-C", dest_det, "symbolic-ref", "-q", "HEAD"]).returncode, 0)

            # Failing remote removal must abort publication instead of publishing broken origin.
            def fail_remote_rm(cmd, capture=True, timeout=None, opts=None):
                if "remote" in cmd and "remove" in cmd:
                    return subprocess.CompletedProcess(cmd, 124, "", "guest clone timed out")
                return run_local(cmd, capture=capture, timeout=timeout, opts=opts)

            dest_fail = os.path.join(tmp, "cloned-fail")
            reply_fail = vsock._clone_git_bundle(bundle, dest_fail, fail_remote_rm)
            self.assertFalse(reply_fail["ok"])
            self.assertFalse(os.path.exists(dest_fail))

            # Unexpected exception inside handle_clone_project must send a failed reply, not kill control loop.
            s1, s2 = socket.socketpair()
            try:
                rt = vsock.ControlRuntime(threading.Event(), "yori", run_local, lambda _: None)
                with mock.patch.object(vsock, "handle_clone_project", side_effect=UnicodeDecodeError("utf-8", b"\xff", 0, 1, "bad")):
                    keep, _ = vsock._dispatch_control_header(
                        s1, {"cmd": "clone_project", "project_name": "demo", "size": 0, "is_git": True}, b"", rt, threading.Lock()
                    )
                self.assertTrue(keep)
                resp = json.loads(s2.recv(4096).decode("utf-8").strip())
                self.assertFalse(resp["ok"])
                self.assertIn("guest clone failed", resp["error"])
            finally:
                s1.close()
                s2.close()

    def test_rejects_symlinked_projects_dir_and_verifies_head_ref_oid(self):
        import subprocess

        run_local = _run_local_cmd

        with tempfile.TemporaryDirectory() as tmp:
            workspace = os.path.join(tmp, "workspace")
            home = os.path.join(tmp, "home")
            os.makedirs(workspace)
            os.makedirs(home)
            projects_link = os.path.join(home, "projects")
            os.symlink(workspace, projects_link)

            archive = os.path.join(tmp, "proj.tar.gz")
            with tarfile.open(archive, "w:gz") as tf:
                info = tarfile.TarInfo("hello.txt")
                info.size = 5
                tf.addfile(info, io.BytesIO(b"hello"))

            tar_res = vsock._unpack_project_archive(archive, os.path.join(projects_link, "escaped"), run_local)
            self.assertFalse(tar_res["ok"])
            self.assertEqual(os.listdir(workspace), [])

            src = os.path.join(tmp, "src")
            os.makedirs(src)
            for args in (
                ["git", "-C", src, "init", "-q"],
                ["git", "-C", src, "config", "user.email", "t@example.com"],
                ["git", "-C", src, "config", "user.name", "T"],
            ):
                subprocess.run(args, check=True)
            with open(os.path.join(src, "f.txt"), "w", encoding="utf-8") as f:
                f.write("v1\n")
            subprocess.run(["git", "-C", src, "add", "f.txt"], check=True)
            subprocess.run(["git", "-C", src, "commit", "-q", "-m", "c1"], check=True)
            subprocess.run(["git", "-C", src, "branch", "other"], check=True)
            nbsp_branch = "feat\u00a0"
            subprocess.run(["git", "-C", src, "checkout", "-q", "-b", nbsp_branch], check=True)
            with open(os.path.join(src, "f.txt"), "w", encoding="utf-8") as f:
                f.write("v2\n")
            subprocess.run(["git", "-C", src, "add", "f.txt"], check=True)
            subprocess.run(["git", "-C", src, "commit", "-q", "-m", "c2"], check=True)
            bundle = os.path.join(tmp, "repo.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle, "HEAD", "--branches", "--tags"], check=True)

            git_sym_res = vsock._clone_git_bundle(bundle, os.path.join(projects_link, "escaped-git"), run_local)
            self.assertFalse(git_sym_res["ok"])
            self.assertEqual(os.listdir(workspace), [])

            # Mismatched branch ref (points to older commit c1 instead of HEAD c2) must fail closed.
            real_projects = os.path.join(tmp, "real-projects")
            os.makedirs(real_projects)
            mismatch_res = vsock._clone_git_bundle(
                bundle, os.path.join(real_projects, "mismatch"), run_local, opts=vsock.CloneOptions(head_ref="refs/heads/other")
            )
            self.assertFalse(mismatch_res["ok"])
            self.assertIn("does not match bundled HEAD", mismatch_res["error"])
            self.assertFalse(os.path.exists(os.path.join(real_projects, "mismatch")))

            # Trailing NBSP branch pointing at bundled HEAD must be restored verbatim.
            nbsp_dest = os.path.join(real_projects, "nbsp")
            nbsp_res = vsock._clone_git_bundle(bundle, nbsp_dest, run_local, opts=vsock.CloneOptions(head_ref=f"refs/heads/{nbsp_branch}"))
            self.assertTrue(nbsp_res["ok"], nbsp_res)
            sym = subprocess.run(["git", "-C", nbsp_dest, "symbolic-ref", "HEAD"], check=True, capture_output=True, text=True).stdout.rstrip("\r\n")
            self.assertEqual(sym, f"refs/heads/{nbsp_branch}")

    def test_enforces_write_time_crlf_budget_and_detects_moved_projects_parent(self):
        import subprocess

        with tempfile.TemporaryDirectory() as tmp:
            # 1. CRLF conversion expands 100k stored bytes to 200k on checkout: RLIMIT_FSIZE must cap writes at budget.
            src = os.path.join(tmp, "src-crlf")
            os.makedirs(src)
            subprocess.run(["git", "init", "-q", src], check=True)
            with open(os.path.join(src, ".gitattributes"), "w", encoding="utf-8") as f:
                f.write("log text eol=crlf\n")
            with open(os.path.join(src, "log"), "wb") as f:
                f.write(b"\r\n" * 100_000)
            subprocess.run(["git", "-C", src, "add", "."], check=True)
            subprocess.run(["git", "-C", src, "-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "init"], check=True)
            bundle = os.path.join(tmp, "crlf.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle, "HEAD", "--branches", "--tags"], check=True)

            max_seen = 0
            def observe_write(cmd, capture=True, timeout=None, opts=None):
                nonlocal max_seen
                res = _run_local_cmd(cmd, capture=capture, timeout=timeout, opts=opts)
                if opts and opts.get("cwd_fd") is not None and "checkout-index" in cmd:
                    size = vsock._dir_size_at(opts["cwd_fd"], "project", 10_000_000)
                    if size is not None:
                        max_seen = max(max_seen, size)
                return res

            crlf_dest = os.path.join(tmp, "crlf-out")
            res = vsock._clone_git_bundle(bundle, crlf_dest, observe_write, opts=vsock.CloneOptions(max_expanded=150_000))
            self.assertFalse(res["ok"])
            self.assertIn("limit", res["error"])
            self.assertLessEqual(max_seen, 150_000, f"checkout wrote {max_seen} bytes, exceeding 150000 write-time budget")
            self.assertFalse(os.path.exists(crlf_dest))

            # 2. Renaming the projects directory during extraction must fail closed instead of returning ok: True.
            projects = os.path.join(tmp, "projects-race")
            moved = os.path.join(tmp, "projects-moved")
            os.makedirs(projects)
            did_rename = False

            def race_rename(cmd, capture=True, timeout=None, opts=None):
                nonlocal did_rename
                res = _run_local_cmd(cmd, capture=capture, timeout=timeout, opts=opts)
                if not did_rename and "checkout-index" in cmd:
                    os.rename(projects, moved)
                    did_rename = True
                return res

            race_dest = os.path.join(projects, "repo")
            race_res = vsock._clone_git_bundle(bundle, race_dest, race_rename, opts=vsock.CloneOptions(max_expanded=1_000_000))
            self.assertFalse(race_res["ok"], f"moved parent must fail closed, got: {race_res}")
            self.assertFalse(os.path.exists(race_dest))

    def test_startup_reclaims_abandoned_clone_cache_and_project_staging(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache = os.path.join(tmp, "cache")
            outside = os.path.join(tmp, "outside")
            projects = os.path.join(tmp, "projects")
            for d in (cache, outside, projects):
                os.makedirs(d)
            for name in ("clone-abc.bundle", "clone-def.tar.gz", "unrelated.bundle"):
                with open(os.path.join(cache, name), "wb") as f:
                    f.write(b"x")
            with open(os.path.join(outside, "clone-ext.bundle"), "wb") as f:
                f.write(b"keep")
            os.symlink(os.path.join(outside, "clone-ext.bundle"), os.path.join(cache, "clone-link.bundle"))
            sym_cache = os.path.join(tmp, "sym-cache")
            os.symlink(outside, sym_cache)

            vsock.cleanup_abandoned_clone_cache(sym_cache)
            self.assertTrue(os.path.exists(os.path.join(outside, "clone-ext.bundle")))
            vsock.cleanup_abandoned_clone_cache(cache)
            self.assertFalse(os.path.exists(os.path.join(cache, "clone-abc.bundle")))
            self.assertFalse(os.path.exists(os.path.join(cache, "clone-def.tar.gz")))
            self.assertTrue(os.path.exists(os.path.join(cache, "unrelated.bundle")))
            self.assertTrue(os.path.islink(os.path.join(cache, "clone-link.bundle")))
            self.assertTrue(os.path.exists(os.path.join(outside, "clone-ext.bundle")))

            stale = os.path.join(projects, ".yori-clone-123-0123456789ab")
            real_proj = os.path.join(projects, "my-app")
            other_hidden = os.path.join(projects, ".yori-clone-custom")
            os.makedirs(os.path.join(stale, "project"))
            os.makedirs(real_proj)
            os.makedirs(other_hidden)
            os.symlink(outside, os.path.join(projects, ".yori-clone-456-abcdef012345"))

            vsock.cleanup_abandoned_project_staging(projects, pw=None)
            self.assertFalse(os.path.exists(stale))
            self.assertTrue(os.path.isdir(real_proj))
            self.assertTrue(os.path.isdir(other_hidden))
            self.assertTrue(os.path.islink(os.path.join(projects, ".yori-clone-456-abcdef012345")))
            self.assertTrue(os.path.exists(os.path.join(outside, "clone-ext.bundle")))

    def test_git_tree_limits_run_before_read_tree_and_constrain_index_write(self):
        import subprocess

        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "src")
            os.makedirs(src)
            subprocess.run(["git", "init", "-q", src], check=True)
            with open(os.path.join(src, "big.bin"), "wb") as f:
                f.write(b"a" * 80_000)
            subprocess.run(["git", "-C", src, "add", "."], check=True)
            subprocess.run(["git", "-C", src, "-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "init"], check=True)
            bundle = os.path.join(tmp, "big.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle, "HEAD", "--branches", "--tags"], check=True)

            seen_cmds: list[tuple[list[str], int | None]] = []
            def track_cmd(cmd, capture=True, timeout=None, opts=None):
                seen_cmds.append((list(cmd), (opts or {}).get("fsize_limit")))
                return _run_local_cmd(cmd, capture=capture, timeout=timeout, opts=opts)

            # Over-budget tree must fail during `ls-tree` BEFORE `read-tree` ever runs.
            over_res = vsock._clone_git_bundle(bundle, os.path.join(tmp, "over"), track_cmd, opts=vsock.CloneOptions(max_expanded=30_000))
            self.assertFalse(over_res["ok"])
            self.assertFalse(any("read-tree" in c for c, _ in seen_cmds), f"read-tree ran despite tree over limit: {seen_cmds}")

            seen_cmds.clear()
            ok_res = vsock._clone_git_bundle(bundle, os.path.join(tmp, "ok"), track_cmd, opts=vsock.CloneOptions(max_expanded=500_000))
            self.assertTrue(ok_res["ok"], ok_res)
            ls_idx = next(i for i, (c, _) in enumerate(seen_cmds) if "ls-tree" in c)
            rt_idx = next(i for i, (c, _) in enumerate(seen_cmds) if "read-tree" in c)
            self.assertLess(ls_idx, rt_idx, "ls-tree must run before read-tree")
            self.assertIsNotNone(seen_cmds[rt_idx][1], "read-tree must run with an RLIMIT_FSIZE cap")

    def test_git_branch_restoration_counts_toward_expanded_budget(self):
        import subprocess

        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "many-branches")
            os.makedirs(src)
            subprocess.run(["git", "init", "-q", src], check=True)
            with open(os.path.join(src, "a.txt"), "w", encoding="utf-8") as f:
                f.write("hi\n")
            subprocess.run(["git", "-C", src, "add", "a.txt"], check=True)
            subprocess.run(["git", "-C", src, "-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "init"], check=True)
            head = subprocess.run(["git", "-C", src, "rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()
            refs_in = "".join(f"create refs/heads/b-{i:04d} {head}\n" for i in range(600)).encode()
            subprocess.run(["git", "-C", src, "update-ref", "--stdin"], input=refs_in, check=True)
            bundle = os.path.join(tmp, "many.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle, "HEAD", "--branches", "--tags"], check=True)

            dest = os.path.join(tmp, "out")
            max_seen = 0

            def observe_refs(cmd, capture=True, timeout=None, opts=None):
                nonlocal max_seen
                res = _run_local_cmd(cmd, capture=capture, timeout=timeout, opts=opts)
                if opts and opts.get("cwd_fd") is not None:
                    size = vsock._dir_size_at(opts["cwd_fd"], "project", 10_000_000)
                    if size is not None:
                        max_seen = max(max_seen, size)
                return res

            res = vsock._clone_git_bundle(bundle, dest, observe_refs, opts=vsock.CloneOptions(max_expanded=65_000))
            self.assertFalse(res["ok"], f"600 restored branches exceeding 65KB limit must fail, got: {res}")
            self.assertLessEqual(max_seen, 65_000, f"ref restoration wrote {max_seen} bytes (> 65000 budget)")
            self.assertFalse(os.path.exists(dest))

            # Branch restoration must not rescan the entire project tree for each 32-branch batch.
            from unittest import mock
            import yori_sandbox_clone as clone_mod

            full_scans = []
            orig_dir_size = clone_mod._dir_size_at

            def spy_dir_size(parent_fd, name, limit):
                if name == "project":
                    full_scans.append(name)
                return orig_dir_size(parent_fd, name, limit)

            ok_dest = os.path.join(tmp, "out-ok")
            with mock.patch.object(clone_mod, "_dir_size_at", side_effect=spy_dir_size):
                ok_res = vsock._clone_git_bundle(bundle, ok_dest, _run_local_cmd, opts=vsock.CloneOptions(max_expanded=500_000))
            self.assertTrue(ok_res["ok"], ok_res)
            # Only the fixed checkout/pre-branch/final verification scans should inspect all of `project`, not 13+ batch rescans.
            self.assertLessEqual(len(full_scans), 5, f"unexpected per-batch full project rescans: {len(full_scans)}")

    def test_git_checkout_enforces_aggregate_write_budget_across_expanding_files(self):
        import subprocess

        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "ident-src")
            os.makedirs(src)
            subprocess.run(["git", "init", "-q", src], check=True)
            with open(os.path.join(src, ".gitattributes"), "w", encoding="utf-8") as f:
                f.write("*.txt ident\n")
            payload = "$Id$\n" * 600  # ~3 KiB blob -> ~28 KiB expanded per file via ident filter
            for name in ("a.txt", "b.txt"):
                with open(os.path.join(src, name), "w", encoding="utf-8") as f:
                    f.write(payload)
            subprocess.run(["git", "-C", src, "add", "."], check=True)
            subprocess.run(["git", "-C", src, "-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "init"], check=True)
            bundle = os.path.join(tmp, "ident.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle, "HEAD", "--branches", "--tags"], check=True)

            max_seen = 0
            def observe(cmd, capture=True, timeout=None, opts=None):
                nonlocal max_seen
                res = _run_local_cmd(cmd, capture=capture, timeout=timeout, opts=opts)
                if opts and opts.get("cwd_fd") is not None and "checkout-index" in cmd:
                    size = vsock._dir_size_at(opts["cwd_fd"], "project", 10_000_000)
                    if size is not None:
                        max_seen = max(max_seen, size)
                return res

            # Aggregate expanded size (~56 KiB) exceeds 40 KiB budget; peak on-disk bytes must stay <= 40 KiB.
            over_dest = os.path.join(tmp, "over")
            over = vsock._clone_git_bundle(bundle, over_dest, observe, opts=vsock.CloneOptions(max_expanded=40_000))
            self.assertFalse(over["ok"], f"multi-file ident expansion must fail budget, got: {over}")
            self.assertIn("limit", over["error"])
            self.assertLessEqual(max_seen, 40_000, f"checkout wrote {max_seen} bytes (> 40000 budget)")
            self.assertFalse(os.path.exists(over_dest))

            # Legitimate asymmetric repo where one file exceeds (remaining // batch_size) must still succeed via 1-by-1 fallback.
            asym_src = os.path.join(tmp, "asym-src")
            os.makedirs(asym_src)
            subprocess.run(["git", "init", "-q", asym_src], check=True)
            with open(os.path.join(asym_src, ".gitattributes"), "w", encoding="utf-8") as f:
                f.write("*.txt ident\n")
            with open(os.path.join(asym_src, "big.txt"), "w", encoding="utf-8") as f:
                f.write("$Id$\n" * 1000)  # ~47 KiB expanded (> 80_000 // 3)
            for name in ("s1.txt", "s2.txt"):
                with open(os.path.join(asym_src, name), "w", encoding="utf-8") as f:
                    f.write("tiny\n")
            subprocess.run(["git", "-C", asym_src, "add", "."], check=True)
            subprocess.run(["git", "-C", asym_src, "-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "init"], check=True)
            asym_bundle = os.path.join(tmp, "asym.bundle")
            subprocess.run(["git", "-C", asym_src, "bundle", "create", "-q", asym_bundle, "HEAD", "--branches", "--tags"], check=True)
            ok_dest = os.path.join(tmp, "ok-asym")
            ok_res = vsock._clone_git_bundle(asym_bundle, ok_dest, _run_local_cmd, opts=vsock.CloneOptions(max_expanded=90_000))
            self.assertTrue(ok_res["ok"], ok_res)
            self.assertTrue(os.path.isfile(os.path.join(ok_dest, "big.txt")))

    def test_communicate_streamed_enforces_deadline_after_pipes_close(self):
        import subprocess, sys, time

        script = "import os, time; os.close(1); os.close(2); time.sleep(0.8)"
        proc = subprocess.Popen([sys.executable, "-c", script], stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
        t0 = time.monotonic()
        res = init_mod._communicate_streamed(proc, ["sleep"], 0.1, lambda _line: None)
        elapsed = time.monotonic() - t0
        self.assertEqual(res.returncode, 124, f"expected timeout 124, got {res}")
        self.assertIn("timed out", res.stderr)
        self.assertLess(elapsed, 0.5, f"deadline was not enforced after pipe EOF (took {elapsed:.2f}s)")

    def test_clone_git_bundle_ignores_user_default_remote_name(self):
        import subprocess

        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "src")
            fake_home = os.path.join(tmp, "home")
            os.makedirs(src)
            os.makedirs(fake_home)
            with open(os.path.join(fake_home, ".gitconfig"), "w", encoding="utf-8") as f:
                f.write("[clone]\n\tdefaultRemoteName = upstream\n")
            subprocess.run(["git", "init", "-q", "-b", "main", src], check=True)
            with open(os.path.join(src, "hello.txt"), "w", encoding="utf-8") as f:
                f.write("hi\n")
            subprocess.run(["git", "-C", src, "add", "."], check=True)
            subprocess.run(["git", "-C", src, "-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "init"], check=True)
            bundle = os.path.join(tmp, "repo.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle, "HEAD", "--glob=refs/heads/*", "--glob=refs/tags/*"], check=True)

            prev_home = os.environ.get("HOME")
            prev_cfg = os.environ.pop("GIT_CONFIG_GLOBAL", None)
            os.environ["HOME"] = fake_home
            try:
                dest = os.path.join(tmp, "cloned")
                res = vsock._clone_git_bundle(bundle, dest, _run_local_cmd, opts=vsock.CloneOptions(head_ref="refs/heads/main"))
            finally:
                if prev_home is None:
                    os.environ.pop("HOME", None)
                else:
                    os.environ["HOME"] = prev_home
                if prev_cfg is not None:
                    os.environ["GIT_CONFIG_GLOBAL"] = prev_cfg
            self.assertTrue(res["ok"], f"clone must succeed even with clone.defaultRemoteName=upstream, got: {res}")
            remotes = subprocess.run(["git", "-C", dest, "remote"], capture_output=True, text=True, check=True).stdout.strip()
            self.assertEqual(remotes, "", "temporary bundle remote must be removed")

    def test_guest_config_preserves_unrelated_settings_and_enforces_sandbox_network(self):
        import tomllib
        import yori_sandbox_config as guest_cfg

        existing = (
            'name = "Old Name"\n'
            "keep_by_default = true\n"
            "check_for_updates = false\n"
            '"café" = 123\n\n'
            "[network]\n"
            'listen = ["0.0.0.0"]\n'
            "port = 5000\n"
            "announce = true\n"
            "lan = true\n"
            'relay = "auto"\n'
            "idle_timeout = 60\n\n"
            "[worktrees]\n"
            'roots = ["/workspace/demo"]\n'
        )
        merged = init_mod.render_guest_config("Mac Sandbox", existing)
        parsed = tomllib.loads(merged)
        self.assertEqual(parsed["name"], "Mac Sandbox")
        self.assertTrue(parsed["keep_by_default"])
        self.assertFalse(parsed["check_for_updates"])
        self.assertEqual(parsed["café"], 123)
        self.assertEqual(parsed["worktrees"]["roots"], ["/workspace/demo"])
        self.assertEqual(parsed["network"]["listen"], ["127.0.0.1"])
        self.assertEqual(parsed["network"]["port"], 4710)
        self.assertFalse(parsed["network"]["announce"])
        self.assertFalse(parsed["network"]["lan"])
        self.assertEqual(parsed["network"]["relay"], "off")
        self.assertEqual(parsed["network"]["idle_timeout"], 60)

        with tempfile.TemporaryDirectory() as tmp:
            cfg_path = os.path.join(tmp, "config.toml")
            # Near-64KiB compact config must stay within 64 KiB via compact rendering and preserve entries.
            compact_roots = ",".join(f'"/w/{i:04d}"' for i in range(6000))
            near_limit = f'keep_by_default=true\n[worktrees]\nroots=[{compact_roots}]\n'
            self.assertLess(len(near_limit.encode("utf-8")), guest_cfg.MAX_GUEST_CONFIG_BYTES)
            with open(cfg_path, "w", encoding="utf-8") as f:
                f.write(near_limit)
            guest_cfg.write_guest_config(cfg_path, "Mac Sandbox", os.getuid(), os.getgid())
            with open(cfg_path, "rb") as f:
                raw_out = f.read()
            self.assertLessEqual(len(raw_out), guest_cfg.MAX_GUEST_CONFIG_BYTES)
            disk = tomllib.loads(raw_out.decode("utf-8"))
            self.assertEqual(len(disk["worktrees"]["roots"]), 6000)
            self.assertEqual(disk["network"]["port"], 4710)
            # If a valid file still overflows 64 KiB after adding managed keys, preserve the original untouched.
            pad = "x" * (guest_cfg.MAX_GUEST_CONFIG_BYTES - 20)
            huge_valid = f'a="{pad}"\n'
            with open(cfg_path, "w", encoding="utf-8") as f:
                f.write(huge_valid)
            with self.assertRaises(RuntimeError):
                guest_cfg.write_guest_config(cfg_path, "Mac Sandbox", os.getuid(), os.getgid())
            with open(cfg_path, "r", encoding="utf-8") as f:
                self.assertEqual(f.read(), huge_valid)
            # Corrupt existing file must fail without overwriting saved content.
            with open(cfg_path, "w", encoding="utf-8") as f:
                f.write("not = [valid toml")
            with self.assertRaises(RuntimeError):
                guest_cfg.write_guest_config(cfg_path, "Clean Sandbox", os.getuid(), os.getgid())
            with open(cfg_path, "r", encoding="utf-8") as f:
                self.assertEqual(f.read(), "not = [valid toml")
            # Symlinked config.toml must preserve unrelated settings, keep symlink intact,
            # and never clobber an existing sibling `.tmp` file.
            real_cfg = os.path.join(tmp, "real-config.toml")
            sibling_tmp = real_cfg + ".tmp"
            with open(real_cfg, "w", encoding="utf-8") as f:
                f.write("check_for_updates = false\n[network]\nport = 5000\n")
            with open(sibling_tmp, "w", encoding="utf-8") as f:
                f.write("unrelated saved draft\n")
            os.unlink(cfg_path)
            os.symlink(real_cfg, cfg_path)
            guest_cfg.write_guest_config(cfg_path, "Linked Sandbox", os.getuid(), os.getgid())
            self.assertTrue(os.path.islink(cfg_path))
            with open(sibling_tmp, "r", encoding="utf-8") as f:
                self.assertEqual(f.read(), "unrelated saved draft\n")
            with open(real_cfg, "rb") as f:
                linked = tomllib.load(f)
            self.assertEqual(linked["name"], "Linked Sandbox")
            self.assertFalse(linked["check_for_updates"])
            self.assertEqual(linked["network"]["port"], 4710)

    def test_git_checkout_batches_large_repos_and_bisects_on_fsize(self):
        import signal
        import types
        from unittest import mock
        import yori_sandbox_git as git_mod

        # 20,000 small files pack into ceil(20000 / 8192) == 3 batches (not 313).
        entries = [(512, f"f{i}.txt".encode()) for i in range(20000)]
        batches, idx = 0, 0
        while idx < len(entries):
            batch, idx = git_mod._next_checkout_batch(entries, idx, 2 * 1024 * 1024 * 1024)
            self.assertGreater(len(batch), 0)
            batches += 1
        self.assertEqual(batches, 3)

        # Bisection isolates a single expanding file in O(log N) calls instead of N calls.
        calls: list[list[bytes]] = []

        def fake_checkout(_staging_fd, batch, _run, _cap, _dl):
            calls.append(list(batch))
            if b"bad.txt" in batch and len(batch) > 1:
                return types.SimpleNamespace(returncode=-signal.SIGXFSZ, stderr=b"File too large")
            return types.SimpleNamespace(returncode=0, stderr=b"")

        with tempfile.TemporaryDirectory() as tmp:
            proj = os.path.join(tmp, "project")
            os.makedirs(proj)
            pfd = os.open(proj, os.O_RDONLY | os.O_DIRECTORY)
            try:
                batch = [f"ok{i}.txt".encode() for i in range(15)] + [b"bad.txt"]
                with mock.patch.object(git_mod, "_run_checkout_index", side_effect=fake_checkout), mock.patch.object(
                    git_mod, "_batch_written_bytes", return_value=10
                ):
                    used, err = git_mod._materialize_batch((pfd, pfd), batch, lambda *_: None, 0, (1024 * 1024, 9e9))
                self.assertIsNone(err)
                self.assertEqual(used, 50)
                # 16 files -> root fail + 4 bisections = 9 calls total (far fewer than 17 one-by-one).
                self.assertEqual(len(calls), 9)
            finally:
                os.close(pfd)

    def test_quic_bridge_udp_table_evicts_lru_under_client_churn(self):
        import selectors
        import threading

        sel = selectors.DefaultSelector()
        table: dict[int, tuple[object, float]] = {}
        lock = threading.Lock()
        try:
            total = vsock.MAX_UDP_SOCKETS + 12
            for port in range(10000, 10000 + total):
                sock = vsock.get_or_open_udp(sel, table, lock, port)
                self.assertIsNotNone(sock, f"client port {port} must not be dropped under churn")
            self.assertEqual(len(table), vsock.MAX_UDP_SOCKETS)
            # Oldest 12 ports were evicted; newest ports remain active.
            self.assertNotIn(10000, table)
            self.assertIn(10000 + total - 1, table)
        finally:
            for sock, _ in list(table.values()):
                vsock.close_udp_entry(sel, sock)
            sel.close()

    def test_git_clone_enforces_aggregate_budget_during_repo_creation(self):
        import subprocess

        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "near-limit")
            os.makedirs(src)
            subprocess.run(["git", "init", "-q", src], check=True)
            # Incompressible ~28 KiB blob produces a ~28.3 KiB bundle whose repo creation
            # (pack + index + refs + metadata) exceeds a 30,000-byte aggregate budget.
            with open(os.path.join(src, "blob.bin"), "wb") as f:
                f.write(os.urandom(28_000))
            subprocess.run(["git", "-C", src, "add", "blob.bin"], check=True)
            subprocess.run(["git", "-C", src, "-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "init"], check=True)
            bundle = os.path.join(tmp, "near.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle, "HEAD", "--branches", "--tags"], check=True)

            max_seen = 0
            def observe(cmd, capture=True, timeout=None, opts=None):
                nonlocal max_seen
                res = _run_local_cmd(cmd, capture=capture, timeout=timeout, opts=opts)
                if opts and opts.get("cwd_fd") is not None:
                    size = vsock._dir_size_at(opts["cwd_fd"], "project", 10_000_000)
                    if size is not None:
                        max_seen = max(max_seen, size)
                return res

            dest = os.path.join(tmp, "out")
            res = vsock._clone_git_bundle(bundle, dest, observe, opts=vsock.CloneOptions(max_expanded=30_000))
            self.assertFalse(res["ok"], f"near-limit bundle must fail 30 KB aggregate budget, got: {res}")
            self.assertIn("limit", res["error"])
            self.assertLessEqual(max_seen, 30_000, f"git clone wrote {max_seen} bytes (> 30000 budget)")
            self.assertFalse(os.path.exists(dest))

    def test_tar_validation_allows_in_tree_double_dot_prefix_symlink_targets(self):
        import tarfile
        import yori_sandbox_clone as clone_mod

        ok_link = tarfile.TarInfo("link-local")
        ok_link.type = tarfile.SYMTYPE
        ok_link.linkname = "..local"
        self.assertIsNone(clone_mod._validate_tar_member(ok_link))

        esc_link = tarfile.TarInfo("link-esc")
        esc_link.type = tarfile.SYMTYPE
        esc_link.linkname = "../outside"
        self.assertIsNotNone(clone_mod._validate_tar_member(esc_link))

    def test_udp_reader_ignores_stale_evicted_socket_after_same_port_reuse(self):
        import socket
        import threading

        s_old, s_new = socket.socket(socket.AF_INET, socket.SOCK_DGRAM), socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        lock = threading.Lock()
        try:
            s_old.setblocking(False)
            s_new.setblocking(False)
            table = {12345: (s_new, 10.0)}
            # Stale readiness event for evicted s_old must neither read nor overwrite s_new.
            self.assertIsNone(vsock.read_active_udp_event(table, lock, s_old, 12345, 20.0))
            self.assertIs(table[12345][0], s_new)
            self.assertEqual(table[12345][1], 10.0)
        finally:
            s_old.close()
            s_new.close()

    def test_git_clone_rejects_escaping_and_chained_symlinks_but_allows_in_tree_links(self):
        import subprocess

        def make_bundle(tmp: str, name: str, setup) -> str:
            src = os.path.join(tmp, f"src-{name}")
            os.makedirs(src)
            subprocess.run(["git", "init", "-q", src], check=True)
            setup(src)
            subprocess.run(["git", "-C", src, "add", "-A"], check=True)
            subprocess.run(["git", "-C", src, "-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "init"], check=True)
            bundle = os.path.join(tmp, f"{name}.bundle")
            subprocess.run(["git", "-C", src, "bundle", "create", "-q", bundle, "HEAD", "--branches", "--tags"], check=True)
            return bundle

        with tempfile.TemporaryDirectory() as tmp:
            # 1. Tracked absolute symlink into /workspace/<mount> must be rejected before publish.
            abs_bundle = make_bundle(tmp, "abs", lambda d: os.symlink("/workspace/host/secret.txt", os.path.join(d, "leak")))
            abs_dest = os.path.join(tmp, "out-abs")
            res = vsock._clone_git_bundle(abs_bundle, abs_dest, _run_local_cmd)
            self.assertFalse(res["ok"], f"absolute symlink must be rejected, got: {res}")
            self.assertIn("unsafe symlink", res["error"])
            self.assertFalse(os.path.exists(abs_dest))

            # 2. Chained relative symlink escaping through an intermediate `..` symlink must be rejected.
            def setup_chained(d: str) -> None:
                os.makedirs(os.path.join(d, "sub"))
                os.symlink("..", os.path.join(d, "sub", "up"))
                os.symlink("sub/up/../project/sibling", os.path.join(d, "sneaky"))
            chain_bundle = make_bundle(tmp, "chain", setup_chained)
            chain_dest = os.path.join(tmp, "out-chain")
            res2 = vsock._clone_git_bundle(chain_bundle, chain_dest, _run_local_cmd)
            self.assertFalse(res2["ok"], f"chained escaping symlink must be rejected, got: {res2}")
            self.assertIn("unsafe symlink", res2["error"])
            self.assertFalse(os.path.exists(chain_dest))

            # 3. Valid in-tree relative symlinks (including `..local` prefix) must publish cleanly.
            def setup_valid(d: str) -> None:
                os.makedirs(os.path.join(d, "sub"))
                with open(os.path.join(d, "..local"), "w", encoding="utf-8") as f:
                    f.write("ok\n")
                os.symlink("../..local", os.path.join(d, "sub", "link"))
            ok_bundle = make_bundle(tmp, "valid", setup_valid)
            ok_dest = os.path.join(tmp, "out-ok")
            res3 = vsock._clone_git_bundle(ok_bundle, ok_dest, _run_local_cmd)
            self.assertTrue(res3["ok"], f"in-tree symlink should succeed, got: {res3}")
            self.assertEqual(os.readlink(os.path.join(ok_dest, "sub", "link")), "../..local")

    def test_bootstrap_ignores_user_projects_path_and_seed_config_fails_closed(self):
        import yori_sandbox_config as guest_cfg

        with tempfile.TemporaryDirectory() as tmp:
            # 1. load_seed_config must fail closed when sandbox-config.json or host.pub is missing/invalid.
            seed = os.path.join(tmp, "seed")
            os.makedirs(seed)
            with open(os.path.join(seed, "host.pub"), "w", encoding="utf-8") as f:
                f.write("host-key-1\n")
            with self.assertRaisesRegex(RuntimeError, "sandbox-config.json"):
                guest_cfg.load_seed_config(seed)
            with open(os.path.join(seed, "sandbox-config.json"), "w", encoding="utf-8") as f:
                f.write("[]")
            with self.assertRaisesRegex(RuntimeError, "expected JSON object"):
                guest_cfg.load_seed_config(seed)
            with open(os.path.join(seed, "sandbox-config.json"), "w", encoding="utf-8") as f:
                f.write('{"name": "Dev Box", "mounts": ["proj"]}')
            cfg, host_pub = guest_cfg.load_seed_config(seed)
            self.assertEqual(cfg["name"], "Dev Box")
            self.assertEqual(cfg["mounts"], ["proj"])
            self.assertEqual(host_pub, "host-key-1")
            os.unlink(os.path.join(seed, "host.pub"))
            with self.assertRaisesRegex(RuntimeError, "host.pub"):
                guest_cfg.load_seed_config(seed)

            # 2. bootstrap_yori_daemon must succeed even if ~/projects is a regular file or dangling symlink.
            home = os.path.join(tmp, "home")
            os.makedirs(home)
            yori_home = os.path.join(home, ".yori")
            fake_bin = os.path.join(tmp, "yori")
            with open(fake_bin, "w", encoding="utf-8") as f:
                f.write("#!/bin/sh\nexit 0\n")
            pw = type("Pw", (), {"pw_dir": home, "pw_uid": os.getuid(), "pw_gid": os.getgid()})()
            orig_home, orig_seed, orig_pwd, orig_run = init_mod.YORI_HOME, init_mod.SEED_DIR, init_mod.pwd.getpwnam, init_mod.run_as_yori
            orig_reconcile = init_mod.reconcile_managed_host_key
            try:
                init_mod.YORI_HOME, init_mod.SEED_DIR = yori_home, seed
                init_mod.pwd.getpwnam = lambda _u: pw
                init_mod.reconcile_managed_host_key = lambda *a, **kw: None
                init_mod.run_as_yori = lambda cmd, capture=False: type(
                    "Res", (), {"returncode": 0, "stdout": '{"key":"k1","fingerprint":"0123456789abcdef"}', "stderr": ""}
                )()
                with open(os.path.join(home, "projects"), "w", encoding="utf-8") as f:
                    f.write("user-file")
                self.assertEqual(init_mod.bootstrap_yori_daemon(cfg, "host-key-1", fake_bin), ("k1", "0123456789abcdef"))
                os.unlink(os.path.join(home, "projects"))
                os.symlink("/workspace/deleted-mount", os.path.join(home, "projects"))
                self.assertEqual(init_mod.bootstrap_yori_daemon(cfg, "host-key-1", fake_bin), ("k1", "0123456789abcdef"))
            finally:
                init_mod.YORI_HOME, init_mod.SEED_DIR, init_mod.pwd.getpwnam, init_mod.run_as_yori = orig_home, orig_seed, orig_pwd, orig_run
                init_mod.reconcile_managed_host_key = orig_reconcile

    def test_stage_and_publish_aborts_when_deadline_expires_before_publish(self):
        import time
        import yori_sandbox_clone as clone_mod

        with tempfile.TemporaryDirectory() as tmp:
            dest = os.path.join(tmp, "late-proj")
            def populate(staging_fd: int) -> str | None:
                os.mkdir("project", 0o755, dir_fd=staging_fd)
                fd = os.open("project/a.txt", os.O_WRONLY | os.O_CREAT, 0o644, dir_fd=staging_fd)
                os.close(fd)
                return None

            res = clone_mod._stage_and_publish(dest, None, "copy", populate, deadline=time.monotonic() - 1.0)
            self.assertFalse(res["ok"], f"expired deadline must abort publish, got: {res}")
            self.assertIn("timed out", res["error"])
            self.assertFalse(os.path.exists(dest))

    def test_network_and_rosetta_diagnostics_bound_dhcp_and_verify_binfmt(self):
        import subprocess
        import yori_sandbox_config as guest_cfg

        # Bounded DHCP timeout and non-zero exit must surface clear diagnostics.
        def timeout_runner(cmd, **kw):
            if cmd[0] == "dhclient":
                raise subprocess.TimeoutExpired(cmd, kw.get("timeout", 15.0))
            return type("R", (), {"returncode": 0, "stdout": "", "stderr": ""})()

        err = guest_cfg.configure_network_sync(
            "full",
            guest_cfg.NetEnv(
                runner=timeout_runner,
                which=lambda name: "/sbin/dhclient" if name == "dhclient" else None,
                eth0_exists=lambda: True,
                dhcp_timeout_secs=10.0,
            ),
        )
        self.assertIsNotNone(err)
        self.assertIn("timed out", err)

        def fail_runner(cmd, **kw):
            rc = 1 if cmd[0] == "udhcpc" else 0
            return type("R", (), {"returncode": rc, "stdout": "", "stderr": "no lease"})()

        err2 = guest_cfg.configure_network_sync(
            "full",
            guest_cfg.NetEnv(
                runner=fail_runner,
                which=lambda name: "/sbin/udhcpc" if name == "udhcpc" else None,
                eth0_exists=lambda: True,
            ),
        )
        self.assertIsNotNone(err2)
        self.assertIn("no lease", err2)

        # GuestDiagnostics must live-push async DHCP completion to attached sender.
        diag = guest_cfg.GuestDiagnostics()
        pushed = []
        initial = diag.attach_sender(pushed.append)
        self.assertEqual(initial, {})
        diag.set_network_warning(err)
        self.assertEqual(len(pushed), 1)
        self.assertEqual(pushed[0]["network_warning"], err)

        # Rosetta setup must report failure if mount or binfmt registration fails.
        ok, warn = guest_cfg.setup_rosetta_guest(True, lambda *_a: False, lambda _m: None)
        self.assertFalse(ok)
        self.assertIn("could not mount", warn)
        with tempfile.TemporaryDirectory() as tmp:
            ros_bin = os.path.join(tmp, "rosetta")
            with open(ros_bin, "w", encoding="utf-8") as f:
                f.write("bin")
            binfmt = os.path.join(tmp, "binfmt")
            os.makedirs(binfmt)
            ok2, warn2 = guest_cfg.setup_rosetta_guest(
                True, lambda *_a: True, lambda _m: None, rosetta_bin=ros_bin, binfmt_dir=binfmt
            )
            self.assertFalse(ok2)
            self.assertIn("register is unavailable", warn2)
            with open(os.path.join(binfmt, "rosetta"), "w", encoding="utf-8") as f:
                f.write("enabled\n")
            ok3, warn3 = guest_cfg.setup_rosetta_guest(
                True, lambda *_a: True, lambda _m: None, rosetta_bin=ros_bin, binfmt_dir=binfmt
            )
            self.assertEqual((ok3, warn3), (True, None))

        # Standalone import of yori_sandbox_git must succeed without circular ImportError.
        guest_dir = os.path.dirname(os.path.abspath(__file__))
        imp = subprocess.run(
            [sys.executable, "-B", "-c", "import yori_sandbox_git, yori_sandbox_clone"],
            cwd=guest_dir,
            capture_output=True,
            text=True,
        )
        self.assertEqual(imp.returncode, 0, f"standalone import failed: {imp.stderr}")

        # Tracked host commands must increment _active_children so PID-1 reaper skips them.
        init_mod = load_init_module()
        seen_active = []
        orig_run = init_mod.subprocess.run
        try:
            def fake_run(cmd, **kw):
                with init_mod._child_lock:
                    seen_active.append(init_mod._active_children)
                return type("R", (), {"returncode": 0, "stdout": "", "stderr": ""})()

            init_mod.subprocess.run = fake_run
            init_mod.run_tracked_host_cmd(["true"])
        finally:
            init_mod.subprocess.run = orig_run
        self.assertEqual(seen_active, [1])
        with init_mod._child_lock:
            self.assertEqual(init_mod._active_children, 0)

    def test_guest_clone_errors_and_control_replies_stay_bounded(self):
        init_mod = load_init_module()
        # Huge child stderr must be capped during capture without deadlocking the child.
        proc = init_mod.subprocess.Popen(
            [sys.executable, "-c", "import sys; sys.stderr.write('E' * 200_000); sys.exit(1)"],
            stdout=init_mod.subprocess.PIPE,
            stderr=init_mod.subprocess.PIPE,
            text=False,
        )
        res = init_mod._communicate_bounded(proc, ["noisy"], 5.0, {})
        self.assertEqual(res.returncode, 1)
        self.assertLessEqual(len(res.stderr.encode("utf-8")), init_mod.MAX_CAPTURE_ERR)

        # _safe_text and _encode_control_line must stay strictly within control protocol limits.
        huge = "\x00" * 100_000 + "err" * 30_000
        safe = init_mod.vsock._safe_text(huge)
        self.assertLessEqual(len(safe.encode("utf-8")), 4096)
        encoded = init_mod.vsock._encode_control_line({"ok": False, "error": huge})
        self.assertLessEqual(len(encoded), init_mod.vsock.MAX_CONTROL_LINE_BYTES)
        parsed = init_mod.json.loads(encoded.decode("utf-8"))
        self.assertFalse(parsed["ok"])
        self.assertTrue(parsed["error"])

        # Non-streamed stdout overflow must fail closed instead of silently truncating.
        over = init_mod.subprocess.Popen(
            [sys.executable, "-c", "import sys; sys.stdout.write('A' * 1_200_000)"],
            stdout=init_mod.subprocess.PIPE,
            stderr=init_mod.subprocess.PIPE,
            text=False,
        )
        over_res = init_mod._communicate_bounded(over, ["over"], 5.0, {})
        self.assertNotEqual(over_res.returncode, 0)
        self.assertIn("exceeds", over_res.stderr)

        # Streaming git for-each-ref must preserve every branch even when output exceeds MAX_CAPTURE_OUT.
        with tempfile.TemporaryDirectory() as tmp:
            src, dst = os.path.join(tmp, "src"), os.path.join(tmp, "dst")
            bundle = os.path.join(tmp, "repo.bundle")
            os.makedirs(src)
            git = lambda *a: init_mod.subprocess.run(["git", "-C", src, *a], check=True, capture_output=True)
            git("init", "-q")
            git("config", "user.email", "t@e")
            git("config", "user.name", "T")
            with open(os.path.join(src, "f.txt"), "w", encoding="utf-8") as f:
                f.write("ok\n")
            git("add", "f.txt")
            git("commit", "-q", "-m", "init")
            head = git("rev-parse", "HEAD").stdout.decode().strip()
            upd = "".join(f"create refs/heads/branch-long-name-{i:04d}-{'x'*40} {head}\n" for i in range(120))
            init_mod.subprocess.run(["git", "-C", src, "update-ref", "--stdin"], input=upd.encode(), check=True)
            git("bundle", "create", bundle, "--all")

            orig_cap = init_mod.MAX_CAPTURE_OUT
            init_mod.MAX_CAPTURE_OUT = 1024
            try:
                def run_local(cmd, capture=False, timeout=None, opts=None):
                    o = opts or {}
                    cwd_fd = o.get("cwd_fd")
                    p = init_mod.subprocess.Popen(
                        init_mod._wrap_child_exec(cmd, cwd_fd, o.get("fsize_limit")),
                        stdin=init_mod.subprocess.PIPE if o.get("input_bytes") is not None else None,
                        stdout=init_mod.subprocess.PIPE,
                        stderr=init_mod.subprocess.PIPE,
                        text=False,
                        pass_fds=(cwd_fd,) if cwd_fd is not None else (),
                    )
                    return init_mod._communicate_bounded(p, cmd, timeout, o)

                reply = init_mod.vsock._clone_git_bundle(bundle, dst, run_local)
            finally:
                init_mod.MAX_CAPTURE_OUT = orig_cap
            self.assertTrue(reply["ok"], f"clone with >MAX_CAPTURE_OUT refs failed: {reply}")
            got = init_mod.subprocess.run(
                ["git", "-C", dst, "for-each-ref", "--format=%(refname:short)", "refs/heads"],
                check=True,
                capture_output=True,
                text=True,
            ).stdout.splitlines()
            self.assertGreaterEqual(len(got), 121, f"expected all 120+ branches preserved, got {len(got)}")

    def test_staged_clone_cache_and_archive_stay_private_0700_0600(self):
        init_mod = load_init_module()
        with tempfile.TemporaryDirectory() as tmp:
            cache_dir = os.path.join(tmp, "clone-cache")
            orig_cache = init_mod.vsock.CLONE_CACHE_DIR
            init_mod.vsock.CLONE_CACHE_DIR = cache_dir
            try:
                class FakeSock:
                    def settimeout(self, _t): pass
                    def recv(self, _n): return b""
                tmp_path, _ = init_mod.vsock.stream_to_disk(FakeSock(), b"secret-archive", 14, False)
                self.assertEqual(os.stat(cache_dir).st_mode & 0o777, 0o700)
                self.assertEqual(os.stat(tmp_path).st_mode & 0o777, 0o600)
                # handle_clone_project must keep staged archive 0600 (never 0644).
                os.chmod(tmp_path, 0o644)
                rt = init_mod.vsock.ControlRuntime(
                    shutdown_event=init_mod.threading.Event(),
                    yori_user=init_mod.pwd.getpwuid(os.getuid()).pw_name,
                    run_as_yori=lambda *_a, **_kw: None,
                    log=lambda _m: None,
                )
                seen_mode = []
                def fake_git(path, _dest, _run, opts=None):
                    seen_mode.append(os.stat(path).st_mode & 0o777)
                    return {"ok": True}
                init_mod.vsock.handle_clone_project({"project_name": "proj", "is_git": True}, tmp_path, rt, fake_git)
                self.assertEqual(seen_mode, [0o600])
            finally:
                init_mod.vsock.CLONE_CACHE_DIR = orig_cache


if __name__ == "__main__":
    unittest.main()
