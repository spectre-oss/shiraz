# SPDX-License-Identifier: GPL-3.0-only
import json
import os
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

from shiraz import aot_cache, spectre_daemon


class SpectreDaemonUnitTest(unittest.TestCase):
    def test_desktop_entry_mime_and_autostart_respect_xdg(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = {
                'HOME': str(root / 'home'),
                'XDG_CONFIG_HOME': str(root / 'config'),
                'XDG_DATA_HOME': str(root / 'data'),
                'XDG_CACHE_HOME': str(root / 'cache'),
                'XDG_RUNTIME_DIR': str(root / 'run'),
            }
            desktop = spectre_daemon.write_desktop_entry(
                'net.osmand.plus',
                'OsmAnd~',
                version_name='5.4.1',
                aot_compiled=True,
                env=env,
            )
            self.assertEqual(desktop, root / 'data/applications/net.osmand.plus.Shiraz.desktop')
            text = desktop.read_text(encoding='utf-8')
            self.assertIn('Version=1.5', text)
            self.assertIn('Name=OsmAnd~', text)
            self.assertIn('Icon=net.osmand.plus.Shiraz', text)
            self.assertIn('StartupWMClass=net.osmand.plus.Shiraz', text)
            self.assertIn('X-Shiraz-Package=net.osmand.plus', text)
            self.assertIn('X-Shiraz-AOT=true', text)
            self.assertIn('[Desktop Action force-stop]', text)

            mime = spectre_daemon.ensure_mime_apk_handler(env)
            self.assertTrue(Path(mime['installer_desktop']).is_file())
            mime_text = Path(mime['mimeapps']).read_text(encoding='utf-8')
            self.assertIn(
                'application/vnd.android.package-archive=org.spectreos.ShirazInstaller.desktop;',
                mime_text,
            )

            auto = spectre_daemon.sync_autostart_entry(True, env)
            self.assertEqual(auto, root / 'config/autostart/org.spectreos.Shiraz.desktop')
            self.assertTrue(auto.is_file())
            spectre_daemon.sync_autostart_entry(False, env)
            self.assertFalse(auto.exists())

    def test_memory_warmer_maps_and_releases_cleanly(self):
        with tempfile.TemporaryDirectory() as tmp:
            sample = Path(tmp) / 'blob.bin'
            sample.write_bytes(b'S' * (2 * 1024 * 1024))
            warmer = spectre_daemon.MemoryWarmer()
            files, total = warmer.warm([sample])
            self.assertEqual(files, 1)
            self.assertEqual(total, 2 * 1024 * 1024)
            self.assertEqual(warmer.warm_files, 1)
            self.assertEqual(warmer.warm_ram_mb, 2)
            warmer.release()
            self.assertEqual(warmer.warm_files, 0)
            self.assertEqual(warmer.warm_ram_mb, 0)

    def test_fallback_png_is_valid_png(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / 'icon.png'
            spectre_daemon._write_fallback_png(out, 'Delta Chat', size=64)
            data = out.read_bytes()
            self.assertTrue(data.startswith(b'\x89PNG\r\n\x1a\n'))
            self.assertGreater(len(data), 100)

    def test_daemon_ipc_status_configure_and_shutdown(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = dict(
                os.environ,
                HOME=str(root / 'home'),
                XDG_CONFIG_HOME=str(root / 'config'),
                XDG_DATA_HOME=str(root / 'data'),
                XDG_CACHE_HOME=str(root / 'cache'),
                XDG_RUNTIME_DIR=str(root / 'run'),
            )
            with mock.patch.dict(os.environ, env, clear=True):
                daemon = spectre_daemon.ShirazDaemon(
                    prewarm_memory=False,
                    aot_enabled=False,
                )
                thread = threading.Thread(target=daemon.serve_forever, daemon=True)
                thread.start()
                try:
                    deadline = time.monotonic() + 5.0
                    while time.monotonic() < deadline and not daemon.sock_path.exists():
                        time.sleep(0.05)
                    self.assertTrue(daemon.sock_path.exists())

                    st = spectre_daemon.ctl_request({'cmd': 'status'})
                    self.assertTrue(st['ok'])
                    self.assertIn(st['status']['state'], ('starting', 'warming', 'ready'))

                    cfg = spectre_daemon.ctl_request(
                        {
                            'cmd': 'configure',
                            'width': 400,
                            'height': 832,
                            'wayland_display': 'wayland-9',
                        }
                    )
                    self.assertTrue(cfg['ok'])
                    self.assertEqual(daemon.width, 400)
                    self.assertEqual(daemon.height, 832)
                    self.assertEqual(daemon.wayland_display, 'wayland-9')

                    sh = spectre_daemon.ctl_request({'cmd': 'shutdown'})
                    self.assertTrue(sh['ok'])
                finally:
                    thread.join(timeout=5.0)
                self.assertFalse(thread.is_alive())
                self.assertFalse(daemon.sock_path.exists())
                final_status = json.loads(daemon.status_path.read_text(encoding='utf-8'))
                self.assertEqual(final_status['state'], 'disabled')

    def test_collect_warm_files_returns_existing_runtime_files(self):
        files = aot_cache.collect_warm_files()
        self.assertTrue(all(p.is_file() for p in files))

    def test_collect_warm_files_skips_software_gl_and_prioritizes_app_libs(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            host = root / 'host'
            cache = root / 'cache'
            (root / '.local/lib').mkdir(parents=True)
            (root / '.local/lib/libLLVM-15.so.1').write_bytes(b'L' * 4096)
            (root / '.local/lib/swrast_dri.so').write_bytes(b'S' * 4096)
            (root / '.local/lib/libz3.so.4').write_bytes(b'Z' * 4096)
            (root / '.local/lib/libSDL2-2.0.so.0').write_bytes(b'D' * 1024)
            app_lib = root / 'build/runs/deadbeef/processes/abcd/app_lib'
            app_lib.mkdir(parents=True)
            native_so = app_lib / 'libnative-utils.so'
            native_so.write_bytes(b'N' * 2048)

            with mock.patch.dict(os.environ, {}, clear=False):
                os.environ.pop('LIBGL_ALWAYS_SOFTWARE', None)
                files = aot_cache.collect_warm_files(cache, root=root, host=host, max_bytes=3500)
            names = [p.name for p in files]
            self.assertIn('libnative-utils.so', names)
            self.assertIn('libSDL2-2.0.so.0', names)
            self.assertNotIn('libLLVM-15.so.1', names)
            self.assertNotIn('swrast_dri.so', names)
            self.assertNotIn('libz3.so.4', names)
            self.assertLess(names.index('libnative-utils.so'), names.index('libSDL2-2.0.so.0'))

    def test_resolve_wayland_display_detects_live_socket(self):
        import socket

        with tempfile.TemporaryDirectory() as tmp:
            rt = Path(tmp)
            sock_path = rt / 'wayland-1'
            srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                srv.bind(str(sock_path))
                env = dict(os.environ, XDG_RUNTIME_DIR=str(rt))
                env.pop('WAYLAND_DISPLAY', None)
                with mock.patch.dict(os.environ, env, clear=True):
                    daemon = spectre_daemon.ShirazDaemon(prewarm_memory=False, aot_enabled=False)
                    self.assertEqual(daemon._resolve_wayland_display(), 'wayland-1')
            finally:
                srv.close()

    def test_warm_pool_payload_encoding_and_direct_control(self):
        import struct
        from shiraz.warm_pool import DirectProcessControl, encode_handoff_payload

        payload = encode_handoff_payload(
            data_dir='/tmp/data',
            app_lib_dir='/tmp/lib',
            cp_apk='/tmp/app.apk',
            env_pairs=[('WAYLAND_DISPLAY', 'wayland-1')],
            prop_pairs=[('log.tag', 'INFO')],
            activity_args=['pkg', 'App', 'Act'],
        )
        pos = 0

        def take_u32():
            nonlocal pos
            (val,) = struct.unpack_from('>I', payload, pos)
            pos += 4
            return val

        def take_str():
            nonlocal pos
            n = take_u32()
            s = payload[pos : pos + n].decode('utf-8')
            pos += n
            return s

        self.assertEqual(take_str(), '/tmp/data')
        self.assertEqual(take_str(), '/tmp/lib')
        self.assertEqual(take_str(), '/tmp/app.apk')
        self.assertEqual(take_u32(), 1)
        self.assertEqual((take_str(), take_str()), ('WAYLAND_DISPLAY', 'wayland-1'))
        self.assertEqual(take_u32(), 1)
        self.assertEqual((take_str(), take_str()), ('log.tag', 'INFO'))
        self.assertEqual(take_u32(), 3)
        self.assertEqual([take_str(), take_str(), take_str()], ['pkg', 'App', 'Act'])
        self.assertEqual(pos, len(payload))

        ctrl = DirectProcessControl(4242)
        self.assertEqual(ctrl.reported_pid(), 4242)
        with self.assertRaises(PermissionError):
            ctrl.terminate(9999)
        ctrl.close()
        self.assertIsNone(ctrl.reported_pid())

    def test_warm_pool_darwin_command_and_availability(self):
        from shiraz.warm_pool import build_standby_command, warm_pool_available

        with tempfile.TemporaryDirectory(prefix='shiraz-wp-darwin-') as tmp:
            root = Path(tmp)
            host = root / 'context/art_standalone/out/host/darwin-x86'
            (root / 'build/macos').mkdir(parents=True)
            (root / 'build/macos/libshiraz-warm-pool.so').write_bytes(b'stub')
            (root / 'build/shiraz-framework.jar').write_bytes(b'jar')
            (root / 'build/macos/libEGL.dylib').write_bytes(b'egl')
            (root / 'build/macos/libshiraz-guest.so').write_bytes(b'guest')
            self.assertTrue(warm_pool_available(root, system='Darwin'))
            self.assertFalse(warm_pool_available(root, system='Linux'))
            self.assertFalse(warm_pool_available(root, system='Windows'))

            cmd, env = build_standby_command(
                root=root,
                host=host,
                control_fd=7,
                environ={'SHIRAZ_GUEST_LOADER': '1'},
                system='Darwin',
            )
            self.assertIn('-Xint', cmd)
            self.assertIn('-Xusejit:false', cmd)
            self.assertNotIn('LD_PRELOAD', env)
            self.assertTrue(any(arg.startswith('-XX:NativeBridge=') for arg in cmd))
            self.assertTrue(
                any(
                    arg.startswith('-Djava.library.path=') and str(root / 'build/macos') in arg
                    for arg in cmd
                )
            )
            self.assertEqual(env['FONTCONFIG_FILE'], str(root / '.local/etc/fonts/fonts.conf'))
            self.assertEqual(env['SHIRAZ_EGL_LIBRARY'], str(root / 'build/macos/libEGL.dylib'))

    def test_collect_warm_files_includes_symlinked_build_libs_and_warm_pool_jar(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            host = root / 'host'
            cache = root / 'cache'
            (root / '.local/lib').mkdir(parents=True)
            (root / 'build').mkdir(parents=True)
            real_gpu = root / '.local/lib/libshiraz-gpu.so'
            real_gpu.write_bytes(b'G' * 4096)
            os.symlink(real_gpu, root / 'build/libshiraz-gpu.so')
            warm_jar = root / 'build/shiraz-warm-pool.jar'
            warm_jar.write_bytes(b'W' * 1024)
            other_so = root / '.local/lib/libother.so'
            other_so.write_bytes(b'O' * 4096)

            with (
                mock.patch.object(aot_cache, 'host_system', return_value='Linux'),
                mock.patch.dict(os.environ, {}, clear=False),
            ):
                files = aot_cache.collect_warm_files(cache, root=root, host=host, max_bytes=6000)
            names = [p.name for p in files]
            self.assertIn('libshiraz-gpu.so', names)
            self.assertIn('shiraz-warm-pool.jar', names)
            self.assertNotIn('libother.so', names)

    def test_aot_common_flags_include_arm64_baseline_features(self):
        arm_flags = aot_cache._common_dex2oat_flags(Path('/host'), 'arm64')
        x86_flags = aot_cache._common_dex2oat_flags(Path('/host'), 'x86_64')
        self.assertIn('--instruction-set-features=-a53,-crc,-lse,-fp16,-dotprod', arm_flags)
        self.assertFalse(any(f.startswith('--instruction-set-features=') for f in x86_flags))

    def test_warm_pool_detect_big_cpus_and_standby_xms_and_staged_odex(self):
        from shiraz.warm_pool import build_standby_command, detect_big_cpus

        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            het = base / 'het'
            for i in range(4):
                p = het / f'cpu{i}/cpufreq'
                p.mkdir(parents=True)
                (p / 'cpuinfo_max_freq').write_text('1766400\n')
            for i in range(4, 8):
                p = het / f'cpu{i}/cpufreq'
                p.mkdir(parents=True)
                (p / 'cpuinfo_max_freq').write_text('2649600\n')
            self.assertEqual(detect_big_cpus(het), (4, 5, 6, 7))

            hom = base / 'hom'
            for i in range(4):
                p = hom / f'cpu{i}/cpufreq'
                p.mkdir(parents=True)
                (p / 'cpuinfo_max_freq').write_text('3000000\n')
            self.assertEqual(detect_big_cpus(hom), ())

            root = base / 'root'
            host = base / 'host'
            aot = base / 'aot'
            (root / 'build').mkdir(parents=True)
            fw = root / 'build/shiraz-framework.jar'
            wp = root / 'build/shiraz-warm-pool.jar'
            fw.write_bytes(b'fw')
            wp.write_bytes(b'wp')
            isa = {'x86_64': 'x86_64', 'aarch64': 'arm64', 'arm64': 'arm64'}.get(
                os.uname().machine, 'x86_64'
            )
            oat_dir = aot / 'stage' / 'oat' / isa
            oat_dir.mkdir(parents=True)
            os.symlink(fw.resolve(), aot / 'stage/shiraz-framework.jar')
            os.symlink(wp.resolve(), aot / 'stage/shiraz-warm-pool.jar')
            (oat_dir / 'shiraz-framework.odex').write_bytes(b'\x7fELF' + b'\x00' * 32)
            (oat_dir / 'shiraz-warm-pool.odex').write_bytes(b'\x7fELF' + b'\x00' * 32)
            cmd, _ = build_standby_command(
                root=root,
                host=host,
                aot_dir=aot,
                control_fd=9,
                environ={'SHIRAZ_FAST_GC': '1'},
                system='Linux',
            )
            self.assertIn('-Xms96m', cmd)
            self.assertIn('-XX:HeapMinFree=16m', cmd)
            self.assertIn('-XX:HeapMaxFree=64m', cmd)
            cp_val = cmd[cmd.index('-cp') + 1]
            self.assertIn(str(aot / 'stage/shiraz-warm-pool.jar'), cp_val)

    def test_nix_env_recovers_loader_and_prepend_path(self):
        from shiraz import nix_env

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'bin').mkdir()
            (root / '.local/lib-nix').mkdir(parents=True)
            fake_loader = root / 'ld-linux-test.so.1'
            fake_loader.write_bytes(b'\x7fELF')
            fake_lib_dir = root / 'nix-lib'
            fake_lib_dir.mkdir()
            (root / 'bin/_shiraz-env.sh').write_text(
                f'export SHIRAZ_RUNTIME_LOADER="{fake_loader}"\n'
                f'export SHIRAZ_PREPEND_LIBRARY_PATH="{fake_lib_dir}"\n',
                encoding='utf-8',
            )
            target = {}
            with (
                mock.patch.object(nix_env.sys, 'platform', 'linux'),
                mock.patch.object(nix_env, '_is_nixos_stub_ld', return_value=True),
                mock.patch.object(
                    nix_env, '_live_loader_from_proc_maps', return_value=str(fake_loader)
                ),
            ):
                nix_env.ensure_nix_runtime_env(target, root=root)
            self.assertEqual(target['SHIRAZ_RUNTIME_LOADER'], str(fake_loader))
            self.assertIn(str(fake_lib_dir), target['SHIRAZ_PREPEND_LIBRARY_PATH'])
            self.assertEqual(target['SHIRAZ_LOCAL_LIB_DIR'], str(root / '.local/lib-nix'))
            self.assertEqual(target['SHIRAZ_FAST_INSPECT'], '1')
            self.assertEqual(target['SHIRAZ_CACHE_NATIVE_LIBS'], '1')

    def test_persistent_label_cache_roundtrip(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = {'XDG_CACHE_HOME': str(root / 'cache')}
            spectre_daemon._LABEL_CACHE[('chat.delta', 'abc123')] = 'Delta Chat'
            spectre_daemon._save_disk_label_cache(env)
            spectre_daemon._LABEL_CACHE.pop(('chat.delta', 'abc123'), None)
            spectre_daemon._DISK_LABEL_LOADED.clear()
            spectre_daemon._load_disk_label_cache(env)
            self.assertEqual(
                spectre_daemon._LABEL_CACHE.get(('chat.delta', 'abc123')), 'Delta Chat'
            )

    def test_collect_warm_files_darwin_includes_macos_dylibs(self):
        with tempfile.TemporaryDirectory(prefix='shiraz-warm-darwin-') as tmp:
            root = Path(tmp)
            host = root / 'host'
            (host / 'bin').mkdir(parents=True)
            (host / 'bin/dalvikvm').write_bytes(b'vm')
            (host / 'lib64').mkdir(parents=True)
            (host / 'lib64/libicuuc.78.dylib').write_bytes(b'icu')
            (root / 'build/macos').mkdir(parents=True)
            (root / 'build/macos/libEGL.dylib').write_bytes(b'egl')
            (root / 'build/macos/libshiraz-host.so').write_bytes(b'host')
            with mock.patch.object(aot_cache, 'host_system', return_value='Darwin'):
                files = aot_cache.collect_warm_files(root / 'cache', root=root, host=host)
            names = {p.name for p in files}
            self.assertIn('dalvikvm', names)
            self.assertIn('libicuuc.78.dylib', names)
            self.assertIn('libEGL.dylib', names)
            self.assertIn('libshiraz-host.so', names)


if __name__ == '__main__':
    unittest.main()
