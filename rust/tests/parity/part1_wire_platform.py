#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Differential parity tests comparing Rust `shiraz-platform` against Python reference modules."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

TESTS_DIR = Path(__file__).resolve().parent
RUST_ROOT = TESTS_DIR.parent.parent
REPO_ROOT = RUST_ROOT.parent
SRC_DIR = REPO_ROOT / "src"
PY_TESTS_DIR = REPO_ROOT / "tests"

for p in (str(SRC_DIR), str(PY_TESTS_DIR)):
    if p not in sys.path:
        sys.path.insert(0, p)

from shiraz import (  # noqa: E402
    architecture,
    host_layout,
    launch_settings,
    nix_env,
    platform_paths,
    spectre_daemon,
    warm_pool,
)
from shiraz.apk import FormatError  # noqa: E402
from shiraz.package_registry import PackageRegistry  # noqa: E402


class PlatformParityTests(unittest.TestCase):
    proc = None

    @classmethod
    def setUpClass(cls) -> None:
        build = subprocess.run(
            [
                "cargo",
                "build",
                "--manifest-path",
                str(RUST_ROOT / "Cargo.toml"),
                "-p",
                "shiraz-platform",
                "--example",
                "platform_parity",
            ],
            cwd=str(RUST_ROOT),
            capture_output=True,
            text=True,
            check=False,
        )
        if build.returncode != 0:
            raise RuntimeError(f"Failed to build platform_parity example:\n{build.stderr}")
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(RUST_ROOT / "target")))
        exe_name = "platform_parity.exe" if os.name == "nt" else "platform_parity"
        exe = target_dir / "debug" / "examples" / exe_name
        if not exe.is_file():
            raise RuntimeError(f"Missing platform_parity binary at {exe}")
        cls.proc = subprocess.Popen(
            [str(exe)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            cwd=str(RUST_ROOT),
        )

    @classmethod
    def tearDownClass(cls) -> None:
        if cls.proc is not None:
            try:
                if cls.proc.stdin:
                    cls.proc.stdin.close()
                cls.proc.wait(timeout=5)
            except Exception:
                cls.proc.kill()
                cls.proc.wait(timeout=5)

    def call(self, payload: dict) -> dict:
        assert (
            self.proc is not None and self.proc.stdin is not None and self.proc.stdout is not None
        )
        self.proc.stdin.write(json.dumps(payload, allow_nan=False) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            err = self.proc.stderr.read() if self.proc.stderr else ""
            self.fail(f"platform_parity exited prematurely: {err}")
        return json.loads(line)

    def test_paths_and_naming_parity(self):
        for system in ("Linux", "Darwin", "Windows", "MSYS_NT-10.0"):
            for stem in ("shiraz-video", "shiraz-preview", "shiraz-preview.exe"):
                rs = self.call({"op": "paths_naming", "stem": stem, "system": system})
                self.assertTrue(rs["ok"], rs)
                self.assertEqual(
                    rs["shared_library_name"],
                    platform_paths.shared_library_name(stem, system),
                )
                self.assertEqual(
                    rs["host_shared_library_name"],
                    platform_paths.host_shared_library_name(stem, system),
                )
                self.assertEqual(
                    rs["executable_name"],
                    platform_paths.executable_name(stem, system),
                )

        for bad_stem in ("", "a/b", "a\\b"):
            with self.assertRaises(ValueError):
                platform_paths.shared_library_name(bad_stem, "Linux")
            self.assertFalse(
                self.call({"op": "paths_naming", "stem": bad_stem, "system": "Linux"})["ok"]
            )
        with self.assertRaises(ValueError):
            platform_paths.host_os("Plan9")
        self.assertFalse(self.call({"op": "paths_naming", "stem": "ok", "system": "Plan9"})["ok"])

        cases = [
            ("Linux", {"HOME": "/home/alice"}, "net.osmand.plus"),
            (
                "Linux",
                {
                    "HOME": "/home/alice",
                    "XDG_DATA_HOME": "/srv/data",
                    "SHIRAZ_HOST_XDG_CACHE_HOME": "/srv/cache",
                },
                "org.foss.app_1",
            ),
            ("Linux", {"HOME": "/home/alice", "XDG_DATA_HOME": "relative/dir"}, "net.osmand.plus"),
            ("Darwin", {"HOME": "/Users/alice"}, "net.osmand.plus"),
            (
                "Darwin",
                {"HOME": "/Users/alice", "SHIRAZ_HOST_XDG_DATA_HOME": "/tmp/shiraz-test"},
                "net.osmand.plus",
            ),
            (
                "Windows",
                {
                    "LOCALAPPDATA": r"C:\Users\Alice\AppData\Local",
                    "APPDATA": r"C:\Users\Alice\AppData\Roaming",
                    "USERPROFILE": r"C:\Users\Alice",
                },
                "net.osmand.plus",
            ),
            ("Windows", {"USERPROFILE": r"C:\Users\Bob"}, "net.osmand.plus"),
            ("Windows", {"HOMEDRIVE": "D:", "HOMEPATH": r"\Users\Carol"}, "net.osmand.plus"),
            (
                "Windows",
                {"XDG_DATA_HOME": r"relative\dir", "USERPROFILE": r"C:\Users\Bob"},
                "net.osmand.plus",
            ),
        ]
        for system, env, pkg in cases:
            rs = self.call({"op": "paths_dirs", "env": env, "system": system, "package": pkg})
            self.assertTrue(rs["ok"], f"{system} {env} -> {rs}")
            self.assertEqual(rs["data_home"], str(platform_paths.data_home(env, system)))
            self.assertEqual(rs["cache_home"], str(platform_paths.cache_home(env, system)))
            self.assertEqual(rs["config_home"], str(platform_paths.config_home(env, system)))
            self.assertEqual(rs["state_home"], str(platform_paths.state_home(env, system)))
            self.assertEqual(rs["app_data_dir"], str(platform_paths.app_data_dir(pkg, env, system)))
            self.assertEqual(
                rs["app_cache_dir"], str(platform_paths.app_cache_dir(pkg, env, system))
            )

        for bad_pkg in ("", "noperiod", "../escape", "com.example/evil"):
            with self.assertRaises(ValueError):
                platform_paths.app_data_dir(bad_pkg, {"HOME": "/Users/alice"}, "Darwin")
            self.assertFalse(
                self.call(
                    {
                        "op": "paths_dirs",
                        "env": {"HOME": "/Users/alice"},
                        "system": "Darwin",
                        "package": bad_pkg,
                    }
                )["ok"]
            )

        with tempfile.TemporaryDirectory() as tmp:
            for env in (
                {"HOME": tmp, "XDG_RUNTIME_DIR": str(Path(tmp) / "rt")},
                {"HOME": tmp},
            ):
                rs = self.call({"op": "paths_daemon_xdg", "env": env})
                self.assertTrue(rs["ok"], rs)
                self.assertEqual(rs["xdg_config_home"], str(spectre_daemon.xdg_config_home(env)))
                self.assertEqual(rs["xdg_data_home"], str(spectre_daemon.xdg_data_home(env)))
                self.assertEqual(rs["xdg_cache_home"], str(spectre_daemon.xdg_cache_home(env)))
                self.assertEqual(rs["xdg_runtime_dir"], str(spectre_daemon.xdg_runtime_dir(env)))
                self.assertEqual(
                    rs["default_registry_dir"], str(spectre_daemon.default_registry_dir(env))
                )
                self.assertEqual(rs["runtime_dir"], str(spectre_daemon.runtime_dir(env)))
                self.assertEqual(
                    rs["control_socket_path"], str(spectre_daemon.control_socket_path(env))
                )
                self.assertEqual(rs["status_json_path"], str(spectre_daemon.status_json_path(env)))

    def test_darwin_socket_directory_parity(self):
        with tempfile.TemporaryDirectory() as tmp:
            t = Path(tmp).resolve()
            parent_dir = t / "dir1"
            real_root = parent_dir / ("checkout" * 10)
            (real_root / "a" / "b").mkdir(parents=True)
            elsewhere = t / "elsewhere" / "deep"
            elsewhere.mkdir(parents=True)
            (real_root / "a" / "b_link").symlink_to(elsewhere, target_is_directory=True)

            alias = t / "s"
            alias.symlink_to(real_root, target_is_directory=True)

            dangling = t / "dangling"
            dangling.symlink_to(t / "no_such_dir" / "nested")

            loop_a = t / "loop_a"
            loop_b = t / "loop_b"
            loop_a.symlink_to(loop_b)
            loop_b.symlink_to(loop_a)

            for p in [
                str(alias / "nonexistent" / ".." / "sub"),
                str(alias / "a" / "b" / ".." / ".." / "sub"),
                str(alias / "nonexistent" / ".." / ".." / "sub"),
                str(alias / "a" / "b_link" / ".." / ".." / "sub"),
                str(dangling),
                str(dangling / ".." / "sub"),
                str(loop_a),
                str(loop_a / "sub"),
                "/../../foo",
                "/..",
                "/.",
            ]:
                rs_res = self.call({"op": "paths_resolve_non_strict", "path": p})
                self.assertTrue(rs_res["ok"], rs_res)
                # Python 3.12 Path.resolve adds a stat that raises on a loop.
                # Compare the documented non-strict POSIX result for every input.
                self.assertEqual(rs_res["path"], os.path.realpath(p, strict=False), p)

            for root, uid in [
                ("/shiraz", None),
                ("/" + "x" * 200, 501),
                ("/" + "x" * 54, None),
                ("/" + "x" * 55, None),
                ("/tmp/" + "د" * 40, None),
                ("/" + "a" * 100, 501),
                ("/" + "a" * 100, 502),
                (str(real_root), None),
                (str(alias), None),
                (str(alias / "nonexistent" / ".." / "sub"), None),
                (str(alias / "a" / "b" / ".." / ".." / "sub"), None),
                (str(alias / "nonexistent" / ".." / ".." / "sub"), None),
                ("/../../foo", None),
                ("/..", None),
            ]:
                if uid is None:
                    py = str(host_layout.darwin_socket_directory(root))
                    rs = self.call({"op": "paths_darwin_socket_dir", "root": root})
                else:
                    with mock.patch("shiraz.host_layout.os.getuid", return_value=uid):
                        py = str(host_layout.darwin_socket_directory(root))
                    rs = self.call({"op": "paths_darwin_socket_dir", "root": root, "uid": uid})
                self.assertTrue(rs["ok"], rs)
                self.assertEqual(rs["path"], py, root)

    def test_embed_host_lstat_parity(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            embed_dir = root / "embed"
            embed_dir.mkdir(mode=0o700)
            os.chmod(embed_dir, 0o700)
            inp = embed_dir / "input"
            frm = embed_dir / "frame"
            inp.write_bytes(b"in")
            frm.write_bytes(b"fr")
            os.chmod(inp, 0o600)
            os.chmod(frm, 0o600)

            ok_pair = {"input": str(inp), "frame": str(frm)}
            self.assertEqual(
                launch_settings.normalize_settings({"embed": ok_pair})["embed"], ok_pair
            )
            self.assertTrue(self.call({"op": "paths_embed_host", **ok_pair})["ok"])

            # Bad dir mode 0o755
            os.chmod(embed_dir, 0o755)
            with self.assertRaises(FormatError):
                launch_settings.normalize_settings({"embed": ok_pair})
            self.assertFalse(self.call({"op": "paths_embed_host", **ok_pair})["ok"])

            # Sticky dir mode 0o1700
            os.chmod(embed_dir, 0o1700)
            with self.assertRaises(FormatError):
                launch_settings.normalize_settings({"embed": ok_pair})
            self.assertFalse(self.call({"op": "paths_embed_host", **ok_pair})["ok"])
            os.chmod(embed_dir, 0o700)

            # Bad file mode 0o644
            os.chmod(frm, 0o644)
            with self.assertRaises(FormatError):
                launch_settings.normalize_settings({"embed": ok_pair})
            self.assertFalse(self.call({"op": "paths_embed_host", **ok_pair})["ok"])
            os.chmod(frm, 0o600)

            # Hardlink nlink == 2
            hard = embed_dir / "hard"
            os.link(inp, hard)
            with self.assertRaises(FormatError):
                launch_settings.normalize_settings({"embed": ok_pair})
            self.assertFalse(self.call({"op": "paths_embed_host", **ok_pair})["ok"])
            hard.unlink()

            # Symlinked parent
            sym_dir = root / "sym_dir"
            sym_dir.symlink_to(embed_dir)
            sym_parent_pair = {"input": str(sym_dir / "input"), "frame": str(sym_dir / "frame")}
            with self.assertRaises(FormatError):
                launch_settings.normalize_settings({"embed": sym_parent_pair})
            self.assertFalse(self.call({"op": "paths_embed_host", **sym_parent_pair})["ok"])

            # Symlinked file
            sym_file = embed_dir / "sym_frame"
            sym_file.symlink_to(frm)
            sym_file_pair = {"input": str(inp), "frame": str(sym_file)}
            with self.assertRaises(FormatError):
                launch_settings.normalize_settings({"embed": sym_file_pair})
            self.assertFalse(self.call({"op": "paths_embed_host", **sym_file_pair})["ok"])

            # Missing file
            missing_pair = {"input": str(inp), "frame": str(embed_dir / "missing")}
            with self.assertRaises(FormatError):
                launch_settings.normalize_settings({"embed": missing_pair})
            self.assertFalse(self.call({"op": "paths_embed_host", **missing_pair})["ok"])

    def test_abi_and_host_layout_parity(self):
        live_rs = self.call({"op": "abi_host", "p_align": 4096})
        self.assertTrue(live_rs["ok"], live_rs)
        self.assertEqual(live_rs["host_page_size"], architecture.host_page_size())
        self.assertEqual(live_rs["copy_load"], architecture.elf_needs_copy_load(4096))

        for system, machine, abis, p_align, tree in [
            ("Darwin", "arm64", ["arm64-v8a"], 4096, None),
            ("Darwin", "arm64", ["arm64-v8a"], 16384, "/opt/aosp"),
            ("Windows", "AMD64", ["x86_64"], 4096, None),
            ("Linux", "aarch64", ["arm64-v8a", "x86_64"], 4096, "/src/art"),
            ("Linux", "riscv64", ["arm64-v8a"], 0, None),
        ]:
            rs = self.call(
                {
                    "op": "abi_host",
                    "system": system,
                    "machine": machine,
                    "abis": abis,
                    "p_align": p_align,
                    "tree": tree,
                }
            )
            self.assertTrue(rs["ok"], rs)
            ps = architecture.host_page_size(system, machine)
            self.assertEqual(rs["native_abi"], architecture.native_abi(machine))
            self.assertEqual(
                rs["supports_native_abis"],
                architecture.supports_native_abis(abis, machine),
            )
            self.assertEqual(rs["host_page_size"], ps)
            self.assertEqual(rs["copy_load"], architecture.elf_needs_copy_load(p_align, ps))
            self.assertEqual(rs["host_tag"], host_layout.host_tag(system))
            self.assertEqual(rs["host_out_dir"], str(host_layout.host_out_dir(tree, system)))

    def test_lock_and_atomic_parity(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            reg_dir = root / "registry"
            reg = PackageRegistry(reg_dir)
            leases_dir = reg_dir / "leases"
            pkg = "com.example.crosslock"

            # 1. ensure_private_dir rejects world-readable & symlink
            pub_dir = root / "public_dir"
            pub_dir.mkdir()
            os.chmod(pub_dir, 0o755)
            self.assertFalse(
                self.call({"op": "lock_ensure_private_dir", "path": str(pub_dir)})["ok"]
            )
            sym_dir = root / "sym_dir"
            sym_dir.symlink_to(reg_dir)
            self.assertFalse(
                self.call({"op": "lock_ensure_private_dir", "path": str(sym_dir)})["ok"]
            )

            # 2. Cross-language flock: Python holds Exclusive -> Rust gets LockBusy
            with reg._generation_lock(pkg, exclusive=True):
                rs_sh = self.call(
                    {
                        "op": "lock_generation_acquire",
                        "leases_dir": str(leases_dir),
                        "package": pkg,
                        "exclusive": False,
                    }
                )
                self.assertFalse(rs_sh["ok"])
                self.assertTrue(rs_sh.get("busy"))
                rs_ex = self.call(
                    {
                        "op": "lock_generation_acquire",
                        "leases_dir": str(leases_dir),
                        "package": pkg,
                        "exclusive": True,
                    }
                )
                self.assertFalse(rs_ex["ok"])
                self.assertTrue(rs_ex.get("busy"))

            # 3. Cross-language flock: Rust holds Exclusive -> Python gets FormatError
            rs_hold = self.call(
                {
                    "op": "lock_generation_acquire",
                    "leases_dir": str(leases_dir),
                    "package": pkg,
                    "exclusive": True,
                }
            )
            self.assertTrue(rs_hold["ok"], rs_hold)
            lock_id = rs_hold["id"]
            with self.assertRaises(FormatError):
                with reg._generation_lock(pkg, exclusive=False):
                    pass

            # 4. Rust downgrades Exclusive -> Shared -> Python Shared succeeds, Python Exclusive fails
            self.assertTrue(
                self.call({"op": "lock_generation_relock", "id": lock_id, "exclusive": False})["ok"]
            )
            with reg._generation_lock(pkg, exclusive=False):
                pass
            with self.assertRaises(FormatError):
                with reg._generation_lock(pkg, exclusive=True):
                    pass

            # 5. Rust releases -> Python Exclusive succeeds
            self.assertTrue(self.call({"op": "lock_generation_release", "id": lock_id})["ok"])
            with reg._generation_lock(pkg, exclusive=True):
                pass

            # 6. Atomic write private & atomic symlink
            a = root / "a.txt"
            b = root / "b.txt"
            self.assertTrue(
                self.call({"op": "lock_atomic", "path": str(a), "text": "alpha", "private": True})[
                    "ok"
                ]
            )
            self.assertTrue(
                self.call({"op": "lock_atomic", "path": str(b), "text": "beta", "private": True})[
                    "ok"
                ]
            )
            self.assertEqual(a.stat().st_mode & 0o777, 0o600)
            self.assertEqual(a.read_text(encoding="utf-8"), "alpha")
            link = root / "current"
            self.assertTrue(
                self.call({"op": "lock_atomic", "path": str(link), "symlink_target": str(a)})["ok"]
            )
            self.assertEqual(link.read_text(encoding="utf-8"), "alpha")
            self.assertTrue(
                self.call({"op": "lock_atomic", "path": str(link), "symlink_target": str(b)})["ok"]
            )
            self.assertEqual(link.read_text(encoding="utf-8"), "beta")

    def test_nix_env_parity(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "root"
            (root / "bin").mkdir(parents=True)
            (root / ".local/lib-nix").mkdir(parents=True)
            loader_script = Path(tmp) / "ld-script.so.1"
            loader_live = Path(tmp) / "ld-linux-aarch64.so.1"
            loader_script.write_bytes(b"\x7fELF")
            loader_live.write_bytes(b"\x7fELF")
            nix_lib = Path(tmp) / "nix-lib"
            nix_lib.mkdir()
            store = Path(tmp) / "nix_store"
            glvnd = store / "abc-aarch64-unknown-linux-gnu-libglvnd-1.0/lib"
            glvnd.mkdir(parents=True)
            (glvnd / "libEGL.so.1").write_bytes(b"elf")
            maps_file = Path(tmp) / "maps"
            maps_file.write_text(
                f"7f000000-7f001000 r-xp 00000000 00:01 123  {loader_live}\n",
                encoding="utf-8",
            )
            etc_nixos = Path(tmp) / "NIXOS"
            etc_nixos.write_text("", encoding="utf-8")

            (root / "bin/_shiraz-env.sh").write_text(
                f'export SHIRAZ_RUNTIME_LOADER="{loader_script}"\n'
                f'export SHIRAZ_PREPEND_LIBRARY_PATH="{nix_lib}"\n'
                'export SHIRAZ_LOCAL_LIB_DIR="$ROOT/.local/lib-nix"\n'
                'export IGNORED="${FOO:-bar}"\n',
                encoding="utf-8",
            )

            py_target: dict = {}
            with (
                mock.patch.object(nix_env, "_is_nixos_stub_ld", return_value=True),
                mock.patch.object(
                    nix_env, "_live_loader_from_proc_maps", return_value=str(loader_live)
                ),
                mock.patch("shiraz.nix_env.platform.machine", return_value="aarch64"),
            ):
                nix_env.ensure_nix_runtime_env(py_target, root=root)

            rs = self.call(
                {
                    "op": "nix_env_defaults",
                    "root": str(root),
                    "env": {},
                    "machine": "aarch64",
                    "proc_maps_path": str(maps_file),
                    "etc_nixos_path": str(etc_nixos),
                    "nix_store_path": str(store),
                    "opengl_driver_dir": str(Path(tmp) / "no-gl"),
                    "system_sw_lib_dir": str(Path(tmp) / "no-sw"),
                    "egl_vendor_json": str(Path(tmp) / "no-egl.json"),
                }
            )
            self.assertTrue(rs["ok"], rs)
            rs_env = rs["env"]
            self.assertEqual(rs_env["SHIRAZ_RUNTIME_LOADER"], py_target["SHIRAZ_RUNTIME_LOADER"])
            self.assertEqual(rs_env["SHIRAZ_LOCAL_LIB_DIR"], py_target["SHIRAZ_LOCAL_LIB_DIR"])
            self.assertEqual(rs_env["SHIRAZ_FAST_INSPECT"], py_target["SHIRAZ_FAST_INSPECT"])
            self.assertEqual(
                rs_env["SHIRAZ_CACHE_NATIVE_LIBS"], py_target["SHIRAZ_CACHE_NATIVE_LIBS"]
            )
            self.assertEqual(
                rs_env["SHIRAZ_HOST_SDL_RENDER_DRIVER"],
                py_target["SHIRAZ_HOST_SDL_RENDER_DRIVER"],
            )
            self.assertIn(str(nix_lib), rs_env["SHIRAZ_PREPEND_LIBRARY_PATH"])
            self.assertIn(str(glvnd), rs_env["SHIRAZ_PREPEND_LIBRARY_PATH"])
            self.assertNotIn("IGNORED", rs_env)

            # Fast path no-op when loader exists and SHIRAZ_PREPEND_LIBRARY_PATH is non-empty
            fast_env = {
                "SHIRAZ_RUNTIME_LOADER": str(loader_script),
                "SHIRAZ_PREPEND_LIBRARY_PATH": str(nix_lib),
            }
            rs_fast = self.call(
                {
                    "op": "nix_env_defaults",
                    "root": str(root),
                    "env": fast_env,
                    "machine": "aarch64",
                    "proc_maps_path": str(maps_file),
                    "etc_nixos_path": str(etc_nixos),
                    "nix_store_path": str(store),
                }
            )
            self.assertEqual(rs_fast["env"], fast_env)

            # Unclosed quote regex parity in _shiraz-env.sh
            unclosed_root = Path(tmp) / "unclosed_root"
            (unclosed_root / "bin").mkdir(parents=True)
            (unclosed_root / "bin/_shiraz-env.sh").write_text(
                'export UNCLOSED_DQ="abc\n'
                "export UNCLOSED_SQ='xyz def\n"
                'export UNCLOSED_HASH="abc#comment\n'
                'export CLOSED_DQ="a b c" # comment\n'
                'export IGNORED="${FOO:-bar}"\n',
                encoding="utf-8",
            )
            py_parsed = nix_env._parse_shiraz_env_script(unclosed_root)
            rs_parsed = self.call({"op": "nix_env_parse_script", "root": str(unclosed_root)})
            self.assertTrue(rs_parsed["ok"], rs_parsed)
            self.assertEqual(rs_parsed["parsed"], py_parsed)

    def test_perf_boost_parity(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            het = base / "het"
            for i in range(4):
                p = het / f"cpu{i}/cpufreq"
                p.mkdir(parents=True)
                (p / "cpuinfo_max_freq").write_text("1766400\n")
            for i in range(4, 8):
                p = het / f"cpu{i}/cpufreq"
                p.mkdir(parents=True)
                (p / "scaling_max_freq").write_text("2649600\n")

            py_het = list(warm_pool.detect_big_cpus(het))
            rs_het = self.call({"op": "perf_detect_big_cpus", "cpu_root": str(het)})
            self.assertEqual(rs_het["cpus"], py_het)

            hom = base / "hom"
            for i in range(4):
                p = hom / f"cpu{i}/cpufreq"
                p.mkdir(parents=True)
                (p / "cpuinfo_max_freq").write_text("3000000\n")
            py_hom = list(warm_pool.detect_big_cpus(hom))
            rs_hom = self.call({"op": "perf_detect_big_cpus", "cpu_root": str(hom)})
            self.assertEqual(rs_hom["cpus"], py_hom)

            # Live boost_process_big_cores parity on current host
            # Compare from the same initial CPU mask. On big.LITTLE the
            # second call otherwise sees the first call's temporary affinity.
            initial = os.sched_getaffinity(0) if hasattr(os, "sched_getaffinity") else None
            py_boost = warm_pool.boost_process_big_cores(os.getpid(), duration=0.05)
            if initial is not None:
                deadline = time.monotonic() + 2.0
                while os.sched_getaffinity(0) != initial and time.monotonic() < deadline:
                    time.sleep(0.01)
                self.assertEqual(os.sched_getaffinity(0), initial)
            rs_boost = self.call(
                {"op": "perf_boost_big_cores", "pid": os.getpid(), "duration_ms": 50}
            )
            self.assertEqual(rs_boost["boosted"], py_boost)
            time.sleep(0.08)

            # Synthetic devfreq GPU boost parity + generation guard
            devfreq = base / "devfreq"
            gpu = devfreq / "5000000.qcom,kgsl-3d0-gpu"
            gpu.mkdir(parents=True)
            min_p = gpu / "min_freq"
            max_p = gpu / "max_freq"
            min_p.write_text("180000000\n")
            max_p.write_text("710000000\n")

            r1 = self.call(
                {"op": "perf_boost_gpu", "devfreq_root": str(devfreq), "duration_ms": 90}
            )
            self.assertTrue(r1["boosted"])
            self.assertEqual(min_p.read_text().strip(), "710000000")
            time.sleep(0.03)
            r2 = self.call(
                {"op": "perf_boost_gpu", "devfreq_root": str(devfreq), "duration_ms": 130}
            )
            self.assertTrue(r2["boosted"])
            time.sleep(0.08)
            self.assertEqual(min_p.read_text().strip(), "710000000")
            time.sleep(0.10)
            self.assertEqual(min_p.read_text().strip(), "180000000")


if __name__ == "__main__":
    unittest.main()
