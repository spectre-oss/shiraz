# SPDX-License-Identifier: GPL-3.0-only
"""Native launcher contract tests. /usr/bin/true replaces ART only in these fixtures."""

import fcntl
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


@unittest.skipUnless((ROOT / 'build/shiraz-app').is_file(), 'make build/shiraz-app first')
class AppImageLauncherTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='shiraz launcher ')
        self.root = Path(self.tmp.name)
        self.app = self.root / 'App Dir'
        self.share = self.app / 'usr/share/shiraz'
        self.share.mkdir(parents=True)
        self.bin = self.app / 'usr/bin'
        self.bin.mkdir(parents=True)
        self.exe = self.bin / 'shiraz-app'
        shutil.copy2(ROOT / 'build/shiraz-app', self.exe)
        lib = self.app / 'usr/lib'
        lib.mkdir()
        loader = next(
            (
                p
                for p in (
                    Path('/lib64/ld-linux-x86-64.so.2'),
                    Path('/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2'),
                    Path('/usr/lib/ld-linux-x86-64.so.2'),
                )
                if p.is_file()
            ),
            None,
        )
        if loader is None:
            self.skipTest('x86_64 glibc loader unavailable')
        (lib / 'ld-linux-x86-64.so.2').symlink_to(loader.resolve())
        (lib / 'libart-compiler.so').touch()
        for path in ['usr/art/bin/dalvikvm', 'usr/bin/dex2oat']:
            p = self.app / path
            p.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2('/usr/bin/true', p)
        for name in (
            'core-oj-hostdex.jar',
            'core-libart-hostdex.jar',
            'okhttp-hostdex.jar',
            'bouncycastle-hostdex.jar',
            'wolfssljni-hostdex.jar',
        ):
            p = self.app / 'usr/art/framework' / name
            p.parent.mkdir(parents=True, exist_ok=True)
            p.touch()
        for name in (
            'original.apk',
            'shiraz-framework.jar',
            'framework-res.apk',
            'fonts.conf',
            'cacerts.jks',
            'espeak-ng-data/phondata',
        ):
            p = self.share / name
            p.parent.mkdir(parents=True, exist_ok=True)
            p.touch()
        (self.share / 'application.properties').write_text('package=org.shiraz.test\n')
        self.launch = self.share / 'launch.properties'
        self.write_launch('a' * 64)
        self.data = self.root / 'data #=حافظ'
        self.cache = self.root / 'cache'
        self.state = self.root / 'state files'
        self.env = dict(
            os.environ,
            HOME=str(self.root / 'home'),
            XDG_CACHE_HOME=str(self.cache),
            XDG_STATE_HOME=str(self.state),
            XDG_DATA_HOME=str(self.root / 'local data'),
            SHIRAZ_ART_MODE='jit',
        )
        self.env.pop('SHIRAZ_ART_HEAP_MB', None)

    def tearDown(self):
        self.tmp.cleanup()

    def write_launch(self, digest):
        self.launch.write_text(
            'package=org.shiraz.test\napplication=android.app.Application\nactivity=org.shiraz.test.Main\nsha256='
            + digest
            + '\nversion=1.2.3\n'
        )

    def run_launcher(self, *args):
        return subprocess.run(
            [str(self.exe), '--data-dir', str(self.data), *args],
            env=self.env,
            capture_output=True,
            text=True,
            timeout=10,
        )

    def test_offline_blocks_native_network_and_children_but_keeps_unix_ipc(self):
        compiler = shutil.which('cc')
        if not compiler:
            self.skipTest('C compiler unavailable')
        source = self.root / 'network-probe.c'
        source.write_text(r"""
#include <sys/socket.h>
#include <sys/wait.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <errno.h>
#include <stdlib.h>
int main(void) {
    int offline=getenv("EXPECT_OFFLINE")!=0;
    const char* inherited=getenv("INHERITED_SOCKET");
    if(inherited) {
        int type;socklen_t size=sizeof(type);
        if(getsockopt(atoi(inherited),SOL_SOCKET,SO_TYPE,&type,&size)!=-1 ||
           (errno!=EBADF && errno!=ENOTSOCK))return 19;
    }
    int families[]={AF_INET,AF_INET6};
    for(int i=0;i<2;i++) {
        int fd=socket(families[i],SOCK_STREAM,0);
        if(offline ? (fd!=-1||errno!=ENETUNREACH) : fd<0)return 10+i;
        if(fd>=0)close(fd);
    }
    int pair[2];if(socketpair(AF_UNIX,SOCK_STREAM,0,pair))return 12;
    if(write(pair[0],"x",1)!=1)return 13;
    char value;if(read(pair[1],&value,1)!=1||value!='x')return 14;
    if(offline) {
        if(syscall(__NR_io_uring_setup,0,0)!=-1||errno!=EPERM)return 15;
        pid_t child=fork();if(child<0)return 16;
        if(!child){int fd=socket(AF_INET,SOCK_DGRAM,0);_exit(fd==-1&&errno==ENETUNREACH?0:17);}
        int status;if(waitpid(child,&status,0)<0||!WIFEXITED(status)||WEXITSTATUS(status))return 18;
    }
    return 0;
}
""")
        subprocess.run(
            [compiler, str(source), '-o', str(self.app / 'usr/art/bin/dalvikvm')], check=True
        )
        result = self.run_launcher('--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.env['EXPECT_OFFLINE'] = '1'
        result = self.run_launcher('--no-internet', '--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('offline', self.run_launcher('--no-internet', '--diagnose').stdout)
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as inherited:
            self.env['INHERITED_SOCKET'] = str(inherited.fileno())
            result = subprocess.run(
                [str(self.exe), '--data-dir', str(self.data), '--no-internet', '--frames', '1'],
                env=self.env,
                pass_fds=(inherited.fileno(),),
                capture_output=True,
                text=True,
                timeout=10,
            )
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_version_has_no_data_side_effects(self):
        result = self.run_launcher('--version')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('1.2.3', result.stdout)
        self.assertFalse(self.data.exists())
        self.assertFalse(self.cache.exists())
        self.assertFalse(self.state.exists())

    def test_log_and_profile_paths_reported_each_launch(self):
        logs = self.state / 'shiraz-apps/org.shiraz.test/runs'
        for count in (1, 2):
            result = self.run_launcher('--frames', '1')
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f'App data: "{self.data}"', result.stderr)
            self.assertIn(f'Logs: "{logs}/run-', result.stderr)
            self.assertEqual(len(list(logs.glob('run-*'))), count)
        for log in logs.glob('run-*/std*.log'):
            self.assertEqual(log.stat().st_mode & 0o777, 0o600)
            self.assertEqual(log.parent.stat().st_mode & 0o777, 0o700)
        self.assertFalse(list(self.cache.rglob('*.log')))

    def test_diagnose_falls_back_to_home_for_invalid_xdg_paths(self):
        self.env.update(XDG_DATA_HOME='relative', XDG_STATE_HOME='', XDG_CACHE_HOME='var/cache')
        result = subprocess.run(
            [str(self.exe), '--diagnose'], env=self.env, capture_output=True, text=True, timeout=10
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        home = self.root / 'home'
        self.assertIn(f'Data: "{home}/.local/share/shiraz-apps/org.shiraz.test"', result.stdout)
        self.assertIn(f'Cache: "{home}/.cache/shiraz-apps/org.shiraz.test"', result.stdout)
        self.assertIn(
            f'Logs: "{home}/.local/state/shiraz-apps/org.shiraz.test/runs"', result.stdout
        )
        self.assertFalse(home.exists())

    def test_jni_check_is_explicit_diagnostic(self):
        shutil.copy2('/usr/bin/echo', self.app / 'usr/art/bin/dalvikvm')
        for value in (None, '1', '0'):
            if value is None:
                self.env.pop('SHIRAZ_CHECK_JNI', None)
            else:
                self.env['SHIRAZ_CHECK_JNI'] = value
            before = set(self.state.rglob('stdout.log'))
            result = self.run_launcher('--frames', '1')
            self.assertEqual(result.returncode, 0, result.stderr)
            log = (set(self.state.rglob('stdout.log')) - before).pop()
            self.assertEqual('-Xcheck:jni' in log.read_text().split(), value == '1')

    def test_relocation_metadata_persistence_and_updates(self):
        result = self.run_launcher('--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        record = self.data / '.package-install.native'
        before = record.read_text()
        result = self.run_launcher('--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(record.read_text(), before)
        properties = list(self.cache.rglob('application.properties'))[0].read_text()
        self.assertIn(
            'dataDir=' + str(self.data).replace(' ', '\\ ').replace('#', '\\#').replace('=', '\\='),
            properties,
        )
        self.write_launch('b' * 64)
        result = self.run_launcher('--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        old = before.splitlines()
        new = record.read_text().splitlines()
        self.assertEqual(new[1], old[1])
        self.assertGreater(int(new[2]), int(old[2]))

    def test_existing_output_readonly_payload_and_session_lock(self):
        output = self.root / 'existing.ppm'
        output.write_bytes(b'keep')
        result = self.run_launcher('--snapshot', str(output))
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(output.read_bytes(), b'keep')
        result = self.run_launcher('--data-dir', str(self.app / 'state'))
        self.assertNotEqual(result.returncode, 0)
        self.data.mkdir()
        with (self.data / '.session.lock').open('w') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            result = self.run_launcher('--frames', '1')
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('running session', result.stderr)

    def test_invalid_geometry_and_modes_fail_before_data_creation(self):
        for args in [
            ('--width', '0'),
            ('--height', 'NaN'),
            ('--width', '8192', '--height', '8192'),
            ('--unknown',),
        ]:
            self.assertNotEqual(self.run_launcher(*args).returncode, 0)
        self.env['SHIRAZ_ART_MODE'] = 'typo'
        self.assertNotEqual(self.run_launcher().returncode, 0)
        self.assertFalse(self.data.exists())

    def test_heap_cap_is_bounded_and_diagnostic(self):
        result = self.run_launcher('--diagnose')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Java heap cap MiB: 512', result.stdout)
        self.env['SHIRAZ_ART_HEAP_MB'] = '512'
        result = self.run_launcher('--diagnose')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Java heap cap MiB: 512', result.stdout)
        for value in ('0', '127', '513', '4097', '-1', '1024m', ''):
            self.env['SHIRAZ_ART_HEAP_MB'] = value
            self.assertNotEqual(self.run_launcher('--diagnose').returncode, 0, value)
        self.assertFalse(self.data.exists())

    def test_heap_cap_reaches_art_arguments(self):
        shutil.copy2('/usr/bin/echo', self.app / 'usr/art/bin/dalvikvm')
        self.env['SHIRAZ_ART_HEAP_MB'] = '512'
        result = self.run_launcher('--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        output = next(self.state.rglob('stdout.log')).read_text()
        self.assertIn('-Xmx512m', output.split())
        for option in ('-Xgc:CMS', '-XX:BackgroundGC=CMS', '-XX:DisableHSpaceCompactForOOM'):
            self.assertIn(option, output.split())

    def test_aot_payload_validation_and_runtime_arguments(self):
        with self.launch.open('a') as output:
            output.write('aot=true\n')
        result = self.run_launcher('--diagnose')
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.data.exists())
        for stem in (
            'boot',
            'boot-core-libart-hostdex',
            'boot-okhttp-hostdex',
            'boot-bouncycastle-hostdex',
            'boot-wolfssljni-hostdex',
        ):
            for suffix in ('.art', '.oat', '.vdex'):
                file = self.app / 'usr/art/framework/x86_64' / (stem + suffix)
                file.parent.mkdir(parents=True, exist_ok=True)
                file.touch()
        for stem in ('shiraz-framework', 'original'):
            for suffix in ('.odex', '.vdex'):
                file = self.share / 'oat/x86_64' / (stem + suffix)
                file.parent.mkdir(parents=True, exist_ok=True)
                file.touch()
        self.assertIn('Packaged AOT: yes', self.run_launcher('--diagnose').stdout)
        shutil.copy2('/usr/bin/echo', self.app / 'usr/art/bin/dalvikvm')
        result = self.run_launcher('--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        output = next(self.state.rglob('stdout.log')).read_text()
        self.assertIn('-Xbootclasspath-locations:/shiraz/boot/core-oj-hostdex.jar:', output)
        self.assertIn('-Ximage:', output)
        self.assertIn('-Xno-dex-file-fallback', output)
        self.env['SHIRAZ_ART_MODE'] = 'interpreter'
        result = self.run_launcher('--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        output = max(self.state.rglob('stdout.log'), key=lambda p: p.stat().st_mtime_ns).read_text()
        self.assertIn('-Xint', output)
        self.assertNotIn('-Ximage:', output)

    def test_runtime_base_aot_and_initial_heap_arguments(self):
        for stem in (
            'boot',
            'boot-core-libart-hostdex',
            'boot-okhttp-hostdex',
            'boot-bouncycastle-hostdex',
            'boot-wolfssljni-hostdex',
        ):
            for suffix in ('.art', '.oat', '.vdex'):
                file = self.app / 'usr/art/framework/x86_64' / (stem + suffix)
                file.parent.mkdir(parents=True, exist_ok=True)
                file.touch()
        for suffix in ('.odex', '.vdex'):
            file = self.share / 'oat/x86_64' / ('shiraz-framework' + suffix)
            file.parent.mkdir(parents=True, exist_ok=True)
            file.touch()
        self.env['SHIRAZ_ART_MODE'] = 'aot'
        self.env['SHIRAZ_ART_HEAP_MB'] = '384'
        self.env['SHIRAZ_ART_INIT_HEAP_MB'] = '96'
        diag = self.run_launcher('--diagnose')
        self.assertEqual(diag.returncode, 0, diag.stderr)
        self.assertIn('ART mode: aot', diag.stdout)
        self.assertIn('Packaged AOT: no', diag.stdout)
        self.assertIn('Runtime base AOT: yes', diag.stdout)
        self.assertIn('Java initial heap MiB: 96', diag.stdout)
        shutil.copy2('/usr/bin/echo', self.app / 'usr/art/bin/dalvikvm')
        # A stray browser environment variable cannot switch a desktop launch.
        self.env['SHIRAZ_BROWSER_RUNTIME'] = '1'
        result = self.run_launcher('--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        tokens = next(self.state.rglob('stdout.log')).read_text().split()
        self.assertNotIn('-Xcompiler:none', tokens)
        self.assertIn('-Xms96m', tokens)
        self.assertIn('-Xmx384m', tokens)
        self.assertIn('-Xusejit:false', tokens)
        self.assertNotIn('-Xint', tokens)
        self.assertTrue(any(tok.startswith('-Ximage:') for tok in tokens))
        self.assertTrue(any(tok.startswith('-Xbootclasspath-locations:') for tok in tokens))
        self.assertNotIn('-Xno-dex-file-fallback', tokens)
        # A browser launch should not fork dex2oat or hide its output in a guest file.
        self.env.update(SHIRAZ_BROWSER_RUNTIME='1', SHIRAZ_ART_MODE='interpreter')
        result = self.run_launcher('--no-sandbox', '--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Browser runtime console', result.stderr)
        self.assertIn('-Xcompiler:none', result.stdout.split())
        self.assertIn('-Xint', result.stdout.split())
        self.assertIn('-Ximage:', result.stdout)
        self.assertEqual(len(list(self.state.rglob('stdout.log'))), 1)
        # Initial heap above heap cap must fail cleanly before data creation.
        self.env['SHIRAZ_ART_INIT_HEAP_MB'] = '400'
        self.assertNotEqual(self.run_launcher('--diagnose').returncode, 0)

    def test_native_payload_validation_before_data_creation(self):
        with self.launch.open('a') as out:
            out.write('native=true\n')
        result = self.run_launcher('--diagnose')
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.data.exists())
        native = self.app / 'usr/android-lib'
        native.mkdir()
        (native / 'libexample.so').touch()
        for name in (
            'fonts/android-fonts.xml',
            'bionic_translation/cfg.d/bionic_translation.cfg',
            'bionic_translation/cfg.d/shiraz-host.cfg',
        ):
            target = self.share / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.touch()
        for name in (
            'libshiraz-android-fonts.so',
            'libshiraz-android-process.so',
            'libjnigraphics.so',
        ):
            (self.app / 'usr/lib' / name).touch()
        result = self.run_launcher('--diagnose')
        self.assertEqual(result.returncode, 0, result.stderr)
        # Resolve preload by basename: the relocated AppDir contains spaces.
        # A real preload is required for execution; diagnose only checks layout.
        shutil.copy2(
            ROOT / 'build/libshiraz-android-fonts.so',
            self.app / 'usr/lib/libshiraz-android-fonts.so',
        )
        shutil.copy2(
            ROOT / 'build/libshiraz-android-process.so',
            self.app / 'usr/lib/libshiraz-android-process.so',
        )
        shutil.copy2('/usr/bin/echo', self.app / 'usr/art/bin/dalvikvm')
        result = self.run_launcher('--frames', '1')
        self.assertEqual(result.returncode, 0, result.stderr)
        output = next(self.state.rglob('stdout.log')).read_text()
        self.assertIn(':' + str(native), output)
        self.assertIn(
            'nativeLibraryDir=', next(self.cache.rglob('application.properties')).read_text()
        )
        self.assertNotIn('cannot be preloaded', next(self.state.rglob('stderr.log')).read_text())

    def test_desktop_install_extracts_relocatable_copy_and_preserves_data(self):
        # Installation is exercised without a real APK or system desktop writes.
        (self.app / 'usr/lib/ld-linux-x86-64.so.2').unlink()
        (self.app / 'AppRun').write_text(
            '#!/bin/sh\nexec "$(dirname "$0")/usr/bin/shiraz-app" "$@"\n'
        )
        (self.app / 'AppRun').chmod(0o755)
        (self.app / 'shiraz.desktop').write_text(
            '[Desktop Entry]\nType=Application\nName=Test\nExec=AppRun\nIcon=shiraz-icon\nTerminal=false\n'
        )
        (self.app / 'shiraz-icon.png').write_bytes(b'\x89PNG\r\n\x1a\nfixture')
        location = self.root / 'desktop space $cash %value'
        self.env['XDG_DATA_HOME'] = str(location)
        userdata = location / 'shiraz-apps/org.shiraz.test/keep'
        userdata.parent.mkdir(parents=True)
        userdata.write_text('keep')
        for _ in range(2):
            result = subprocess.run(
                [str(self.exe), 'install'], env=self.env, capture_output=True, text=True
            )
            self.assertEqual(result.returncode, 0, result.stderr)
        desktop = location / 'applications/org.shiraz.test.Shiraz.desktop'
        content = desktop.read_text()
        self.assertIn('%%value', content)
        self.assertIn('\\\\$cash', content)
        self.assertEqual(content.count('X-Purism-FormFactor=Workstation;Mobile;'), 1)
        copies = list((location / 'shiraz/desktop/org.shiraz.test').glob('*/1.2.3-*'))
        self.assertEqual(len(copies), 1)
        self.assertIn('Icon=' + str(copies[0] / 'shiraz-icon.png'), content)
        self.assertEqual((copies[0] / 'shiraz-icon.png').read_bytes(), b'\x89PNG\r\n\x1a\nfixture')
        shutil.move(self.app, self.root / 'original-moved')
        result = subprocess.run(
            [str(copies[0] / 'AppRun'), '--version'], env=self.env, capture_output=True, text=True
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('1.2.3', result.stdout)
        self.assertEqual(userdata.read_text(), 'keep')
        if shutil.which('desktop-file-validate'):
            subprocess.run(['desktop-file-validate', str(desktop)], check=True)

    def test_desktop_install_migrates_only_matching_legacy_launcher(self):
        (self.app / 'usr/lib/ld-linux-x86-64.so.2').unlink()
        (self.app / 'AppRun').write_text('fixture')
        (self.app / 'shiraz-icon.png').write_bytes(b'icon')
        (self.app / 'shiraz.desktop').write_text('[Desktop Entry]\nExec=AppRun\nIcon=shiraz-icon\n')
        self.launch.write_text(self.launch.read_text().replace('org.shiraz.test', 'chat.delta'))
        location = self.root / 'desktop'
        self.env['XDG_DATA_HOME'] = str(location)
        applications = location / 'applications'
        applications.mkdir(parents=True)
        legacy = applications / 'shiraz-messenger.desktop'
        unrelated = applications / 'shiraz-osmand.desktop'
        unrelated.write_text('untouched')
        for content, migrated in [
            ('custom launcher', False),
            (
                '[Desktop Entry]\nExec=/old/Messenger-Shiraz-1-x86_64.AppImage\nX-AppImage-Version=1\n',
                True,
            ),
        ]:
            legacy.write_text(content)
            result = subprocess.run(
                [str(self.exe), 'install'], env=self.env, capture_output=True, text=True
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(legacy.exists(), not migrated)
            self.assertEqual(unrelated.read_text(), 'untouched')
        archived = list((location / 'shiraz/legacy-launchers').iterdir())
        self.assertEqual(len(archived), 1)
        self.assertIn('Messenger-Shiraz', archived[0].read_text())

    def test_desktop_install_rejects_external_payload_symlink(self):
        (self.app / 'shiraz.desktop').write_text('[Desktop Entry]\nExec=AppRun\nIcon=shiraz-icon\n')
        (self.app / 'AppRun').touch()
        (self.app / 'shiraz-icon.png').touch()
        self.env['XDG_DATA_HOME'] = str(self.root / 'install-data')
        result = subprocess.run(
            [str(self.exe), 'install'], env=self.env, capture_output=True, text=True
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('symlink escapes', result.stderr)
        self.assertFalse((self.root / 'install-data/applications').exists())

    def test_sandbox_default_and_opt_out_diagnostics(self):
        default_diag = self.run_launcher('--diagnose')
        self.assertEqual(default_diag.returncode, 0, default_diag.stderr)
        self.assertIn('Sandbox policy: landlock (enforced at launch)', default_diag.stdout)
        opt_out_diag = self.run_launcher('--no-sandbox', '--diagnose')
        self.assertEqual(opt_out_diag.returncode, 0, opt_out_diag.stderr)
        self.assertIn('Sandbox policy: disabled (--no-sandbox)', opt_out_diag.stdout)
        conflict = self.run_launcher('--sandbox', '--no-sandbox', '--diagnose')
        self.assertNotEqual(conflict.returncode, 0)

    def test_digitalis_bundle_diagnostics_and_native_bridge_flags(self):
        self.launch.write_text(self.launch.read_text() + 'native=true\ndigitalis=true\n')
        missing = self.run_launcher('--diagnose')
        self.assertNotEqual(missing.returncode, 0)
        self.assertIn('Missing Android ARM64 native libraries', missing.stderr)

        (self.app / 'usr/android-lib').mkdir(parents=True)
        (self.app / 'usr/android-lib/libguest.so').touch()
        missing_bridge = self.run_launcher('--diagnose')
        self.assertNotEqual(missing_bridge.returncode, 0)
        self.assertIn('libberberis_arm64.so', missing_bridge.stderr)

        dig_dir = self.app / 'usr/lib/digitalis'
        dig_dir.mkdir(parents=True)
        for name in (
            'libberberis_arm64.so',
            'libberberis_proxy_libc.so',
            'libberberis_proxy_libm.so',
        ):
            (dig_dir / name).touch()
        diag = self.run_launcher('--diagnose')
        self.assertEqual(diag.returncode, 0, diag.stderr)
        self.assertIn('ARM64 bridge: digitalis (bundled)', diag.stdout)

        shutil.copy2('/usr/bin/echo', self.app / 'usr/art/bin/dalvikvm')
        before = set(self.state.rglob('stdout.log'))
        launched = self.run_launcher('--frames', '1')
        self.assertEqual(launched.returncode, 0, launched.stderr)
        log = (set(self.state.rglob('stdout.log')) - before).pop().read_text()
        self.assertIn(f'-XX:NativeBridge={dig_dir / "libberberis_arm64.so"}', log)
