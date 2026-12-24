#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""M2C F9 verification: directional transparent-occluder GPU shadows, GradientDrawable outlines,
GpuCanvas outline guards, View animationAlpha shadow, and NativeBitmap.outlineShadow radius clamp
across both GPU (skia-ganesh gpu=1) and CPU software backends on both OpenJDK and ART."""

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


class M2cShadowTests(unittest.TestCase):
    def test_m2c_shadows_gpu_and_software_openjdk_and_art(self):
        framework_classes = ROOT / 'build/framework/classes'
        framework_jar = ROOT / 'build/shiraz-framework.jar'
        framework_res = ROOT / 'build/framework-res/framework-res.apk'
        needed = [
            ROOT / 'build/libandroid.so',
            ROOT / 'build/libshiraz-bitmap.so',
            ROOT / 'build/libshiraz-gpu.so',
            ROOT / 'build/libshiraz-jni.so',
        ]
        if (
            not framework_classes.is_dir()
            or not framework_jar.is_file()
            or not framework_res.is_file()
            or not all(p.is_file() for p in needed)
        ):
            self.skipTest('host framework classes or native libs not built')

        core = (
            ROOT
            / 'context/art_standalone/out/host/common/obj/JAVA_LIBRARIES'
            / 'core-libart-hostdex_intermediates/classes.jar'
        )
        cp = f'{framework_classes}:{core}' if core.is_file() else str(framework_classes)

        work = ROOT / 'build/m2c-shadow-smoke'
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
                str(ROOT / 'tests/java/M2cShadowSmoke.java'),
            ],
            check=True,
        )

        vm = ART_HOST / 'bin/dalvikvm64'
        if not vm.is_file():
            vm = ART_HOST / 'bin/dalvikvm'
        dx = ART_HOST / 'bin/dx'
        if not vm.is_file() or not dx.is_file() or not core.is_file():
            self.fail('ART host toolchain missing for mandatory ART verification')

        art_prep_env = os.environ.copy()
        art_prep_env.update(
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
            env=art_prep_env,
            check=True,
        )
        smoke_jar = work / 'smoke.jar'
        with zipfile.ZipFile(smoke_jar, 'w') as archive:
            entry = zipfile.ZipInfo('classes.dex')
            padding = (-(30 + len(entry.filename) + 4)) % 4
            entry.extra = struct.pack('<HH', 0xFFFF, padding) + b'\0' * padding
            archive.writestr(entry, dex.read_bytes())

        boot = ':'.join(str(ART_HOST / 'framework' / jar) for jar in ART_JARS)
        art_lib64 = ART_HOST / 'lib64'

        for driver, expect_gpu in (('offscreen', 'true'), ('dummy', 'false')):
            for runtime in ('openjdk', 'art'):
                env = os.environ.copy()
                env['SDL_VIDEODRIVER'] = driver
                if driver == 'dummy':
                    env['SDL_RENDER_DRIVER'] = 'software'
                else:
                    env.pop('SDL_RENDER_DRIVER', None)
                    env.pop('SHIRAZ_CANVAS', None)
                    env['SHIRAZ_TEST_SOFTWARE_GL'] = '1'

                if runtime == 'openjdk':
                    lib_paths = [str(ROOT / 'build')]
                    if art_lib64.is_dir():
                        lib_paths.append(str(art_lib64))
                    existing_ld = env.get('LD_LIBRARY_PATH', '')
                    env['LD_LIBRARY_PATH'] = (
                        ':'.join(lib_paths + [existing_ld]) if existing_ld else ':'.join(lib_paths)
                    )
                    cmd = [
                        'java',
                        '-Xcheck:jni',
                        f'-Djava.io.tmpdir={tmp_dir}',
                        f'-Djava.library.path={ROOT / "build"}',
                        f'-Dshiraz.frameworkResources={framework_res}',
                        f'-Dshiraz.expect.gpu={expect_gpu}',
                        '-cp',
                        f'{classes}:{cp}',
                        'M2cShadowSmoke',
                    ]
                else:
                    env.update(
                        {
                            'ANDROID_ROOT': str(ART_HOST),
                            'ANDROID_DATA': str(android_data),
                            'LD_LIBRARY_PATH': f"{art_lib64}:{ROOT / '.local/lib'}:{ROOT / 'build'}",
                            'BOOTCLASSPATH': boot,
                        }
                    )
                    cmd = [
                        str(vm),
                        f'-Xbootclasspath:{boot}',
                        '-Xcheck:jni',
                        '-Xusejit:false',
                        '-Xint',
                        '-Xnoimage-dex2oat',
                        f'-Xcompiler:{ART_HOST / "bin/dex2oat"}',
                        f'-Djava.io.tmpdir={tmp_dir}',
                        f'-Djava.library.path={art_lib64}:{ROOT / "build"}',
                        f'-Dshiraz.frameworkResources={framework_res}',
                        f'-Dshiraz.expect.gpu={expect_gpu}',
                        '-cp',
                        f'{framework_jar}:{smoke_jar}',
                        'M2cShadowSmoke',
                    ]

                res = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=60)
                self.assertEqual(
                    res.returncode,
                    0,
                    f'M2cShadowSmoke ({driver}/{runtime}) failed ({res.returncode}):\n'
                    f'stdout:\n{res.stdout}\nstderr:\n{res.stderr}',
                )
                self.assertIn('M2C_SHADOW_SMOKE_OK', res.stdout.splitlines())
                self.assertNotIn('WARNING in native method', res.stderr)
                if driver == 'offscreen':
                    self.assertIn('SHIRAZ_CANVAS backend=skia-ganesh gpu=1', res.stderr)


if __name__ == '__main__':
    unittest.main()
