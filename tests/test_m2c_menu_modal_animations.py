#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""M2C F8 verification: multi-frame opening animations for PopupMenu/ListPopupWindow/PopupWindow
and centered/bottom-gravity Dialog/AlertDialog/CapturePermissions on both OpenJDK and ART."""

import os
from pathlib import Path
import shutil
import struct
import subprocess
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[1]
ART_HOST = ROOT / 'context/art_standalone/out/host/linux-x86'
ART_JARS = (
    'core-oj-hostdex.jar',
    'core-libart-hostdex.jar',
    'okhttp-hostdex.jar',
    'bouncycastle-hostdex.jar',
    'wolfssljni-hostdex.jar',
)


class M2cMenuModalAnimationTests(unittest.TestCase):
    def test_m2c_menu_modal_animations_openjdk_and_art(self):
        framework_classes = ROOT / 'build/framework/classes'
        framework_jar = ROOT / 'build/shiraz-framework.jar'
        framework_res = ROOT / 'build/framework-res/framework-res.apk'
        needed = [
            ROOT / 'build/libandroid.so',
            ROOT / 'build/libshiraz-bitmap.so',
            ROOT / 'build/libshiraz-host.so',
            ROOT / 'build/libshiraz-image.so',
        ]
        if (
            not framework_classes.is_dir()
            or not framework_jar.is_file()
            or not framework_res.is_file()
            or not all(p.is_file() for p in needed)
        ):
            self.skipTest('host framework or native libs not built')

        core = (
            ROOT
            / 'context/art_standalone/out/host/common/obj/JAVA_LIBRARIES'
            / 'core-libart-hostdex_intermediates/classes.jar'
        )
        cp = f'{framework_classes}:{core}' if core.is_file() else str(framework_classes)

        work = ROOT / 'build/m2c-menu-modal-smoke'
        if work.exists():
            shutil.rmtree(work)
        classes = work / 'classes'
        tmp_dir = work / 'tmp'
        android_data = work / 'android-data'
        for d in (classes, tmp_dir, android_data / 'dalvik-cache'):
            d.mkdir(parents=True, exist_ok=True)

        subprocess.run(
            [
                'javac',
                '--release',
                '8',
                '-cp',
                cp,
                '-d',
                str(classes),
                str(ROOT / 'tests/java/M2cMenuModalAnimationSmoke.java'),
            ],
            check=True,
        )

        env = os.environ.copy()
        art_lib64 = ART_HOST / 'lib64'
        lib_paths = [str(ROOT / 'build')]
        if art_lib64.is_dir():
            lib_paths.append(str(art_lib64))
        existing_ld = env.get('LD_LIBRARY_PATH', '')
        env['LD_LIBRARY_PATH'] = (
            ':'.join(lib_paths + [existing_ld]) if existing_ld else ':'.join(lib_paths)
        )

        res = subprocess.run(
            [
                'java',
                '-Xcheck:jni',
                f'-Djava.io.tmpdir={tmp_dir}',
                f'-Djava.library.path={ROOT / "build"}',
                f'-Dshiraz.frameworkResources={framework_res}',
                '-cp',
                f'{classes}:{cp}',
                'M2cMenuModalAnimationSmoke',
            ],
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(
            res.returncode,
            0,
            f'OpenJDK M2cMenuModalAnimationSmoke failed ({res.returncode}):\n'
            f'stdout:\n{res.stdout}\nstderr:\n{res.stderr}',
        )
        self.assertIn('M2C_MENU_MODAL_ANIMATION_SMOKE_OK', res.stdout.splitlines())
        self.assertNotIn('WARNING in native method', res.stderr)

        vm = ART_HOST / 'bin/dalvikvm64'
        if not vm.is_file():
            vm = ART_HOST / 'bin/dalvikvm'
        dx = ART_HOST / 'bin/dx'
        if not vm.is_file() or not dx.is_file() or not core.is_file():
            self.fail('ART host toolchain missing for mandatory ART verification')

        art_env = env.copy()
        art_env.update(
            {
                'ANDROID_ROOT': str(ART_HOST),
                'ANDROID_DATA': str(android_data),
                'LD_LIBRARY_PATH': f"{ART_HOST / 'lib64'}:{ROOT / '.local/lib'}:{ROOT / 'build'}",
                'BOOTCLASSPATH': ':'.join(str(ART_HOST / 'framework' / jar) for jar in ART_JARS),
            }
        )
        dex = work / 'classes.dex'
        subprocess.run(
            [str(dx), '--dex', '--min-sdk-version=27', f'--output={dex}', str(classes)],
            env=art_env,
            check=True,
        )
        smoke_jar = work / 'smoke.jar'
        with zipfile.ZipFile(smoke_jar, 'w') as archive:
            entry = zipfile.ZipInfo('classes.dex')
            padding = (-(30 + len(entry.filename) + 4)) % 4
            entry.extra = struct.pack('<HH', 0xFFFF, padding) + b'\0' * padding
            archive.writestr(entry, dex.read_bytes())

        boot = ':'.join(str(ART_HOST / 'framework' / jar) for jar in ART_JARS)
        art_res = subprocess.run(
            [
                str(vm),
                f'-Xbootclasspath:{boot}',
                '-Xcheck:jni',
                '-Xusejit:false',
                '-Xint',
                '-Xnoimage-dex2oat',
                f'-Xcompiler:{ART_HOST / "bin/dex2oat"}',
                f'-Djava.io.tmpdir={tmp_dir}',
                f'-Djava.library.path={ART_HOST / "lib64"}:{ROOT / "build"}',
                f'-Dshiraz.frameworkResources={framework_res}',
                '-cp',
                f'{framework_jar}:{smoke_jar}',
                'M2cMenuModalAnimationSmoke',
            ],
            env=art_env,
            capture_output=True,
            text=True,
            timeout=60,
        )
        self.assertEqual(
            art_res.returncode,
            0,
            f'ART M2cMenuModalAnimationSmoke failed ({art_res.returncode}):\n'
            f'stdout:\n{art_res.stdout}\nstderr:\n{art_res.stderr}',
        )
        self.assertIn('M2C_MENU_MODAL_ANIMATION_SMOKE_OK', art_res.stdout.splitlines())
        self.assertNotIn('WARNING in native method', art_res.stderr)


if __name__ == '__main__':
    unittest.main()
