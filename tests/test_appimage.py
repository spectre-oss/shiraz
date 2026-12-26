# SPDX-License-Identifier: GPL-3.0-only
import importlib.util
from pathlib import Path
import tempfile
import shutil
import subprocess
import sys
import struct
import unittest
from unittest.mock import patch
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('build_appimage', ROOT / 'scripts/build_appimage.py')
packaging = importlib.util.module_from_spec(spec)
spec.loader.exec_module(packaging)


class AppImageTests(unittest.TestCase):
    def test_rust_launcher_must_match_architecture_and_version_without_execution(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / 'shiraz-app'
            header = bytearray(64)
            header[:6] = b'\x7fELF\x02\x01'
            struct.pack_into('<H', header, 18, 183)
            path.write_bytes(header + b'Shiraz Rust AppImage launcher 2.3.40\n')
            packaging.require_rust_launcher(path, 'aarch64', '2.3.40')
            for architecture, version in [('x86_64', '2.3.40'), ('aarch64', '2.3.4')]:
                with self.assertRaises(RuntimeError):
                    packaging.require_rust_launcher(path, architecture, version)
            path.write_bytes(header)
            with self.assertRaises(RuntimeError):
                packaging.require_rust_launcher(path, 'aarch64', '2.3.40')

    def test_art_fallback_only_for_known_nix_art_layout(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            store = root / 'store'
            runtime = store / 'runtime'
            host = runtime / 'context/art_standalone/out/host/linux-x86/lib64'
            host.mkdir(parents=True)
            (host / 'libjavacore.so').touch()
            linked = root / 'linked'
            linked.symlink_to(host)
            self.assertIsNone(packaging.nix_art_libraries(linked, store))
            deps = runtime / '.local/lib-nix'
            deps.mkdir(parents=True)
            self.assertEqual(packaging.nix_art_libraries(linked, store), deps.resolve())
            alias = root / 'store-link'
            alias.symlink_to(store, target_is_directory=True)
            self.assertEqual(packaging.nix_art_libraries(linked, alias), deps.resolve())
            self.assertIsNone(packaging.nix_art_libraries(linked, host / 'libjavacore.so'))
            self.assertIsNone(packaging.nix_art_libraries(linked, root / 'other'))
            self.assertIsNone(packaging.nix_art_libraries(runtime, store))
            deps.rmdir()
            deps.symlink_to(root)
            self.assertIsNone(packaging.nix_art_libraries(linked, store))

    @unittest.skipUnless(
        sys.platform.startswith('linux') and shutil.which('cc'),
        'Linux /proc mappings and native fixture compiler required',
    )
    def test_bionic_libc_mapping_and_aliases_survive_relocation(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            source = root / 'fixture.c'
            source.write_text('int bridge_marker(void) { return 73; }\n')
            library = root / 'fixture.so'
            subprocess.run(['cc', '-shared', '-fPIC', str(source), '-o', str(library)], check=True)
            libraries = packaging.Libraries(root / 'AppDir')
            with patch.object(libraries, 'scan'):
                libraries.add(library, 'libc_bio.so')
                libraries.add(library, 'libc_bio.so.0')
            before = packaging.sha256(library)
            packaging.package_bionic_libc(libraries)
            relocated = root / 'relocated'
            (root / 'AppDir').rename(relocated)
            lib = relocated / 'usr/lib'
            for name in ('libc_bio.so', 'libc_bio.so.0'):
                self.assertEqual(packaging.sha256(lib / name), before)
                self.assertEqual((lib / name).resolve(), lib / 'bionic/libc.so')
            # Inspect the real kernel mapping, not a mocked path resolver.
            script = """import ctypes,sys
from pathlib import Path
lib=ctypes.CDLL(sys.argv[1])
assert lib.bridge_marker()==73
assert str(Path(sys.argv[1]).resolve()) in Path('/proc/self/maps').read_text()
"""
            subprocess.run([sys.executable, '-c', script, str(lib / 'libc_bio.so.0')], check=True)
            self.assertFalse((lib / 'libc.so').exists())

    def test_bionic_libc_layout_does_not_replace_existing_destination(self):
        with tempfile.TemporaryDirectory() as work:
            libraries = packaging.Libraries(Path(work) / 'AppDir')
            directory = libraries.directory
            (directory / 'libc_bio.so.0').write_bytes(b'bridge')
            (directory / 'bionic').mkdir()
            (directory / 'bionic/libc.so').write_bytes(b'existing')
            with self.assertRaisesRegex(RuntimeError, 'Conflicting Bionic'):
                packaging.package_bionic_libc(libraries)
            self.assertEqual((directory / 'bionic/libc.so').read_bytes(), b'existing')

    def report(self):
        return {
            'host_native_candidate': True,
            'native_abis': [],
            'manifest': {
                'package': 'org.example.app',
                'min_sdk': '21',
                'launcher_activities': [{'target': 'org.example.app.Main'}],
            },
        }

    def test_appimage_sdk_comes_from_the_matching_host_builder(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            tool = root / 'build/shiraz-appimage-framework'
            tool.parent.mkdir()
            header = bytearray(64)
            header[:6] = b'\x7fELF\x02\x01'
            struct.pack_into('<H', header, 18, 183)
            tool.write_bytes(header)
            with (
                patch.object(packaging, 'ROOT', root),
                patch.object(
                    packaging.subprocess,
                    'check_output',
                    return_value='Shiraz Rust AppImage framework 1.2.3 SDK 32\n',
                ) as query,
            ):
                self.assertEqual(packaging.framework_builder('aarch64', '1.2.3'), (tool, 32))
                query.assert_called_once_with([tool, '--version'], text=True, timeout=10)
                with self.assertRaises(RuntimeError):
                    packaging.framework_builder('aarch64', '1.2.4')
                tool.rename(root / 'foreign')
                tool.symlink_to(root / 'foreign')
                query.reset_mock()
                with self.assertRaises(RuntimeError):
                    packaging.framework_builder('aarch64', '1.2.3')
                query.assert_not_called()

    def test_managed_sdk_accepts_only_supported_minimum_versions(self):
        report = self.report()
        for minimum in ('28', '31', '32'):
            report['manifest']['min_sdk'] = minimum
            self.assertEqual(
                packaging.validate_report(report, runtime_api=32)[0], 'org.example.app'
            )
        for minimum in ('33', 'invalid', '9' * 20000):
            report['manifest']['min_sdk'] = minimum
            with self.assertRaises(packaging.FormatError):
                packaging.validate_report(report, runtime_api=32)

    def test_rejects_unlaunchable_or_incompatible_apks(self):
        self.assertEqual(
            packaging.validate_report(self.report()),
            ['org.example.app', 'android.app.Application', 'org.example.app.Main'],
        )
        for minimum in ('28', 'not-an-api'):
            report = self.report()
            report['manifest']['min_sdk'] = minimum
            with self.assertRaises(packaging.FormatError):
                packaging.validate_report(report)
        for key, value in [
            ('application_enabled', 'false'),
            ('package', 'bad\npackage'),
            ('launcher_activities', []),
        ]:
            report = self.report()
            report['manifest'][key] = value
            with self.assertRaises(packaging.FormatError):
                packaging.validate_report(report)
        report = self.report()
        report['native_abis'] = ['arm64-v8a']
        with self.assertRaises(packaging.FormatError):
            packaging.validate_report(report)

    def test_arm64_requires_matching_native_abi(self):
        report = self.report()
        report['native_abis'] = ['arm64-v8a']
        self.assertEqual(packaging.validate_report(report, 'aarch64')[0], 'org.example.app')
        report['native_abis'] = ['x86_64']
        with self.assertRaises(packaging.FormatError):
            packaging.validate_report(report, 'aarch64')

    def test_rejects_mixed_architecture_package_elf(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / 'library.so'
            header = bytearray(64)
            header[:6] = b'\x7fELF\x02\x01'
            struct.pack_into('<H', header, 18, 183)
            path.write_bytes(header)
            packaging.require_architecture(path, 'aarch64')
            with self.assertRaisesRegex(RuntimeError, 'architecture mismatch'):
                packaging.require_architecture(path, 'x86_64')

    def test_cached_tool_must_match_pinned_hash_before_execution(self):
        with tempfile.TemporaryDirectory() as work:
            cache = Path(work)
            (cache / 'appimagetool').write_bytes(b'not the trusted tool')
            with patch.object(packaging.urllib.request, 'urlopen') as network:
                with self.assertRaisesRegex(RuntimeError, 'checksum mismatch'):
                    packaging.fetch('appimagetool', cache)
                network.assert_not_called()

    def test_conflicting_dependency_names_fail_instead_of_silent_replacement(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            first = root / 'first'
            second = root / 'second'
            first.write_bytes(b'one')
            second.write_bytes(b'two')
            libraries = packaging.Libraries(root / 'AppDir')
            with patch.object(libraries, 'scan'):
                libraries.add(first, 'libx.so')
                libraries.add(first, 'libx-alias.so')
                self.assertEqual((libraries.directory / 'libx-alias.so').read_bytes(), b'one')
                self.assertFalse((libraries.directory / 'libx-alias.so').readlink().is_absolute())
                with self.assertRaisesRegex(RuntimeError, 'Conflicting library'):
                    libraries.add(second, 'libx.so')
                with self.assertRaisesRegex(RuntimeError, 'Invalid library'):
                    libraries.add(first, '../outside')

    def test_runtime_library_path_overrides_embedded_build_paths(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            local = root / 'runtime'
            local.mkdir()
            selected = local / 'libdep.so.0'
            selected.write_bytes(b'\x7fELFpayload')
            source = root / 'libcaller.so'
            source.write_bytes(b'\x7fELFcaller')
            libraries = packaging.Libraries(root / 'AppDir')
            libraries.env['LD_LIBRARY_PATH'] = str(local)
            result = SimpleNamespace(
                returncode=0, stdout='libdep.so.0 => /system/libdep.so.0 (0x123)\n'
            )
            with (
                patch.object(packaging.subprocess, 'run', return_value=result),
                patch.object(libraries, 'add') as add,
            ):
                libraries.scan(source)
                add.assert_called_once_with(selected, 'libdep.so.0')

    def test_host_egl_is_not_replaced_by_android_lookup_alias(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            build = root / 'build'
            system = root / 'system'
            build.mkdir()
            system.mkdir()
            alias = build / 'libEGL.so.1'
            alias.write_bytes(b'\x7fELFbridge')
            driver = system / 'libEGL.so.1'
            driver.write_bytes(b'\x7fELFdriver')
            caller = root / 'caller.so'
            caller.write_bytes(b'\x7fELFcaller')
            with patch.dict('os.environ', SHIRAZ_SYSTEM_LIBRARY_PATH=str(system)):
                libraries = packaging.Libraries(root / 'AppDir')
                libraries.env['LD_LIBRARY_PATH'] = str(build)
                result = SimpleNamespace(returncode=0, stdout=f'libEGL.so.1 => {alias} (0x123)\n')
                with patch.object(packaging.subprocess, 'run', return_value=result):
                    libraries.scan(caller)
                    libraries.system('libEGL.so.1')
            self.assertEqual(
                (libraries.directory / 'libEGL.so.1').read_bytes(), driver.read_bytes()
            )

    def test_explicit_system_roots_also_control_transitive_resolution(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            system = root / 'selected-system'
            system.mkdir()
            selected = system / 'libudev.so.1'
            selected.write_bytes(b'\x7fELFselected')
            source = root / 'caller.so'
            source.write_bytes(b'\x7fELFcaller')
            with patch.dict('os.environ', SHIRAZ_SYSTEM_LIBRARY_PATH=str(system)):
                libraries = packaging.Libraries(root / 'AppDir')
            result = SimpleNamespace(
                returncode=0, stdout='libudev.so.1 => /other-system/libudev.so.1 (0x123)\n'
            )
            with (
                patch.object(packaging.subprocess, 'run', return_value=result),
                patch.object(libraries, 'add') as add,
            ):
                libraries.scan(source)
                add.assert_called_once_with(selected, 'libudev.so.1')

    def test_transitive_reference_reuses_selected_soname(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            first = root / 'first'
            second = root / 'second'
            first.write_bytes(b'one')
            second.write_bytes(b'two')
            libraries = packaging.Libraries(root / 'AppDir')
            with patch.object(libraries, 'scan'):
                libraries.add(first, 'libdep.so.0')
            caller = root / 'caller.so'
            caller.write_bytes(b'\x7fELFcaller')
            result = SimpleNamespace(returncode=0, stdout=f'libdep.so.0 => {second} (0x123)\n')
            with patch.object(packaging.subprocess, 'run', return_value=result):
                libraries.scan(caller)
            self.assertEqual((libraries.directory / 'libdep.so.0').read_bytes(), b'one')
            with self.assertRaisesRegex(RuntimeError, 'Conflicting library'):
                libraries.add(second, 'libdep.so.0')

    def test_remove_read_only_staging_preserves_symlink_targets(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            stage = root / 'stage'
            outside = root / 'outside'
            outside.mkdir()
            (outside / 'keep').write_text('keep')
            nested = stage / 'share' / 'xkb'
            nested.mkdir(parents=True)
            (nested / 'data').write_text('data')
            (stage / 'external').symlink_to(outside, target_is_directory=True)
            nested.chmod(0o555)
            nested.parent.chmod(0o555)
            packaging.remove_staging_tree(stage)
            self.assertFalse(stage.exists())
            self.assertEqual((outside / 'keep').read_text(), 'keep')
            stage.symlink_to(outside, target_is_directory=True)
            with self.assertRaisesRegex(RuntimeError, 'symlink'):
                packaging.remove_staging_tree(stage)

    def test_digitalis_validation_bundling_and_mixed_guest_arch_verification(self):
        report = self.report()
        report['native_abis'] = ['arm64-v8a']
        self.assertTrue(packaging.needs_digitalis(report, 'x86_64'))
        self.assertFalse(packaging.needs_digitalis(report, 'aarch64'))
        self.assertEqual(
            packaging.validate_report(report, 'x86_64', allow_digitalis=True)[0],
            'org.example.app',
        )
        # 32-bit ARM stays rejected even with Digitalis enabled.
        report['native_abis'] = ['armeabi-v7a']
        self.assertFalse(packaging.needs_digitalis(report, 'x86_64'))
        with self.assertRaises(packaging.FormatError):
            packaging.validate_report(report, 'x86_64', allow_digitalis=True)

        def make_elf(machine):
            header = bytearray(64)
            header[:6] = b'\x7fELF\x02\x01'
            struct.pack_into('<HH', header, 16, 3, machine)
            return bytes(header)

        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            dig_src = root / 'digitalis-src'
            dig_src.mkdir()
            (dig_src / 'libberberis_arm64.so').write_bytes(make_elf(62))
            with self.assertRaisesRegex(RuntimeError, 'Incomplete Digitalis'):
                packaging.resolve_digitalis_dir(dig_src, required=True)
            for name in (
                'libberberis_proxy_libc.so',
                'libberberis_proxy_libm.so',
                'libberberis_proxy_libandroid.so',
            ):
                (dig_src / name).write_bytes(make_elf(62))
            (root / 'context/digitalis').mkdir(parents=True)
            (root / 'context/digitalis/NOTICE').write_text('Berberis Apache-2.0 notice\n')

            appdir = root / 'AppDir'
            libraries = packaging.Libraries(appdir)
            meta = packaging.bundle_digitalis(
                appdir, libraries, dig_src, scan_dependencies=False, root=root
            )
            self.assertTrue(meta['enabled'])
            self.assertEqual(meta['bridge'], 'usr/lib/digitalis/libberberis_arm64.so')
            self.assertEqual(len(meta['libraries']), 4)
            self.assertTrue(
                (appdir / 'usr/share/shiraz/licenses/digitalis/context_digitalis_NOTICE').is_file()
            )
            # Add a guest ARM64 library under usr/android-lib and a host x86_64 binary under usr/bin.
            (appdir / 'usr/android-lib').mkdir(parents=True)
            (appdir / 'usr/android-lib/libapp.so').write_bytes(make_elf(183))
            (appdir / 'usr/bin').mkdir(parents=True)
            (appdir / 'usr/bin/shiraz-app').write_bytes(make_elf(62))
            packaging.validate_bundle_architectures(appdir, 'x86_64', digitalis_enabled=True)
            # Without digitalis_enabled, ARM64 guest ELF under x86_64 bundle must fail.
            with self.assertRaisesRegex(RuntimeError, 'architecture mismatch'):
                packaging.validate_bundle_architectures(appdir, 'x86_64', digitalis_enabled=False)
            # Even with digitalis_enabled, x86_64 guest lib in usr/android-lib must fail.
            (appdir / 'usr/android-lib/libwrong.so').write_bytes(make_elf(62))
            with self.assertRaisesRegex(RuntimeError, 'architecture mismatch'):
                packaging.validate_bundle_architectures(appdir, 'x86_64', digitalis_enabled=True)

    def test_libraries_prefers_art_host_liblog_over_ndk_build_liblog(self):
        def make_elf(tag):
            header = bytearray(64)
            header[:6] = b'\x7fELF\x02\x01'
            struct.pack_into('<HH', header, 16, 3, 62)
            return bytes(header) + tag

        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            (root / 'build').mkdir()
            (root / '.local/lib').mkdir(parents=True)
            host_lib64 = root / 'host-art/lib64'
            host_lib64.mkdir(parents=True)
            ndk_log = root / 'build/liblog.so'
            art_log = host_lib64 / 'liblog.so'
            art_lib = host_lib64 / 'libart.so'
            ndk_log.write_bytes(make_elf(b'ndk-log'))
            art_log.write_bytes(make_elf(b'art-log'))
            art_lib.write_bytes(make_elf(b'art'))
            appdir = root / 'AppDir'
            fake_ldd_out = f'\tliblog.so => {ndk_log} (0x00007f0000001000)\n'
            with (
                patch.object(packaging, 'ROOT', root),
                patch.object(packaging, 'HOST', root / 'host-art'),
                patch.object(
                    packaging.subprocess,
                    'run',
                    return_value=SimpleNamespace(stdout=fake_ldd_out, returncode=0),
                ),
            ):
                libraries = packaging.Libraries(appdir)
                libraries.add(art_lib)
                libraries.add(art_log)
            self.assertEqual(
                libraries.sources['liblog.so']['sha256'],
                packaging.sha256(art_log),
            )
