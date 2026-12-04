# SPDX-License-Identifier: GPL-3.0-only
"""Unit tests for scripts/audit_darwin_runtime_deps.py."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
import audit_darwin_runtime_deps as audit  # noqa: E402


class AuditDarwinRuntimeDepsTests(unittest.TestCase):
    def test_parse_otool_deps_and_id(self):
        otool_l = (
            'build/macos/libandroid.so:\n'
            '\t@rpath/libandroid.so (compatibility version 0.0.0, current version 0.0.0)\n'
            '\t/System/Library/Frameworks/Metal.framework/Versions/A/Metal '
            '(compatibility version 1.0.0, current version 367.1)\n'
            '\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)\n'
        )
        self.assertEqual(
            audit.parse_otool_deps(otool_l),
            [
                '@rpath/libandroid.so',
                '/System/Library/Frameworks/Metal.framework/Versions/A/Metal',
                '/usr/lib/libSystem.B.dylib',
            ],
        )
        otool_d = 'build/macos/libandroid.so:\n@rpath/libandroid.so\n'
        self.assertEqual(audit.parse_otool_id(otool_d), '@rpath/libandroid.so')
        self.assertEqual(audit.parse_otool_id('only-one-line:\n'), '')

    def test_is_allowed_dep_rejects_homebrew_and_arbitrary_paths(self):
        for good in (
            '/usr/lib/libSystem.B.dylib',
            '/System/Library/Frameworks/CoreVideo.framework/Versions/A/CoreVideo',
            '@rpath/libandroid.so',
            '@loader_path/libGLESv2.dylib',
            '@executable_path/../Frameworks/libart.so',
        ):
            self.assertEqual(audit.is_allowed_dep(good), (True, False), good)

        self.assertEqual(audit.is_allowed_dep('/opt/homebrew/lib/libpng16.16.dylib'), (False, True))
        self.assertEqual(
            audit.is_allowed_dep('/usr/local/opt/ffmpeg/lib/libavcodec.dylib'), (False, True)
        )
        self.assertEqual(audit.is_allowed_dep('/tmp/unpinned/libfoo.dylib'), (False, False))

    def _populate_valid_tree(self, root: Path) -> Path:
        for rel in audit.REQUIRED_IN_TREE_STAMPS:
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text('ok\n', encoding='utf-8')
        build_dir = root / 'build' / 'macos'
        build_dir.mkdir(parents=True, exist_ok=True)
        for name in ('libandroid.so', 'libEGL.dylib', 'shiraz-app', 'shiraz-preview'):
            (build_dir / name).write_text('bin\n', encoding='utf-8')
        return build_dir

    def test_audit_runtime_deps_passes_and_catches_bad_deps_or_install_name(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            build_dir = self._populate_valid_tree(root)

            def fake_otool_ok(flag: str, path: Path) -> str:
                if flag == '-D':
                    return f'{path}:\n@rpath/{path.name}\n'
                return f'{path}:\n\t@rpath/libandroid.so (compat 0)\n\t/usr/lib/libSystem.B.dylib (compat 1)\n'

            with mock.patch.object(audit, '_run_otool', side_effect=fake_otool_ok):
                libs, exes, brew = audit.audit_runtime_deps(root, build_dir)
                self.assertEqual((libs, exes, brew), (2, 2, 0))

            def fake_otool_homebrew(flag: str, path: Path) -> str:
                if flag == '-D':
                    return f'{path}:\n@rpath/{path.name}\n'
                if path.name == 'libandroid.so':
                    return f'{path}:\n\t/opt/homebrew/lib/libfoo.dylib (compat 1)\n'
                return f'{path}:\n\t/usr/lib/libSystem.B.dylib (compat 1)\n'

            with mock.patch.object(audit, '_run_otool', side_effect=fake_otool_homebrew):
                with self.assertRaisesRegex(RuntimeError, '/opt/homebrew/lib/libfoo.dylib'):
                    audit.audit_runtime_deps(root, build_dir)

            def fake_otool_bad_id(flag: str, path: Path) -> str:
                if flag == '-D':
                    return f'{path}:\nbuild/macos/{path.name}\n'
                return f'{path}:\n\t/usr/lib/libSystem.B.dylib (compat 1)\n'

            with mock.patch.object(audit, '_run_otool', side_effect=fake_otool_bad_id):
                with self.assertRaisesRegex(RuntimeError, 'bad install_name'):
                    audit.audit_runtime_deps(root, build_dir)


if __name__ == '__main__':
    unittest.main()
