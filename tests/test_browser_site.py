# SPDX-License-Identifier: GPL-3.0-only
import hashlib
import importlib.util
import json
from pathlib import Path
import plistlib
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
spec = importlib.util.spec_from_file_location(
    'package_browser_site', ROOT / 'scripts/package_browser_site.py'
)
site = importlib.util.module_from_spec(spec)
spec.loader.exec_module(site)

import make_macos_browser_base as mbb  # noqa: E402
import prepare_pages_runtime as runtime  # noqa: E402


class BrowserSiteTests(unittest.TestCase):
    def prepare(self, root):
        (root / 'VERSION').write_text('1.2.3\n')
        for name in (
            'demo.html',
            'shiraz-assemble.wasm',
            'wasm_exec.js',
            'fonts/Manrope-wght.ttf',
            'fonts/OFL.txt',
            'fonts/README.md',
        ):
            file = root / 'go-wasm' / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(b'fixture')
        (root / 'landing/build').mkdir(parents=True)
        (root / 'landing/build/index.html').write_text('SvelteKit fixture')
        (root / 'dist').mkdir()
        for arch, machine in (('x86_64', 62), ('aarch64', 183)):
            self.base(root, arch, machine)

    def base(self, root, arch, machine):
        data = bytearray(64)
        data[:6] = b'\x7fELF\x02\x01'
        struct.pack_into('<H', data, 18, machine)
        base = root / 'dist' / f'Shiraz-Browser-Base-1.2.3-{arch}.AppImage'
        base.write_bytes(data)
        base.with_suffix('.AppImage.sha256').write_text(
            hashlib.sha256(data).hexdigest() + '  ' + base.name + '\n'
        )
        return base

    def test_manifest_contains_verified_bases(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.prepare(root)
            with patch.object(site, 'ROOT', root):
                site.main()
            self.assertEqual(
                (root / 'build/pages-site/index.html').read_text(), 'SvelteKit fixture'
            )
            manifest = json.loads((root / 'build/pages-site/release.json').read_text())
            self.assertEqual(set(manifest['architectures']), {'x86_64', 'aarch64'})
            for arch, entry in manifest['architectures'].items():
                self.assertIn(arch, entry['base_file'])
                self.assertEqual(entry['base_size'], 64)
                self.assertTrue((root / 'build/pages-site' / entry['base_file']).is_file())

    def test_independent_pages_uses_latest_complete_published_release(self):
        def release(version, complete=True):
            name = f'Shiraz-Browser-Base-{version}-x86_64.AppImage'
            return dict(
                tag_name='v' + version,
                assets=[dict(name=name), dict(name=name + '.sha256')] if complete else [],
            )

        selected = runtime.select_release(
            [release('1.9.0'), release('1.10.0'), release('2.0.0', False)]
        )
        self.assertEqual(selected['tag_name'], 'v1.10.0')

    def test_independent_pages_installs_and_verifies_available_architectures(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.prepare(root)
            erofs = root / 'dist' / 'Shiraz-Browser-Runtime-1.2.3-aarch64.erofs'
            erofs_buf = bytearray(4096)
            struct.pack_into('<I', erofs_buf, 1024, 0xE0F5E1E2)
            struct.pack_into('<I', erofs_buf, 1024 + 0x50, 0x00000023)
            struct.pack_into('<H', erofs_buf, 1024 + 0x54, 1 << 3)
            erofs_bytes = bytes(erofs_buf)
            erofs.write_bytes(erofs_bytes)
            Path(str(erofs) + '.sha256').write_text(
                hashlib.sha256(erofs_bytes).hexdigest() + '  ' + erofs.name + '\n'
            )
            output = root / 'landing/build'
            runtime.install_runtime(output, root / 'dist', '1.2.3')
            manifest = json.loads((output / 'release.json').read_text())
            self.assertEqual(set(manifest['architectures']), {'x86_64', 'aarch64'})
            self.assertEqual(
                manifest['browser_runtime']['file'],
                'base/Shiraz-Browser-Runtime-1.2.3-aarch64.erofs',
            )
            self.assertEqual(manifest['browser_runtime']['format'], 'erofs')
            self.assertEqual(manifest['browser_runtime']['features'], ['fb0', 'aot'])
            self.assertTrue((output / manifest['browser_runtime']['file']).is_file())

            # Incompatible legacy LZ4 EROFS must be skipped so Pages falls back to AppImage base.
            lz4_buf = bytearray(4096)
            struct.pack_into('<I', lz4_buf, 1024, 0xE0F5E1E2)
            struct.pack_into('<I', lz4_buf, 1024 + 0x50, 0x00000001)
            struct.pack_into('<H', lz4_buf, 1024 + 0x54, 0xFFFF)
            erofs.write_bytes(bytes(lz4_buf))
            Path(str(erofs) + '.sha256').write_text(
                hashlib.sha256(bytes(lz4_buf)).hexdigest() + '  ' + erofs.name + '\n'
            )
            runtime.install_runtime(output, root / 'dist', '1.2.3')
            fallback_manifest = json.loads((output / 'release.json').read_text())
            self.assertNotIn('browser_runtime', fallback_manifest)

            # Corrupt browser runtime checksum must be rejected.
            erofs.write_bytes(erofs_bytes)
            Path(str(erofs) + '.sha256').write_text(
                hashlib.sha256(erofs_bytes).hexdigest() + '  ' + erofs.name + '\n'
            )
            erofs.write_bytes(erofs_bytes + b'corrupt')
            with self.assertRaises(RuntimeError):
                runtime.install_runtime(output, root / 'dist', '1.2.3')
            erofs.write_bytes(erofs_bytes)

            self.base(root, 'aarch64', 62)
            with self.assertRaises(RuntimeError):
                runtime.install_runtime(output, root / 'dist', '1.2.3')

    def macos_base(self, root, *, corrupt_digest=False, bad_macho=False):
        app = root / 'tmp_macos_app' / 'Shiraz.app'
        macos = app / 'Contents/MacOS'
        sig = app / 'Contents/_CodeSignature'
        macos.mkdir(parents=True, exist_ok=True)
        sig.mkdir(parents=True, exist_ok=True)
        (app / 'Contents/Info.plist').write_bytes(
            plistlib.dumps({'CFBundleExecutable': 'Shiraz', 'CFBundleIdentifier': 'org.shiraz.app'})
        )
        (sig / 'CodeResources').write_text('<plist/>', encoding='utf-8')
        cpu = 0x01000007 if bad_macho else mbb.CPU_TYPE_ARM64
        exec_file = macos / 'Shiraz'
        exec_file.write_bytes(struct.pack('<II', mbb.MACHO_MAGIC_64, cpu) + b'\x00' * 24)
        exec_file.chmod(0o755)
        out = root / 'dist' / 'Shiraz-macOS-Base-1.2.3-arm64.zip'
        if bad_macho:
            with ZipFile(out, 'w') as zf:
                zf.writestr(
                    'Shiraz.app/Contents/Info.plist', (app / 'Contents/Info.plist').read_bytes()
                )
                zf.writestr('Shiraz.app/Contents/_CodeSignature/CodeResources', b'<plist/>')
                zf.writestr('Shiraz.app/Contents/MacOS/Shiraz', exec_file.read_bytes())
            digest = hashlib.sha256(out.read_bytes()).hexdigest()
        else:
            digest, _ = mbb.pack_macos_app_zip(app, out)
        if corrupt_digest:
            digest = '0' * 64
        Path(f'{out}.sha256').write_text(f'{digest}  {out.name}\n', encoding='utf-8')
        return out

    def test_package_browser_site_and_pages_include_verified_macos_base(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.prepare(root)
            self.macos_base(root)
            with patch.object(site, 'ROOT', root):
                site.main()
            manifest = json.loads((root / 'build/pages-site/release.json').read_text())
            mac_fmt = manifest['architectures']['aarch64']['formats']['macos']
            self.assertEqual(mac_fmt['base_file'], 'base/Shiraz-macOS-Base-1.2.3-arm64.zip')
            self.assertTrue((root / 'build/pages-site' / mac_fmt['base_file']).is_file())

            out = root / 'landing/build'
            runtime.install_runtime(out, root / 'dist', '1.2.3')
            rt_manifest = json.loads((out / 'release.json').read_text())
            self.assertEqual(rt_manifest['architectures']['aarch64']['formats']['macos'], mac_fmt)

    def test_rejects_corrupt_or_wrong_arch_macos_base(self):
        for bad_macho in (False, True):
            with self.subTest(bad_macho=bad_macho), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                self.prepare(root)
                self.macos_base(root, corrupt_digest=not bad_macho, bad_macho=bad_macho)
                with patch.object(site, 'ROOT', root), self.assertRaises(RuntimeError):
                    site.main()
                with self.assertRaises(RuntimeError):
                    runtime.install_runtime(root / 'landing/build', root / 'dist', '1.2.3')

    def test_rejects_relabelled_or_corrupt_base(self):
        for wrong_machine in (True, False):
            with self.subTest(wrong_machine=wrong_machine), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                self.prepare(root)
                base = self.base(root, 'aarch64', 62 if wrong_machine else 183)
                if not wrong_machine:
                    base.write_bytes(base.read_bytes() + b'corruption')
                with patch.object(site, 'ROOT', root), self.assertRaises(RuntimeError):
                    site.main()
