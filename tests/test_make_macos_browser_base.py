# SPDX-License-Identifier: GPL-3.0-only
"""Tests for scripts/make_macos_browser_base.py."""

import hashlib
import importlib.util
from pathlib import Path
import plistlib
import stat
import struct
import tempfile
import unittest
from zipfile import ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    'make_macos_browser_base', ROOT / 'scripts/make_macos_browser_base.py'
)
mbb = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(mbb)


def make_arm64_macho_bytes():
    return struct.pack('<II', mbb.MACHO_MAGIC_64, mbb.CPU_TYPE_ARM64) + b'\x00' * 24


def create_signed_layout_app(
    root: Path, *, executable_bytes=None, executable_name='Shiraz'
) -> Path:
    app = root / 'Shiraz.app'
    macos = app / 'Contents/MacOS'
    sig = app / 'Contents/_CodeSignature'
    res = app / 'Contents/Resources'
    macos.mkdir(parents=True, exist_ok=True)
    sig.mkdir(parents=True, exist_ok=True)
    res.mkdir(parents=True, exist_ok=True)
    plist = {'CFBundleExecutable': executable_name, 'CFBundleIdentifier': 'org.shiraz.app'}
    (app / 'Contents/Info.plist').write_bytes(plistlib.dumps(plist))
    (sig / 'CodeResources').write_text('<plist/>', encoding='utf-8')
    exec_file = macos / 'Shiraz'
    exec_file.write_bytes(executable_bytes or make_arm64_macho_bytes())
    exec_file.chmod(0o755)
    return app


class MacosBrowserBaseTests(unittest.TestCase):
    def test_pack_and_verify_round_trip(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            app = create_signed_layout_app(root)
            out_zip = root / 'dist/Shiraz-macOS-Base-1.2.3-arm64.zip'
            digest, size = mbb.pack_macos_app_zip(app, out_zip)
            self.assertEqual(size, out_zip.stat().st_size)
            self.assertEqual(hashlib.sha256(out_zip.read_bytes()).hexdigest(), digest)
            sha_text = Path(f'{out_zip}.sha256').read_text(encoding='utf-8')
            self.assertEqual(sha_text, f'{digest}  {out_zip.name}\n')
            mbb.verify_macos_browser_base(out_zip)
            with ZipFile(out_zip) as zf:
                info = zf.getinfo('Shiraz.app/Contents/MacOS/Shiraz')
                self.assertEqual(stat.S_IMODE(info.external_attr >> 16), 0o755)

    def test_pack_refuses_symlinks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            app = create_signed_layout_app(root)
            (app / 'Contents/Resources/link').symlink_to('target')
            with self.assertRaisesRegex(mbb.MacBrowserBaseError, 'symlink'):
                mbb.pack_macos_app_zip(app, root / 'bad.zip')

    def test_verify_rejects_wrong_arch_missing_files_symlinks_and_traversal(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            # Wrong Mach-O architecture (x86_64 instead of ARM64)
            wrong_arch_app = create_signed_layout_app(
                root / 'wrong_arch',
                executable_bytes=struct.pack('<II', mbb.MACHO_MAGIC_64, 0x01000007) + b'\x00' * 24,
            )
            with self.assertRaisesRegex(mbb.MacBrowserBaseError, 'ARM64'):
                mbb.pack_macos_app_zip(wrong_arch_app, root / 'wrong_arch.zip')

            # Wrong CFBundleExecutable
            bad_plist_app = create_signed_layout_app(
                root / 'bad_plist', executable_name='OtherBinary'
            )
            with self.assertRaisesRegex(mbb.MacBrowserBaseError, 'CFBundleExecutable'):
                mbb.pack_macos_app_zip(bad_plist_app, root / 'bad_plist.zip')

            # Missing _CodeSignature/CodeResources
            no_sig = create_signed_layout_app(root / 'nosig')
            (no_sig / 'Contents/_CodeSignature/CodeResources').unlink()
            with self.assertRaisesRegex(mbb.MacBrowserBaseError, 'CodeResources'):
                mbb.pack_macos_app_zip(no_sig, root / 'nosig.zip')

            # Missing Info.plist
            no_plist_zip = root / 'no_plist.zip'
            with ZipFile(no_plist_zip, 'w') as zf:
                zf.writestr('Shiraz.app/Contents/_CodeSignature/CodeResources', b'x')
                zf.writestr('Shiraz.app/Contents/MacOS/Shiraz', make_arm64_macho_bytes())
            with self.assertRaisesRegex(mbb.MacBrowserBaseError, 'Info.plist'):
                mbb.verify_macos_browser_base(no_plist_zip)

            # Symlink entry in ZIP
            sym_zip = root / 'sym.zip'
            with ZipFile(sym_zip, 'w') as zf:
                zi = ZipInfo('Shiraz.app/Contents/MacOS/Link')
                zi.external_attr = (mbb.SYMLINK_MODE | 0o777) << 16
                zf.writestr(zi, b'Shiraz')
            with self.assertRaisesRegex(mbb.MacBrowserBaseError, 'Symlinks'):
                mbb.verify_macos_browser_base(sym_zip)

            # Traversal entry in ZIP
            trav_zip = root / 'trav.zip'
            with ZipFile(trav_zip, 'w') as zf:
                zf.writestr('Shiraz.app/../evil', b'x')
            with self.assertRaisesRegex(mbb.MacBrowserBaseError, 'Unsafe'):
                mbb.verify_macos_browser_base(trav_zip)

            # Non-Shiraz.app entry
            root_zip = root / 'other_root.zip'
            with ZipFile(root_zip, 'w') as zf:
                zf.writestr('Other.app/Contents/Info.plist', b'x')
            with self.assertRaisesRegex(mbb.MacBrowserBaseError, 'Shiraz.app/'):
                mbb.verify_macos_browser_base(root_zip)


if __name__ == '__main__':
    unittest.main()
