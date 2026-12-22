# SPDX-License-Identifier: GPL-3.0-only
"""Unit tests for scripts/make_browser_runtime.py."""

from __future__ import annotations

import hashlib
from pathlib import Path
import shutil
import struct
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))

import make_browser_runtime as mbr  # noqa: E402
import package_aot  # noqa: E402


class MakeBrowserRuntimeTest(unittest.TestCase):
    def _create_fake_appdir(self, root: Path) -> None:
        required = [
            'usr/bin/shiraz-app',
            'usr/art/bin/dalvikvm',
            'usr/lib/ld-linux-aarch64.so.1',
            'usr/share/shiraz/shiraz-framework.jar',
            'usr/share/shiraz/framework-res.apk',
            'usr/lib/libart.so',
        ]
        dropped = [
            'usr/lib/libLLVM.so.20.1',
            'usr/lib/libgallium-25.2.8.so',
            'usr/lib/swrast_dri.so',
            'usr/lib/libpython3.13.so.1.0',
            'usr/share/shiraz/original.apk',
            'usr/share/shiraz/launch.properties',
            'usr/share/shiraz/application.properties',
            'usr/android-lib/libstale.so',
        ]
        for rel in required + dropped:
            target = root / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(b'test-payload-' + rel.encode('utf-8'))

    def test_should_drop_rules(self) -> None:
        self.assertTrue(mbr.should_drop('usr/lib/libLLVM.so.20.1'))
        self.assertTrue(mbr.should_drop('usr/lib/libgallium-25.2.8.so'))
        self.assertTrue(mbr.should_drop('usr/lib/swrast_dri.so'))
        self.assertTrue(mbr.should_drop('usr/lib/libpython3.13.so.1.0'))
        self.assertTrue(mbr.should_drop('usr/share/shiraz/original.apk'))
        self.assertTrue(mbr.should_drop('usr/android-lib/libfoo.so'))
        self.assertFalse(mbr.should_drop('usr/lib/libart.so'))
        self.assertFalse(mbr.should_drop('usr/lib/ld-linux-aarch64.so.1'))
        self.assertFalse(mbr.should_drop('usr/share/shiraz/shiraz-framework.jar'))
        self.assertFalse(mbr.should_drop('usr/art/framework/arm64/boot.art'))
        self.assertFalse(mbr.should_drop('usr/share/shiraz/oat/arm64/shiraz-framework.odex'))
        # --keep-gpu preserves Mesa gallium/DRI/LLVM while still dropping desktop bloat.
        self.assertFalse(mbr.should_drop('usr/lib/libLLVM.so.20.1', keep_gpu=True))
        self.assertFalse(mbr.should_drop('usr/lib/libgallium-25.2.8.so', keep_gpu=True))
        self.assertFalse(mbr.should_drop('usr/lib/swrast_dri.so', keep_gpu=True))
        self.assertTrue(mbr.should_drop('usr/lib/libpython3.13.so.1.0', keep_gpu=True))
        self.assertTrue(mbr.should_drop('usr/share/shiraz/original.apk', keep_gpu=True))

    def test_stage_tree_strips_bloat_and_preserves_required(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / 'appdir'
            dst = Path(tmp) / 'staged'
            dst.mkdir()
            self._create_fake_appdir(src)
            total = mbr.stage_tree(src, dst)
            self.assertGreater(total, 0)
            self.assertTrue((dst / 'usr/bin/shiraz-app').is_file())
            self.assertTrue((dst / 'usr/lib/libart.so').is_file())
            self.assertFalse((dst / 'usr/lib/libLLVM.so.20.1').exists())
            self.assertFalse((dst / 'usr/lib/libgallium-25.2.8.so').exists())
            self.assertFalse((dst / 'usr/lib/swrast_dri.so').exists())
            self.assertFalse((dst / 'usr/share/shiraz/original.apk').exists())
            self.assertEqual(
                (dst / 'shiraz-browser-features').read_text(), 'FB=0\nAOT_MODE=0\nCONSOLE=0\n'
            )

    def test_browser_features_describe_the_staged_binaries(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / 'appdir'
            dst = Path(tmp) / 'staged'
            self._create_fake_appdir(src)
            (src / 'shiraz-browser-features').write_text('stale flags')
            (src / 'usr/lib/libshiraz-jni.so').write_bytes(b'\0SHIRAZ_PRESENT_FB\0')
            (src / 'usr/bin/shiraz-app').write_bytes(
                b'\0SHIRAZ_BROWSER_RUNTIME\0SHIRAZ_ART_INIT_HEAP_MB\0'
            )
            mbr.stage_tree(src, dst)
            self.assertEqual(
                (dst / 'shiraz-browser-features').read_text(), 'FB=1\nAOT_MODE=1\nCONSOLE=1\n'
            )

    def test_main_builds_ext4_and_sha256(self) -> None:
        if not (shutil.which('mke2fs') or shutil.which('mkfs.ext4')):
            self.skipTest('mke2fs not available')
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / 'appdir'
            out = Path(tmp) / 'Shiraz-Browser-Runtime-0.0.0-aarch64.img'
            self._create_fake_appdir(src)
            rc = mbr.main([str(src), str(out), '--format', 'ext4', '--skip-arch-check'])
            self.assertEqual(rc, 0)
            self.assertTrue(out.is_file())
            self.assertGreater(out.stat().st_size, 0)
            sha_file = Path(str(out) + '.sha256')
            digest, name = sha_file.read_text(encoding='utf-8').strip().split(None, 1)
            self.assertEqual(name, out.name)
            self.assertEqual(digest, hashlib.sha256(out.read_bytes()).hexdigest())

    def test_verify_unkernel_erofs_accepts_zstd_and_rejects_lz4(self) -> None:
        def make_erofs_stub(path: Path, incompat: int, compr_field: int) -> None:
            buf = bytearray(4096)
            struct.pack_into('<I', buf, mbr.EROFS_SUPER_OFFSET, mbr.EROFS_MAGIC)
            struct.pack_into('<I', buf, mbr.EROFS_SUPER_OFFSET + 0x50, incompat)
            struct.pack_into('<H', buf, mbr.EROFS_SUPER_OFFSET + 0x54, compr_field)
            path.write_bytes(buf)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            # zstd-only EROFS (incompat has COMPR_CFGS, compr_algs = ZSTD) -> accepted.
            zstd_img = root / 'zstd.erofs'
            make_erofs_stub(zstd_img, 0x00000023, mbr.EROFS_COMPR_ZSTD)
            mbr.verify_unkernel_erofs(zstd_img)

            # Uncompressed EROFS (no COMPR_CFGS, lz4_max_distance = 0) -> accepted.
            raw_img = root / 'raw.erofs'
            make_erofs_stub(raw_img, 0x00000001, 0)
            mbr.verify_unkernel_erofs(raw_img)

            # Legacy LZ4/LZ4HC EROFS (no COMPR_CFGS, lz4_max_distance = 0xffff) -> rejected.
            lz4_legacy = root / 'lz4-legacy.erofs'
            make_erofs_stub(lz4_legacy, 0x00000001, 0xFFFF)
            with self.assertRaises(RuntimeError):
                mbr.verify_unkernel_erofs(lz4_legacy)

            # COMPR_CFGS EROFS with LZ4 bit set -> rejected.
            lz4_cfgs = root / 'lz4-cfgs.erofs'
            make_erofs_stub(lz4_cfgs, 0x00000003, mbr.EROFS_COMPR_LZ4 | mbr.EROFS_COMPR_ZSTD)
            with self.assertRaises(RuntimeError):
                mbr.verify_unkernel_erofs(lz4_cfgs)

            # Explicit lz4/lz4hc compression flag rejected before invoking mkfs.erofs.
            with self.assertRaises(RuntimeError):
                mbr.build_erofs(root, root / 'out.erofs', compress='lz4hc')

    def test_package_aot_preserves_ld_library_path_and_reports_log_tail(self) -> None:
        from unittest import mock

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            appdir = root / 'appdir'
            work = root / 'work'
            host = root / 'host'
            prefix = root / 'prefix'
            (appdir / 'usr/art/framework').mkdir(parents=True)
            (appdir / 'usr/share/shiraz').mkdir(parents=True)
            captured_env: dict[str, str] = {}
            captured_cmd: list[str] = []

            def fake_run(command, env=None, stdout=None, stderr=None, timeout=None):
                captured_env.update(env or {})
                captured_cmd.extend(command)
                stdout.write('dex2oat: error while loading shared libraries: libunwind.so.8\n')
                stdout.flush()
                return mock.Mock(returncode=127)

            with (
                mock.patch.dict('os.environ', {'LD_LIBRARY_PATH': '/nix/store/fake-libunwind/lib'}),
                mock.patch.object(package_aot.platform, 'machine', return_value='aarch64'),
                mock.patch.object(package_aot.subprocess, 'run', side_effect=fake_run),
            ):
                with self.assertRaises(RuntimeError) as ctx:
                    package_aot.compile_runtime_base(
                        appdir, work, host, ['core-oj-hostdex.jar'], prefix
                    )
            ld_parts = captured_env['LD_LIBRARY_PATH'].split(':')
            self.assertEqual(ld_parts[0], str(host / 'lib64'))
            self.assertEqual(ld_parts[1], str(prefix / 'lib'))
            self.assertIn('/nix/store/fake-libunwind/lib', ld_parts)
            self.assertIn('--instruction-set=arm64', captured_cmd)
            self.assertIn('--instruction-set-features=-a53,-crc,-lse,-fp16,-dotprod', captured_cmd)
            self.assertIn('exit 127', str(ctx.exception))
            self.assertIn('libunwind.so.8', str(ctx.exception))


if __name__ == '__main__':
    unittest.main()
