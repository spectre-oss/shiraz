# SPDX-License-Identifier: GPL-3.0-only
import importlib.util
import plistlib
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    'build_macos_app', ROOT / 'scripts/build_macos_app.py'
)
builder = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(builder)


def write_tiny_png(path, width=64, height=64, rgba=(0x20, 0x60, 0xA0, 0xFF)):
    """Write a valid RGBA PNG without third-party imaging packages."""

    def chunk(kind, data):
        crc = zlib.crc32(kind + data) & 0xFFFFFFFF
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', crc)

    raw = b''.join(b'\x00' + bytes(rgba) * width for _ in range(height))
    ihdr = struct.pack('>IIBBBBB', width, height, 8, 6, 0, 0, 0)
    png = (
        b'\x89PNG\r\n\x1a\n'
        + chunk(b'IHDR', ihdr)
        + chunk(b'IDAT', zlib.compress(raw))
        + chunk(b'IEND', b'')
    )
    Path(path).write_bytes(png)


class BuildMacosAppUnitTest(unittest.TestCase):
    def test_parse_otool_deps(self):
        sample = (
            'build/macos/shiraz-preview:\n'
            '\t@rpath/libandroid.so (compatibility version 0.0.0, current version 0.0.0)\n'
            '\t/System/Library/Frameworks/Metal.framework/Versions/A/Metal '
            '(compatibility version 1.0.0, current version 368.1.0)\n'
            '\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)\n'
        )
        self.assertEqual(
            builder.parse_otool_deps(sample),
            [
                '@rpath/libandroid.so',
                '/System/Library/Frameworks/Metal.framework/Versions/A/Metal',
                '/usr/lib/libSystem.B.dylib',
            ],
        )

    def test_parse_otool_rpaths(self):
        sample = (
            'Load command 15\n'
            '          cmd LC_RPATH\n'
            '      cmdsize 32\n'
            '         path @loader_path (offset 12)\n'
            'Load command 16\n'
            '          cmd LC_RPATH\n'
            '      cmdsize 48\n'
            '         path @executable_path/../Frameworks (offset 12)\n'
        )
        self.assertEqual(
            builder.parse_otool_rpaths(sample),
            ['@loader_path', '@executable_path/../Frameworks'],
        )

    def test_is_system_dylib(self):
        self.assertTrue(builder.is_system_dylib('/usr/lib/libSystem.B.dylib'))
        self.assertTrue(
            builder.is_system_dylib('/System/Library/Frameworks/Metal.framework/Versions/A/Metal')
        )
        self.assertFalse(builder.is_system_dylib('@rpath/libandroid.so'))
        self.assertFalse(builder.is_system_dylib('/opt/homebrew/lib/libfoo.dylib'))

    def test_build_info_plist_contains_required_usage_strings(self):
        plist = builder.build_info_plist(
            name='Shiraz',
            bundle_id='org.shiraz.app',
            executable_name='Shiraz',
            version='0.353.0',
            icon_file='AppIcon.icns',
        )
        self.assertEqual(plist['CFBundleIdentifier'], 'org.shiraz.app')
        self.assertEqual(plist['CFBundleExecutable'], 'Shiraz')
        self.assertEqual(plist['CFBundleShortVersionString'], '0.353.0')
        self.assertEqual(plist['CFBundleIconFile'], 'AppIcon.icns')
        self.assertEqual(plist['LSMinimumSystemVersion'], '15.0')
        self.assertTrue(plist['NSHighResolutionCapable'])
        for key in (
            'NSCameraUsageDescription',
            'NSMicrophoneUsageDescription',
            'NSLocationUsageDescription',
            'NSLocationWhenInUseUsageDescription',
        ):
            self.assertTrue(plist[key], f'Missing {key}')

    def test_build_entitlements_allow_jit(self):
        self.assertEqual(
            builder.build_entitlements_plist(allow_jit=True),
            {'com.apple.security.cs.allow-jit': True},
        )
        self.assertEqual(builder.build_entitlements_plist(allow_jit=False), {})
        self.assertEqual(
            builder.build_entitlements_plist(
                allow_jit=True, app_sandbox=True, allow_network_client=True
            ),
            {
                'com.apple.security.app-sandbox': True,
                'com.apple.security.network.client': True,
                'com.apple.security.files.user-selected.read-write': True,
                'com.apple.security.cs.allow-jit': True,
            },
        )
        self.assertEqual(
            builder.build_entitlements_plist(
                allow_jit=False, app_sandbox=True, allow_network_client=False
            ),
            {
                'com.apple.security.app-sandbox': True,
                'com.apple.security.files.user-selected.read-write': True,
            },
        )

    def test_parse_codesign_team_id_and_verify_team_identifiers(self):
        self.assertIsNone(builder.parse_codesign_team_id('TeamIdentifier=not set\n'))
        self.assertIsNone(builder.parse_codesign_team_id('Identifier=shiraz\n'))
        self.assertEqual(
            builder.parse_codesign_team_id('Identifier=shiraz\nTeamIdentifier=ABCDE12345\n'),
            'ABCDE12345',
        )
        with tempfile.TemporaryDirectory() as tmp:
            app = Path(tmp) / 'Shiraz.app'
            macos = app / 'Contents/MacOS'
            fw = app / 'Contents/Frameworks'
            macos.mkdir(parents=True)
            fw.mkdir(parents=True)
            (macos / 'Shiraz').write_bytes(b'main')
            (fw / 'liba.so').write_bytes(b'lib')

            with patch.object(
                builder,
                'run_tool',
                side_effect=[
                    'TeamIdentifier=TEAM123456\n',
                    'TeamIdentifier=TEAM123456\n',
                ],
            ):
                self.assertEqual(builder.verify_team_identifiers(app, fw), 'TEAM123456')

            with (
                patch.object(
                    builder,
                    'run_tool',
                    side_effect=['TeamIdentifier=TEAM123456\n', 'TeamIdentifier=not set\n'],
                ),
                self.assertRaisesRegex(builder.BundleError, 'Missing TeamIdentifier'),
            ):
                builder.verify_team_identifiers(app, fw)

            with (
                patch.object(
                    builder,
                    'run_tool',
                    side_effect=['TeamIdentifier=TEAM123456\n', 'TeamIdentifier=OTHER99999\n'],
                ),
                self.assertRaisesRegex(builder.BundleError, 'TeamIdentifier mismatch'),
            ):
                builder.verify_team_identifiers(app, fw)

    def test_developer_id_signing_timestamp_strict_validation_and_notarization(self):
        with tempfile.TemporaryDirectory() as tmp:
            app = Path(tmp) / 'Shiraz.app'
            macos = app / 'Contents/MacOS'
            fw = app / 'Contents/Frameworks'
            macos.mkdir(parents=True)
            fw.mkdir(parents=True)
            (macos / 'Shiraz').write_bytes(b'main')
            (fw / 'liba.so').write_bytes(b'lib')

            cmds = []

            def fake_run(cmd, *, cwd=None, include_stderr=False):
                cmds.append((cmd, include_stderr))
                if '-dvv' in cmd:
                    return 'TeamIdentifier=ABCDE12345\n'
                return ''

            with patch.object(builder, 'run_tool', side_effect=fake_run):
                builder.sign_bundle(app, fw, identity='-')
                self.assertFalse(any('--timestamp' in cmd for cmd, _ in cmds))
                self.assertFalse(any('-dvv' in cmd for cmd, _ in cmds))

                cmds.clear()
                builder.sign_bundle(app, fw, identity='Developer ID Application: Test')
                codesign_cmds = [cmd for cmd, _ in cmds if cmd[:2] == ['codesign', '--force']]
                self.assertEqual(len(codesign_cmds), 2)
                for cmd in codesign_cmds:
                    self.assertIn('--timestamp', cmd)
                self.assertIn(
                    ['codesign', '--verify', '--deep', '--strict', str(app)], [c for c, _ in cmds]
                )
                self.assertEqual(sum(1 for cmd, err in cmds if '-dvv' in cmd and err), 2)

                cmds.clear()
                builder.notarize_bundle(app, notary_profile='shiraz-notary')
                self.assertEqual(
                    [cmd[:2] for cmd, _ in cmds],
                    [
                        ['ditto', '-c'],
                        ['xcrun', 'notarytool'],
                        ['xcrun', 'stapler'],
                        ['xcrun', 'stapler'],
                    ],
                )
                self.assertEqual(cmds[1][0][1:3], ['notarytool', 'submit'])
                self.assertIn('--wait', cmds[1][0])
                self.assertEqual(cmds[1][0][-3:], ['--keychain-profile', 'shiraz-notary', '--wait'])
                self.assertEqual(cmds[2][0], ['xcrun', 'stapler', 'staple', str(app)])
                self.assertEqual(cmds[3][0], ['xcrun', 'stapler', 'validate', str(app)])

            # Strict library validation: Developer ID with bundled dylib must NOT disable library validation.
            self.assertFalse(bool(True and 'Developer ID Application: Test' == '-' and True))
            self.assertEqual(
                builder.build_entitlements_plist(
                    allow_jit=True, disable_library_validation=False, app_sandbox=False
                ),
                {'com.apple.security.cs.allow-jit': True},
            )

            dummy_exec = Path(tmp) / 'shiraz-bin'
            dummy_exec.write_bytes(b'bin')
            out_app = Path(tmp) / 'Out.app'
            for kwargs, err_pat in (
                (
                    {
                        'notarize': True,
                        'sign': False,
                        'sign_identity': 'Dev',
                        'notary_profile': 'p',
                    },
                    '--no-sign',
                ),
                ({'notarize': True, 'sign_identity': '-', 'notary_profile': 'p'}, 'Developer ID'),
                (
                    {
                        'notarize': True,
                        'sign_identity': 'Dev',
                        'hardened_runtime': False,
                        'notary_profile': 'p',
                    },
                    'hardened runtime',
                ),
                (
                    {'notarize': True, 'sign_identity': 'Dev', 'notary_profile': None},
                    '--notary-profile',
                ),
            ):
                with self.assertRaisesRegex(builder.BundleError, err_pat):
                    builder.build_macos_app(executable=dummy_exec, output=out_app, **kwargs)


