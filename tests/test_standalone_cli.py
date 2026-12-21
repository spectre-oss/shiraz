# SPDX-License-Identifier: GPL-3.0-only
"""Standalone runtime assembly and payload boundaries."""

import io
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
import build_standalone_cli as standalone  # noqa: E402


class StandaloneArchiveTests(unittest.TestCase):
    def test_self_contained_aliases_and_reproducible_archive(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'bin').mkdir()
            cli = root / 'bin/shiraz-cli'
            cli.write_bytes(b'cli')
            cli.chmod(0o755)
            (root / 'bin/shiraz').symlink_to('shiraz-cli')
            (root / 'VERSION').write_text('0.1.0')
            first = io.BytesIO()
            self.assertEqual(standalone.write_archive(root, first), 8)
            second = io.BytesIO()
            standalone.write_archive(root, second)
            self.assertEqual(first.getvalue(), second.getvalue())
            first.seek(0)
            with tarfile.open(fileobj=first, mode='r:gz') as archive:
                self.assertEqual(archive.getnames(), ['VERSION', 'bin/shiraz', 'bin/shiraz-cli'])
                self.assertTrue(archive.getmember('bin/shiraz').isfile())
                self.assertEqual(archive.getmember('bin/shiraz').mode, 0o755)
                self.assertTrue(archive.getmember('bin/shiraz-cli').islnk())
                self.assertEqual(archive.getmember('bin/shiraz-cli').linkname, 'bin/shiraz')

    def test_rejects_application_apks_and_external_symlinks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'runtime'
            root.mkdir()
            apk = root / 'unexpected.apk'
            apk.write_bytes(b'apk')
            with self.assertRaisesRegex(RuntimeError, 'application APK'):
                standalone.write_archive(root, io.BytesIO())
            apk.unlink()
            (root.parent / 'other').write_bytes(b'other')
            (root / 'leak').symlink_to('../other')
            with self.assertRaisesRegex(RuntimeError, 'escapes staging'):
                standalone.write_archive(root, io.BytesIO())


if __name__ == '__main__':
    unittest.main()
