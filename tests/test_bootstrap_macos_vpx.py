# SPDX-License-Identifier: GPL-3.0-only
"""Safety and provenance tests for scripts/bootstrap_macos_vpx.py."""

import io
import json
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
import bootstrap_macos_vpx as vpx_bootstrap  # noqa: E402
from script_common import sha256_file  # noqa: E402


class BootstrapMacosVpxTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        self.archive = self.root / 'vpx.tar.gz'

    def _make_archive(self, entries: list[tuple[str, bytes, bytes]]):
        with tarfile.open(self.archive, 'w:gz') as tar:
            for name, contents, kind in entries:
                info = tarfile.TarInfo(name)
                info.type = kind
                info.size = len(contents) if kind == tarfile.REGTYPE else 0
                info.mode = 0o755
                if kind in (tarfile.SYMTYPE, tarfile.LNKTYPE):
                    info.linkname = '/tmp/escape'
                tar.addfile(info, io.BytesIO(contents) if info.size else None)

    def test_extract_archive_rejects_traversal_and_symlinks(self):
        top = vpx_bootstrap.ARCHIVE_TOPDIR
        bad_cases = (
            [('../escape', b'x', tarfile.REGTYPE)],
            [('/absolute', b'x', tarfile.REGTYPE)],
            [
                (f'{top}/configure', b'#!/bin/sh\n', tarfile.REGTYPE),
                (f'{top}/bad', b'', tarfile.SYMTYPE),
            ],
            [
                (f'{top}/configure', b'#!/bin/sh\n', tarfile.REGTYPE),
                (f'{top}/hard', b'', tarfile.LNKTYPE),
            ],
            [('wrongdir/configure', b'#!/bin/sh\n', tarfile.REGTYPE)],
            [(f'{top}/README', b'hi', tarfile.REGTYPE)],
        )
        for idx, entries in enumerate(bad_cases):
            with self.subTest(case=idx):
                self._make_archive(entries)
                with self.assertRaises(ValueError):
                    vpx_bootstrap.extract_archive(self.archive, self.root / f'dest-{idx}')

    def test_extract_archive_accepts_valid_layout(self):
        top = vpx_bootstrap.ARCHIVE_TOPDIR
        self._make_archive(
            [
                (f'{top}/configure', b'#!/bin/sh\n', tarfile.REGTYPE),
                (f'{top}/LICENSE', b'BSD\n', tarfile.REGTYPE),
            ]
        )
        out = vpx_bootstrap.extract_archive(self.archive, self.root / 'deps')
        self.assertEqual(out, self.root / 'deps' / top)
        self.assertEqual((out / 'configure').read_bytes(), b'#!/bin/sh\n')
        self.assertEqual((out / 'LICENSE').read_bytes(), b'BSD\n')

    def test_download_archive_rejects_modified_cache(self):
        bad = self.root / 'cached.tar.gz'
        bad.write_bytes(b'tampered')
        with self.assertRaisesRegex(ValueError, 'Modified cached libvpx archive'):
            vpx_bootstrap.download_archive(
                bad,
                url='https://invalid.example/nonexistent.tar.gz',
                expected_sha256='0' * 64,
            )

    def test_check_installed_detects_missing_or_tampered_files(self):
        prefix = self.root / 'local'
        stamp = self.root / 'deps' / 'provenance.json'
        stamp.parent.mkdir(parents=True, exist_ok=True)
        hashes = {}
        for rel in (
            'lib/libvpx.a',
            *vpx_bootstrap.REQUIRED_HEADERS,
            'share/licenses/libvpx/LICENSE',
            'share/licenses/libvpx/PATENTS',
        ):
            p = prefix / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(f'data-{rel}'.encode('utf-8'))
            hashes[rel] = sha256_file(p)
        provenance = {
            'component': 'libvpx',
            'version': vpx_bootstrap.VPX_VERSION,
            'archive_sha256': vpx_bootstrap.VPX_SHA256,
            'target': vpx_bootstrap.VPX_TARGET,
            'configure_flags': vpx_bootstrap.CONFIGURE_FLAGS,
            'installed_sha256': hashes,
        }
        stamp.write_text(json.dumps(provenance), encoding='utf-8')
        self.assertIsNotNone(vpx_bootstrap.check_installed(prefix=prefix, stamp_path=stamp))

        (prefix / 'lib/libvpx.a').write_bytes(b'corrupted')
        self.assertIsNone(vpx_bootstrap.check_installed(prefix=prefix, stamp_path=stamp))


if __name__ == '__main__':
    unittest.main()
