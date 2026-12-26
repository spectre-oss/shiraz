#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Differential parity tests comparing Rust `shiraz-aot` & `shiraz-desktop` against Python."""

import hashlib
import json
import os
from pathlib import Path
import plistlib
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import zlib

TESTS_DIR = Path(__file__).resolve().parent
RUST_ROOT = TESTS_DIR.parent.parent
REPO_ROOT = RUST_ROOT.parent
SRC_DIR = REPO_ROOT / "src"
PY_TESTS_DIR = REPO_ROOT / "tests"
E2E_DIR = RUST_ROOT / "tests"

# Resolve the in-tree reference modules before importing them.
for p in (str(SRC_DIR), str(PY_TESTS_DIR), str(RUST_ROOT)):
    if p not in sys.path:
        sys.path.insert(0, p)

from shiraz import aot_cache, darwin_app, desktop_install, spectre_daemon  # noqa: E402
from shiraz.runtime import BUNDLED_FONTS, JARS  # noqa: E402
from tests.e2e import fixtures  # noqa: E402


class _ParityClient:
    def __init__(self, crate: str, example: str) -> None:
        self.crate = crate
        self.example = example
        self.proc = None

    def start(self) -> None:
        build = subprocess.run(
            [
                "cargo",
                "build",
                "--manifest-path",
                str(RUST_ROOT / "Cargo.toml"),
                "-p",
                self.crate,
                "--example",
                self.example,
            ],
            cwd=str(RUST_ROOT),
            capture_output=True,
            text=True,
            check=False,
        )
        if build.returncode != 0:
            raise RuntimeError(f"Failed to build {self.example} example:\n{build.stderr}")
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(RUST_ROOT / "target")))
        exe_name = f"{self.example}.exe" if os.name == "nt" else self.example
        exe = target_dir / "debug" / "examples" / exe_name
        if not exe.is_file():
            raise RuntimeError(f"Missing {self.example} binary at {exe}")
        self.proc = subprocess.Popen(
            [str(exe)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            cwd=str(RUST_ROOT),
        )

    def stop(self) -> None:
        if self.proc is not None:
            try:
                if self.proc.stdin:
                    self.proc.stdin.close()
                if self.proc.stdout:
                    self.proc.stdout.close()
                if self.proc.stderr:
                    self.proc.stderr.close()
                self.proc.wait(timeout=5)
            except Exception:
                self.proc.kill()
                self.proc.wait(timeout=5)
            self.proc = None

    def call(self, tc: unittest.TestCase, payload: dict) -> dict:
        assert (
            self.proc is not None and self.proc.stdin is not None and self.proc.stdout is not None
        )
        self.proc.stdin.write(json.dumps(payload, allow_nan=False) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            err = self.proc.stderr.read() if self.proc.stderr else ""
            tc.fail(f"{self.example} exited prematurely: {err}")
        return json.loads(line)


class AotParityTests(unittest.TestCase):
    client = _ParityClient("shiraz-aot", "aot_parity")

    @classmethod
    def setUpClass(cls) -> None:
        cls.client.start()

    @classmethod
    def tearDownClass(cls) -> None:
        cls.client.stop()

    def call(self, payload: dict) -> dict:
        return self.client.call(self, payload)

    def test_cache_root_art_isa_elf_and_json_hash_parity(self) -> None:
        for env in (
            {"HOME": "/home/alice"},
            {"HOME": "/home/alice", "XDG_CACHE_HOME": "/tmp/xc"},
            {"HOME": "/home/alice", "XDG_CACHE_HOME": "rel/cache"},
            {
                "HOME": "/home/alice",
                "SHIRAZ_HOST_XDG_CACHE_HOME": "/srv/hc",
                "XDG_CACHE_HOME": "/tmp/xc",
            },
        ):
            rs = self.call({"op": "aot_cache_root", "env": env})
            self.assertTrue(rs["ok"], rs)
            self.assertEqual(rs["path"], str(aot_cache.aot_cache_root(env)))

        self.assertFalse(self.call({"op": "aot_cache_root", "env": {}})["ok"])

        for machine in ("x86_64", "aarch64", "arm64"):
            with mock.patch("platform.machine", return_value=machine):
                py_isa = aot_cache.art_isa()
            rs = self.call({"op": "art_isa", "machine": machine})
            self.assertTrue(rs["ok"], rs)
            self.assertEqual(rs["isa"], py_isa)
        self.assertFalse(self.call({"op": "art_isa", "machine": "riscv64"})["ok"])

        for val in (
            {},
            {"b": 2, "a": [1, True, None, "hello"]},
            {"unicode": "café 😀\x7f", "nested": {"z": "1", "a": "2"}},
        ):
            rs = self.call({"op": "python_json_hash", "value": val})
            self.assertTrue(rs["ok"], rs)
            py_ser = json.dumps(val, sort_keys=True, ensure_ascii=True)
            py_sha = hashlib.sha256(py_ser.encode("utf-8")).hexdigest()
            self.assertEqual(rs["serialized"], py_ser)
            self.assertEqual(rs["sha256"], py_sha)

    def test_fingerprints_readiness_and_dex2oat_flags_parity(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "root"
            host = Path(tmp) / "host"
            cache = Path(tmp) / "cache/aot"
            work = cache / "work"
            boot_dir = cache / "boot"
            stage_dir = cache / "stage"
            (root / "build").mkdir(parents=True)
            (host / "bin").mkdir(parents=True)
            (host / "framework").mkdir(parents=True)
            # The Python implementation always uses the ELF loader. Only
            # compare ELF invocations. Rust also supports Nix shell wrappers.
            (host / "bin/dex2oat").write_bytes(b"\x7fELF")
            (root / "build/shiraz-framework.jar").write_bytes(b"fw-jar")
            for j in JARS:
                (host / "framework" / j).write_bytes(j.encode("utf-8"))

            isa = aot_cache.art_isa()
            rs_fp = self.call(
                {"op": "fingerprints", "host": str(host), "root": str(root), "isa": isa}
            )
            self.assertTrue(rs_fp["ok"], rs_fp)
            py_boot_fp = aot_cache._boot_fingerprint(host, isa)
            py_fw_fp = aot_cache._framework_fingerprint(root, py_boot_fp)
            self.assertEqual(rs_fp["boot_fp"], py_boot_fp)
            self.assertEqual(rs_fp["framework_fp"], py_fw_fp)
            self.assertEqual(
                rs_fp["expected_boot_files"],
                [str(p) for p in aot_cache._expected_boot_files(Path("/boot"), isa)],
            )

            # ELF parity
            good_elf = Path(tmp) / "good.odex"
            good_elf.write_bytes(b"\x7fELF" + b"\x00" * 20)
            bad_elf = Path(tmp) / "bad.odex"
            bad_elf.write_bytes(b"NOPE" + b"\x00" * 20)
            self.assertEqual(
                self.call({"op": "verify_elf", "path": str(good_elf)})["valid"],
                aot_cache._verify_elf(good_elf),
            )
            self.assertEqual(
                self.call({"op": "verify_elf", "path": str(bad_elf)})["valid"],
                aot_cache._verify_elf(bad_elf),
            )

            # dex2oat flags + wrapper parity
            loader_env = {
                "PATH": os.environ.get("PATH", ""),
                "LD_LIBRARY_PATH": "/extra/lib",
                "LD_PRELOAD": "/tmp/pre.so",
                "SHIRAZ_RUNTIME_LOADER": "/nix/store/x-glibc/lib/ld-linux-x86-64.so.2",
                "SHIRAZ_PREPEND_LIBRARY_PATH": "/nix/store/x-mesa/lib",
            }
            for test_isa in ("x86_64", "arm64"):
                request = {
                    "op": "dex2oat_flags",
                    "host": str(host),
                    "root": str(root),
                    "work": str(work),
                    "boot_dir": str(boot_dir),
                    "stage_dir": str(stage_dir),
                    "isa": test_isa,
                    "env": loader_env,
                }
                tool = host / "bin/dex2oat"
                tool.write_bytes(b"\x7fELF")
                rs_flags = self.call(request)
                self.assertTrue(rs_flags["ok"], rs_flags)
                self.assertEqual(
                    rs_flags["common"], aot_cache._common_dex2oat_flags(host, test_isa)
                )
                with mock.patch.dict(os.environ, loader_env, clear=True):
                    py_env = aot_cache._dex2oat_env(
                        work,
                        host,
                        root,
                        ":".join(str(host / "framework" / n) for n in JARS),
                    )
                    py_boot_cmd, py_boot_env = aot_cache._wrap_dex2oat(
                        aot_cache._common_dex2oat_flags(host, test_isa)
                        + [
                            "--compiler-filter=speed",
                            "--base=0x70000000",
                            f"--image={boot_dir / test_isa / 'boot.art'}",
                            f"--oat-file={boot_dir / test_isa / 'boot.oat'}",
                            *[f"--dex-file={host / 'framework' / n}" for n in JARS],
                            *[f"--dex-location=/shiraz/boot/{n}" for n in JARS],
                        ],
                        py_env,
                    )
                self.assertEqual(rs_flags["boot_cmd"], py_boot_cmd)
                self.assertEqual(rs_flags["boot_env"]["ANDROID_ROOT"], py_boot_env["ANDROID_ROOT"])
                self.assertEqual(rs_flags["boot_env"]["ANDROID_DATA"], py_boot_env["ANDROID_DATA"])
                self.assertNotIn("LD_LIBRARY_PATH", rs_flags["boot_env"])
                self.assertNotIn("LD_PRELOAD", rs_flags["boot_env"])

                # Check that a shebang launcher is executed directly and
                # receives its library path without inheriting LD_PRELOAD.
                tool.write_bytes(b"#!/bin/sh\n")
                scripted = self.call(request)
                self.assertTrue(scripted["ok"], scripted)
                self.assertEqual(scripted["boot_cmd"], py_boot_cmd[3:])
                self.assertEqual(scripted["boot_cmd"][0], str(tool))
                self.assertIn("LD_LIBRARY_PATH", scripted["boot_env"])
                self.assertNotIn("LD_PRELOAD", scripted["boot_env"])

    def test_ensure_app_aot_and_collect_warm_files_and_warmer_parity(self) -> None:
        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            cache = ws.cache_home / "aot"
            (cache / "stage").mkdir(parents=True, exist_ok=True)
            (cache / "stage/framework.fingerprint.json").write_text("{}", encoding="utf-8")
            apk = fixtures.build_apk(ws.root / "app.apk")
            sha = "a" * 64

            # Not ready initially
            rs_r0 = self.call(
                {
                    "op": "readiness",
                    "cache": str(cache),
                    "root": str(root),
                    "host": str(host),
                    "isa": aot_cache.art_isa(),
                    "apk_sha256": sha,
                }
            )
            self.assertFalse(rs_r0["app"])
            self.assertFalse(aot_cache.app_aot_ready(sha, cache, root=root, host=host))

            # Run Rust mock ensure_app_aot with speed failure -> quicken fallback
            rs_app = self.call(
                {
                    "op": "ensure_app_aot_mock",
                    "apk": str(apk),
                    "apk_sha256": sha,
                    "cache": str(cache),
                    "root": str(root),
                    "host": str(host),
                    "compiler_filter": "speed-profile",
                    "fail_filters": ["speed"],
                }
            )
            self.assertTrue(rs_app["ok"], rs_app)
            self.assertEqual(rs_app["compiler_filter"], "quicken")
            # Now Python app_aot_ready (with _framework_ready=True) recognizes Rust's output!
            self.assertTrue(
                aot_cache.app_aot_ready(sha, cache, root=root, host=host, _framework_ready=True)
            )

            # collect_warm_files parity
            local_lib = root / ".local/lib"
            local_lib.mkdir(parents=True, exist_ok=True)
            (local_lib / "libLLVM-18.so").write_bytes(b"L" * 100)
            (local_lib / "libgood.so").write_bytes(b"G" * 50)
            real_gpu = local_lib / "libshiraz-gpu.so"
            real_gpu.write_bytes(b"U" * 80)
            os.symlink(real_gpu, root / "build/libshiraz-gpu.so")
            (root / ".local/share/shiraz/fonts").mkdir(parents=True, exist_ok=True)
            (root / ".local/share/shiraz/fonts" / BUNDLED_FONTS[0]).write_bytes(b"F" * 40)

            with mock.patch.dict(os.environ, {"LIBGL_ALWAYS_SOFTWARE": "0"}, clear=False):
                py_warm = [
                    str(p)
                    for p in aot_cache.collect_warm_files(
                        cache, root=root, host=host, max_bytes=500_000
                    )
                ]
            rs_warm = self.call(
                {
                    "op": "collect_warm_files",
                    "cache": str(cache),
                    "root": str(root),
                    "host": str(host),
                    # Both collectors canonicalize the GL driver paths. On
                    # NixOS these resolve into the store before the byte cap.
                    "gl_driver_dir": "/run/opengl-driver/lib",
                    "max_bytes": 500_000,
                    "software_gl": False,
                    "isa": aot_cache.art_isa(),
                }
            )
            self.assertTrue(rs_warm["ok"], rs_warm)
            self.assertEqual(rs_warm["files"], py_warm)

            # MemoryWarmer parity
            blob1 = ws.root / "b1.bin"
            blob2 = ws.root / "b2.bin"
            blob1.write_bytes(b"X" * (512 * 1024))
            blob2.write_bytes(b"Y" * (1024 * 1024))
            py_warmer = spectre_daemon.MemoryWarmer()
            py_cnt, py_bytes = py_warmer.warm([blob1, blob2])
            py_files, py_mb = py_warmer.warm_files, py_warmer.warm_ram_mb
            py_warmer.release()

            rs_warmer = self.call({"op": "memory_warmer", "paths": [str(blob1), str(blob2)]})
            self.assertTrue(rs_warmer["ok"], rs_warmer)
            self.assertEqual((rs_warmer["count"], rs_warmer["total_bytes"]), (py_cnt, py_bytes))
            self.assertEqual((rs_warmer["warm_files"], rs_warmer["warm_ram_mb"]), (py_files, py_mb))
            self.assertEqual((rs_warmer["released_files"], rs_warmer["released_ram_mb"]), (0, 0))


class DesktopParityTests(unittest.TestCase):
    client = _ParityClient("shiraz-desktop", "desktop_parity")

    @classmethod
    def setUpClass(cls) -> None:
        cls.client.start()

    @classmethod
    def tearDownClass(cls) -> None:
        cls.client.stop()

    def call(self, payload: dict) -> dict:
        return self.client.call(self, payload)

    def test_helpers_and_fallback_png_exact_parity(self) -> None:
        cases = [
            ("com.b44t.messenger", "Delta Chat", "/a b/$X%f", "a\\b\nc\td", "100%"),
            (
                "net.osmand.plus",
                "  OsmAnd~\x07: Maps?  ",
                "arg\"`\\",
                "line1\nline2",
                "C:\\Py\\py.exe",
            ),
            ("org.vlc.player", "VLC Media Player", "plain", "  ok\0 ", "plain"),
        ]
        for pkg, label, exec_arg, esc_val, cmd_arg in cases:
            rs = self.call(
                {
                    "op": "helpers",
                    "package": pkg,
                    "label": label,
                    "exec_arg": exec_arg,
                    "esc_val": esc_val,
                    "cmd_arg": cmd_arg,
                }
            )
            self.assertTrue(rs["ok"], rs)
            py_san = desktop_install._sanitize_label(label, fallback=pkg)
            self.assertEqual(rs["sanitize_label"], py_san)
            self.assertEqual(
                rs["safe_filename"], desktop_install._safe_filename(py_san, fallback=pkg)
            )
            self.assertEqual(
                rs["desktop_exec_quote"], desktop_install._desktop_exec_quote(exec_arg)
            )
            self.assertEqual(
                rs["desktop_escape_string"], desktop_install._desktop_escape_string(esc_val)
            )
            self.assertEqual(
                rs["escape_desktop_value"], spectre_daemon._escape_desktop_value(esc_val)
            )
            self.assertEqual(rs["categories"], spectre_daemon._categories_for_package(pkg, label))
            self.assertEqual(rs["cmd_escape"], desktop_install._cmd_escape(cmd_arg))

        # Pixel-for-pixel uncompressed RGBA scanline + chunk parity
        def decode_png_chunks(blob: bytes):
            self.assertEqual(blob[:8], b"\x89PNG\r\n\x1a\n")
            pos = 8
            chunks = {}
            while pos < len(blob):
                length = struct.unpack_from(">I", blob, pos)[0]
                tag = blob[pos + 4 : pos + 8]
                data = blob[pos + 8 : pos + 8 + length]
                crc = struct.unpack_from(">I", blob, pos + 8 + length)[0]
                self.assertEqual(crc, zlib.crc32(tag + data) & 0xFFFFFFFF)
                chunks[tag] = data
                pos += 12 + length
            return chunks

        with tempfile.TemporaryDirectory() as tmp:
            for lbl, size in [("Delta Chat", 64), ("", 32), ("OsmAnd~", 128)]:
                py_png_path = Path(tmp) / f"py_{size}.png"
                spectre_daemon._write_fallback_png(py_png_path, lbl, size=size)
                rs_png = self.call({"op": "fallback_png_bytes", "label": lbl, "size": size})
                self.assertTrue(rs_png["ok"], rs_png)
                py_c = decode_png_chunks(py_png_path.read_bytes())
                rs_c = decode_png_chunks(bytes.fromhex(rs_png["hex"]))
                self.assertEqual(rs_c[b"IHDR"], py_c[b"IHDR"])
                self.assertEqual(rs_c[b"IEND"], py_c[b"IEND"])
                self.assertEqual(zlib.decompress(rs_c[b"IDAT"]), zlib.decompress(py_c[b"IDAT"]))

    def test_icon_extraction_png_adaptive_and_fallback(self) -> None:
        with fixtures.TempWorkspace() as ws:
            # 1. Fallback APK (no icon) -> identical uncompressed RGBA scanlines
            no_icon_apk = fixtures.build_apk(ws.root / "noicon.apk")
            py_fb = ws.root / "py_fb.png"
            rs_fb = ws.root / "rs_fb.png"
            spectre_daemon.extract_launcher_icon_png(no_icon_apk, py_fb, label="NoIcon")
            rs = self.call(
                {
                    "op": "extract_icon_png",
                    "apk": str(no_icon_apk),
                    "dest": str(rs_fb),
                    "label": "NoIcon",
                }
            )
            self.assertTrue(rs["ok"], rs)
            self.assertTrue(rs_fb.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"))
            self.assertEqual(
                zlib.decompress(rs_fb.read_bytes()[41:-16]),
                zlib.decompress(py_fb.read_bytes()[41:-16]),
            )

            # 2. Bitmap PNG APK -> byte-for-byte identical PNG output
            png_bytes = fixtures.build_png(8, 8)
            arsc_png = fixtures.build_arsc_table(
                ["PngApp", "res/mipmap-xxhdpi/ic_launcher.png"],
                [
                    fixtures.build_arsc_type_chunk(
                        1,
                        {
                            0: (0x03, 0, False),
                            1: (0x03, 1, False),
                        },
                    )
                ],
                package_name="org.icon.png",
            )
            manifest_png = fixtures.build_axml_manifest(
                package="org.icon.png", label_res_id=0x7F010000, icon_res_id=0x7F010001
            )
            apk_png = fixtures.build_apk(
                ws.root / "icon_png.apk",
                manifest_bytes=manifest_png,
                arsc_bytes=arsc_png,
                extra_files={"res/mipmap-xxhdpi/ic_launcher.png": png_bytes},
            )
            py_out = ws.root / "py_icon.png"
            rs_out = ws.root / "rs_icon.png"
            spectre_daemon.extract_launcher_icon_png(apk_png, py_out, label="PngApp")
            rs2 = self.call(
                {
                    "op": "extract_icon_png",
                    "apk": str(apk_png),
                    "dest": str(rs_out),
                    "label": "PngApp",
                }
            )
            self.assertTrue(rs2["ok"], rs2)
            self.assertEqual(rs_out.read_bytes(), py_out.read_bytes())
            self.assertEqual(rs_out.read_bytes(), png_bytes)

            # 3. Adaptive icon APK (foreground PNG + background color)
            fg_png = fixtures.build_png(4, 4, rgba=(10, 200, 30, 255))
            adaptive_xml = fixtures.build_adaptive_icon_xml(
                bg_color=0xFF112233, fg_res_id=0x7F010002
            )
            arsc_ad = fixtures.build_arsc_table(
                ["AdaptApp", "res/mipmap-anydpi-v26/ic_launcher.xml", "res/drawable/fg.png"],
                [
                    fixtures.build_arsc_type_chunk(
                        1,
                        {
                            0: (0x03, 0, False),
                            1: (0x03, 1, False),
                            2: (0x03, 2, False),
                        },
                    )
                ],
                package_name="org.icon.adaptive",
            )
            manifest_ad = fixtures.build_axml_manifest(
                package="org.icon.adaptive", label_res_id=0x7F010000, icon_res_id=0x7F010001
            )
            apk_ad = fixtures.build_apk(
                ws.root / "icon_adaptive.apk",
                manifest_bytes=manifest_ad,
                arsc_bytes=arsc_ad,
                extra_files={
                    "res/mipmap-anydpi-v26/ic_launcher.xml": adaptive_xml,
                    "res/drawable/fg.png": fg_png,
                },
            )
            py_ad_out = ws.root / "py_ad.png"
            rs_ad_out = ws.root / "rs_ad.png"
            spectre_daemon.extract_launcher_icon_png(apk_ad, py_ad_out, label="AdaptApp")
            rs3 = self.call(
                {
                    "op": "extract_icon_png",
                    "apk": str(apk_ad),
                    "dest": str(rs_ad_out),
                    "label": "AdaptApp",
                }
            )
            self.assertTrue(rs3["ok"], rs3)
            self.assertEqual(rs_ad_out.read_bytes(), py_ad_out.read_bytes())
            self.assertEqual(rs_ad_out.read_bytes(), fg_png)

    def test_xdg_desktop_mime_and_autostart_parity(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fake_bin = root / "bin"
            fake_bin.mkdir()
            for tool in (
                "shiraz-launch",
                "shiraz-ctl",
                "shiraz-install-apk",
                "shiraz-daemon",
                "spectre-settings",
            ):
                p = fake_bin / tool
                p.write_text("#!/bin/sh\n", encoding="utf-8")
                p.chmod(0o755)

            py_cfg = root / "py/config"
            py_data = root / "py/data"
            rs_cfg = root / "rs/config"
            rs_data = root / "rs/data"
            py_env = {
                "HOME": str(root),
                "XDG_CONFIG_HOME": str(py_cfg),
                "XDG_DATA_HOME": str(py_data),
                "PATH": str(fake_bin),
            }
            rs_env = {
                "HOME": str(root),
                "XDG_CONFIG_HOME": str(rs_cfg),
                "XDG_DATA_HOME": str(rs_data),
                "PATH": str(fake_bin),
            }

            # Seed identical existing mimeapps.list
            for cfg in (py_cfg, rs_cfg):
                cfg.mkdir(parents=True)
                (cfg / "mimeapps.list").write_text(
                    "[Default Applications]\ntext/plain=gedit.desktop;\n\n[Custom]\na=b\n",
                    encoding="utf-8",
                )

            with mock.patch.dict(os.environ, {"PATH": str(fake_bin)}, clear=False):
                py_desk = spectre_daemon.write_desktop_entry(
                    "net.osmand.plus",
                    "OsmAnd~",
                    version_name="5.4.1",
                    aot_compiled=True,
                    env=py_env,
                )
                py_mime = spectre_daemon.ensure_mime_apk_handler(py_env)
                py_auto = spectre_daemon.sync_autostart_entry(True, py_env)

            rs_desk = self.call(
                {
                    "op": "write_desktop_entry",
                    "package": "net.osmand.plus",
                    "label": "OsmAnd~",
                    "version_name": "5.4.1",
                    "aot_compiled": True,
                    "env": rs_env,
                }
            )
            self.assertTrue(rs_desk["ok"], rs_desk)
            self.assertEqual(Path(rs_desk["path"]).read_text(), py_desk.read_text())

            rs_mime = self.call({"op": "ensure_mime", "env": rs_env})
            self.assertTrue(rs_mime["ok"], rs_mime)
            self.assertEqual(
                Path(rs_mime["installer_desktop"]).read_text(),
                Path(py_mime["installer_desktop"]).read_text(),
            )
            self.assertEqual(
                Path(rs_mime["mimeapps"]).read_text(),
                Path(py_mime["mimeapps"]).read_text(),
            )

            rs_auto = self.call({"op": "sync_autostart", "enabled": True, "env": rs_env})
            self.assertTrue(rs_auto["ok"], rs_auto)
            self.assertEqual(Path(rs_auto["path"]).read_text(), py_auto.read_text())

            spectre_daemon.sync_autostart_entry(False, py_env)
            rs_auto_off = self.call({"op": "sync_autostart", "enabled": False, "env": rs_env})
            self.assertTrue(rs_auto_off["ok"], rs_auto_off)
            self.assertFalse(Path(rs_auto_off["path"]).exists())

    def test_cross_platform_install_uninstall_and_darwin_bundle_parity(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            apk = root / "Sample App.apk"
            apk.write_bytes(b"PK\x05\x06" + b"\x00" * 18)
            icon = root / "icon.png"
            icon.write_bytes(fixtures.build_png(4, 4))
            py_src = str(SRC_DIR)
            ver = desktop_install._shiraz_version()

            for os_name, label, py_exe in [
                ("Linux", "Example Map", "/usr/bin/python3"),
                ("Darwin", "My Notes", "/usr/bin/python3"),
                ("Windows", "Book Reader", r"C:\Python312\python.exe"),
            ]:
                py_dir = root / "py" / os_name
                rs_dir = root / "rs" / os_name
                py_res = desktop_install.install_desktop_app(
                    apk,
                    "org.example.app",
                    label,
                    icon_path=icon,
                    sandbox=True,
                    allow_network=False,
                    applications_dir=py_dir,
                    python_executable=py_exe,
                    system=os_name,
                )
                rs_res = self.call(
                    {
                        "op": "install_desktop_app",
                        "apk": str(apk),
                        "package": "org.example.app",
                        "label": label,
                        "icon_path": str(icon),
                        "sandbox": True,
                        "allow_network": False,
                        "applications_dir": str(rs_dir),
                        "executable": py_exe,
                        "extra_prefix_args": ["-m", "shiraz.cli", "run"],
                        "pythonpath": py_src,
                        "system": os_name,
                        "version": ver,
                    }
                )
                self.assertTrue(rs_res["ok"], rs_res)
                r = rs_res["result"]
                self.assertEqual(r["os"], py_res.os_name)
                if os_name == "Linux":
                    # SDL, the Rust daemon and Wisp use the desktop ID. The
                    # legacy standalone generator used the APK package here.
                    launcher = Path(r["launcher"])
                    self.assertEqual(launcher.name, "org.example.app.Shiraz.desktop")
                    expected = py_res.launcher_path.read_text().replace(
                        str(py_dir.parent), str(rs_dir.parent)
                    )
                    expected = expected.replace(
                        "\nStartupWMClass=org.example.app\n",
                        f"\nStartupWMClass={launcher.stem}\n",
                    )
                    actual = launcher.read_text()
                    self.assertIn(f"StartupWMClass={launcher.stem}", actual.splitlines())
                    self.assertEqual(actual, expected)
                elif os_name == "Darwin":
                    py_plist = plistlib.loads(
                        (py_res.launcher_path / "Contents/Info.plist").read_bytes()
                    )
                    rs_plist = plistlib.loads(
                        (Path(r["launcher"]) / "Contents/Info.plist").read_bytes()
                    )
                    self.assertEqual(rs_plist, py_plist)
                    self.assertEqual(
                        (Path(r["launcher"]) / "Contents/MacOS/launch").read_text(),
                        (py_res.launcher_path / "Contents/MacOS/launch").read_text(),
                    )
                else:
                    self.assertEqual(
                        Path(r["launcher"]).read_bytes(), py_res.launcher_path.read_bytes()
                    )

                py_un = desktop_install.uninstall_desktop_app(
                    "org.example.app", applications_dir=py_dir, system=os_name
                )
                rs_un = self.call(
                    {
                        "op": "uninstall_desktop_app",
                        "package": "org.example.app",
                        "applications_dir": str(rs_dir),
                        "system": os_name,
                    }
                )
                self.assertTrue(rs_un["ok"], rs_un)
                self.assertEqual(len(rs_un["removed"]), len(py_un))
                self.assertFalse(Path(r["launcher"]).exists())

            # darwin_app.prepare_app_bundle parity
            host = root / "art"
            (host / "lib64").mkdir(parents=True)
            vm = root / "dalvikvm"
            vm.write_bytes(b"\xcf\xfa\xed\xfe" + bytes(range(128)))
            icns = root / "shiraz.icns"
            icns.write_bytes(b"icns" + b"\x00" * 16)
            py_exe_out = darwin_app.prepare_app_bundle(
                root / "py_run", vm, host, "org.example.app", icon=icns, name=" Dodge "
            )
            rs_exe_out = self.call(
                {
                    "op": "prepare_app_bundle",
                    "work": str(root / "rs_run"),
                    "vm": str(vm),
                    "host": str(host),
                    "package": "org.example.app",
                    "icon": str(icns),
                    "name": " Dodge ",
                    "version": ver,
                }
            )
            self.assertTrue(rs_exe_out["ok"], rs_exe_out)
            rs_plist = plistlib.loads(
                (Path(rs_exe_out["executable"]).parent.parent / "Info.plist").read_bytes()
            )
            py_plist = plistlib.loads((py_exe_out.parent.parent / "Info.plist").read_bytes())
            self.assertEqual(rs_plist, py_plist)


if __name__ == "__main__":
    unittest.main()