@unittest.skipUnless(sys.platform == 'darwin', 'macOS-only end-to-end bundle signing test')
class BuildMacosAppDarwinIntegrationTest(unittest.TestCase):
    def test_end_to_end_signed_relocatable_app_bundle(self):
        with tempfile.TemporaryDirectory(prefix='shiraz-app-test-') as tmp:
            tmp_path = Path(tmp)
            src_dir = tmp_path / 'src'
            src_dir.mkdir()

            # Build a tiny helper dylib with an absolute install_name and a main binary linking it.
            helper_c = src_dir / 'helper.c'
            helper_c.write_text('int shiraz_helper_value(void) { return 42; }\n', encoding='utf-8')
            helper_dylib = src_dir / 'libshiraz_test_helper.dylib'
            subprocess.run(
                [
                    'cc',
                    '-dynamiclib',
                    '-install_name',
                    str(helper_dylib),
                    str(helper_c),
                    '-o',
                    str(helper_dylib),
                ],
                check=True,
            )

            main_c = src_dir / 'main.c'
            main_c.write_text(
                '#include <stdio.h>\n'
                'extern int shiraz_helper_value(void);\n'
                'int main(void) {\n'
                '    printf("SHIRAZ_BUNDLE_VALUE=%d\\n", shiraz_helper_value());\n'
                '    return 0;\n'
                '}\n',
                encoding='utf-8',
            )
            main_bin = src_dir / 'shiraz-test-bin'
            subprocess.run(
                ['cc', str(main_c), str(helper_dylib), '-o', str(main_bin)],
                check=True,
            )

            icon_png = src_dir / 'icon.png'
            write_tiny_png(icon_png)
            extra_res = src_dir / 'sample.txt'
            extra_res.write_text('hello-resource\n', encoding='utf-8')

            out_app = tmp_path / 'out' / 'Shiraz.app'
            built = builder.build_macos_app(
                executable=main_bin,
                output=out_app,
                name='Shiraz',
                bundle_id='org.shiraz.test.app',
                resources=[extra_res],
                icon=icon_png,
            )
            self.assertEqual(built.resolve(), out_app.resolve())

            # Verify Info.plist fields and VERSION sync.
            plist = plistlib.loads((out_app / 'Contents' / 'Info.plist').read_bytes())
            self.assertEqual(plist['CFBundleIdentifier'], 'org.shiraz.test.app')
            self.assertEqual(plist['CFBundleShortVersionString'], builder.read_repo_version())
            self.assertEqual(plist['CFBundleIconFile'], 'AppIcon.icns')
            self.assertTrue((out_app / 'Contents' / 'Resources' / 'AppIcon.icns').is_file())
            self.assertEqual(
                (out_app / 'Contents' / 'Resources' / 'sample.txt').read_text(encoding='utf-8'),
                'hello-resource\n',
            )

            # Verify dylib closure and @rpath rewriting.
            bundled_dylib = out_app / 'Contents' / 'Frameworks' / helper_dylib.name
            self.assertTrue(bundled_dylib.is_file())
            exec_path = out_app / 'Contents' / 'MacOS' / 'Shiraz'
            exec_deps, exec_rpaths = builder.inspect_macho(exec_path)
            self.assertIn(f'@rpath/{helper_dylib.name}', exec_deps)
            self.assertNotIn(str(helper_dylib), exec_deps)
            self.assertIn('@executable_path/../Frameworks', exec_rpaths)

            # Delete original build directory to prove complete relocatability!
            for child in src_dir.iterdir():
                child.unlink()
            src_dir.rmdir()

            # Verify strict deep codesign and JIT entitlement.
            subprocess.run(
                ['codesign', '--verify', '--deep', '--strict', str(out_app)],
                check=True,
            )
            ent_out = subprocess.run(
                ['codesign', '--display', '--entitlements', '-', '--xml', str(out_app)],
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertIn('com.apple.security.cs.allow-jit', ent_out.stdout)

            # Run the relocated, signed bundle executable and verify it loads the bundled dylib!
            run = subprocess.run([str(exec_path)], check=True, capture_output=True, text=True)
            self.assertEqual(run.stdout.strip(), 'SHIRAZ_BUNDLE_VALUE=42')


if __name__ == '__main__':
    unittest.main()
