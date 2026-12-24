#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""M2A unit/smoke verification: Linux zero-copy gate, Choreographer SurfaceView alignment,
GLSurfaceView deadline pacing, ActivityTransition reuse, non-blocking vsync active-frame
pacing, and ActivityRunner OnPreDraw retry handling."""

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


def _sdl_flags():
    sdl_cfg = ROOT / '.local/bin/sdl2-config'
    if sdl_cfg.is_file():
        cflags = subprocess.check_output([str(sdl_cfg), '--cflags'], text=True).split()
        libs = subprocess.check_output([str(sdl_cfg), '--libs'], text=True).split()
        return cflags, libs
    env = os.environ.copy()
    env['PKG_CONFIG_PATH'] = (
        f"{ROOT / '.local/lib/pkgconfig'}:{ROOT / '.local/lib64/pkgconfig'}:"
        f"{env.get('PKG_CONFIG_PATH', '')}"
    ).rstrip(':')
    cflags = subprocess.check_output(['pkg-config', '--cflags', 'sdl2'], env=env, text=True).split()
    libs = subprocess.check_output(
        ['pkg-config', '--static', '--libs', 'sdl2'], env=env, text=True
    ).split()
    return cflags, libs


class M2aPacingTests(unittest.TestCase):
    def test_m2a_pacing_and_transition_smoke(self):
        framework = ROOT / 'build/framework/classes'
        libandroid = ROOT / 'build/libandroid.so'
        libegl = ROOT / 'build/libEGL_shim.so'
        if not framework.is_dir() or not libandroid.is_file() or not libegl.is_file():
            self.skipTest('host framework classes or native libs not built')
        work = ROOT / 'build/m2a-pacing-smoke'
        if work.exists():
            shutil.rmtree(work)
        work.mkdir(parents=True)
        subprocess.run(
            [
                'javac',
                '--release',
                '8',
                '-cp',
                str(framework),
                '-d',
                str(work),
                str(ROOT / 'tests/java/M2aPacingSmoke.java'),
            ],
            check=True,
        )
        env = os.environ.copy()
        env['LD_LIBRARY_PATH'] = f"{ROOT / 'build'}:{env.get('LD_LIBRARY_PATH', '')}".rstrip(':')
        res = subprocess.run(
            [
                'java',
                '-Xcheck:jni',
                f'-Djava.library.path={ROOT / "build"}',
                '-cp',
                f'{work}:{framework}',
                'M2aPacingSmoke',
            ],
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(
            res.returncode,
            0,
            f'M2aPacingSmoke failed ({res.returncode}):\nstdout:\n{res.stdout}\nstderr:\n{res.stderr}',
        )
        self.assertIn('M2A_PACING_SMOKE_OK', res.stdout.splitlines())

    def test_active_present_pacing_non_blocking_vsync(self):
        libgpu = ROOT / 'build/libshiraz-gpu.so'
        if not libgpu.is_file():
            self.skipTest('build/libshiraz-gpu.so not built')
        work = ROOT / 'build/m2a-present-pacing'
        if work.exists():
            shutil.rmtree(work)
        work.mkdir(parents=True)
        binary = work / 'test-m2a-present-pacing'
        sdl_cflags, sdl_libs = _sdl_flags()
        cxx = os.environ.get('CXX', 'c++')
        subprocess.run(
            [
                cxx,
                f'-I{ROOT / "include"}',
                f'-I{ROOT / "build"}',
                '-O2',
                '-g',
                '-std=c++17',
                '-Wall',
                '-Wextra',
                '-Wpedantic',
                '-Werror',
                *sdl_cflags,
                str(ROOT / 'tests/native/m2a_present_pacing.cpp'),
                str(ROOT / 'native/presentation.cpp'),
                '-o',
                str(binary),
                *sdl_libs,
                f'-L{ROOT / "build"}',
                '-lshiraz-gpu',
                f'-Wl,-rpath,{ROOT / "build"}',
            ],
            check=True,
        )
        modes = [
            {'SDL_VIDEODRIVER': 'dummy', 'SDL_RENDER_DRIVER': 'software'},
            {'SDL_VIDEODRIVER': 'offscreen', 'SDL_RENDER_DRIVER': 'software'},
            {'SDL_VIDEODRIVER': 'offscreen', 'SHIRAZ_RENDERER': 'auto'},
            {
                'SDL_VIDEODRIVER': 'offscreen',
                'SHIRAZ_RENDERER': 'gpu',
                'SHIRAZ_TEST_SOFTWARE_GL': '1',
            },
        ]
        for overrides in modes:
            env = os.environ.copy()
            for key in (
                'SDL_VIDEODRIVER',
                'SDL_RENDER_DRIVER',
                'SHIRAZ_RENDERER',
                'SHIRAZ_TEST_SOFTWARE_GL',
            ):
                env.pop(key, None)
            env.update(overrides)
            env['LD_LIBRARY_PATH'] = f"{ROOT / 'build'}:{env.get('LD_LIBRARY_PATH', '')}".rstrip(
                ':'
            )
            res = subprocess.run(
                [str(binary)],
                env=env,
                capture_output=True,
                text=True,
                timeout=10,
            )
            self.assertEqual(
                res.returncode,
                0,
                f'm2a_present_pacing failed for {overrides} ({res.returncode}):\n'
                f'stdout:\n{res.stdout}\nstderr:\n{res.stderr}',
            )
            self.assertIn('M2A_PRESENT_PACING_OK', res.stdout)

    def test_activity_runner_on_predraw_retry(self):
        framework_jar = ROOT / 'build/shiraz-framework.jar'
        framework_classes = ROOT / 'build/framework/classes'
        framework_res = ROOT / 'build/framework-res/framework-res.apk'
        libjni = ROOT / 'build/libshiraz-jni.so'
        core_jar = ART_HOST / 'obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar'
        # Fallback path layout used in Makefile:
        if not core_jar.is_file():
            core_jar = (
                ROOT
                / 'context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar'
            )
        vm = ART_HOST / 'bin/dalvikvm64'
        if not vm.is_file():
            vm = ART_HOST / 'bin/dalvikvm'
        dx = ART_HOST / 'bin/dx'
        if (
            not framework_jar.is_file()
            or not framework_classes.is_dir()
            or not framework_res.is_file()
            or not libjni.is_file()
            or not core_jar.is_file()
            or not vm.is_file()
            or not dx.is_file()
        ):
            self.skipTest('host ART or framework artifacts not built')

        work = ROOT / 'build/m2a-predraw-smoke'
        if work.exists():
            shutil.rmtree(work)
        classes = work / 'classes'
        data_dir = work / 'app-data'
        android_data = work / 'android-data'
        for path in (
            classes,
            data_dir,
            android_data / 'dalvik-cache',
            work / 'cache',
            work / 'tmp',
        ):
            path.mkdir(parents=True, exist_ok=True)

        classpath = f'{framework_classes}:{core_jar}'
        subprocess.run(
            [
                'javac',
                '--release',
                '8',
                '-cp',
                classpath,
                '-d',
                str(classes),
                str(ROOT / 'tests/java/M2aPreDrawSmoke.java'),
            ],
            check=True,
        )
        env = os.environ.copy()
        env.update(
            {
                'ANDROID_ROOT': str(ART_HOST),
                'ANDROID_DATA': str(android_data),
                'XDG_CACHE_HOME': str(work / 'cache'),
                'XDG_DATA_DIRS': f"{ROOT / '.local/share'}:/usr/share",
                'LD_LIBRARY_PATH': f"{ART_HOST / 'lib64'}:{ROOT / '.local/lib'}:{ROOT / 'build'}",
                'BOOTCLASSPATH': ':'.join(str(ART_HOST / 'framework' / jar) for jar in ART_JARS),
                'SDL_VIDEODRIVER': 'dummy',
                'SDL_RENDER_DRIVER': 'software',
            }
        )
        dex = work / 'classes.dex'
        subprocess.run(
            [str(dx), '--dex', '--min-sdk-version=27', f'--output={dex}', str(classes)],
            env=env,
            check=True,
        )
        smoke_jar = work / 'smoke.jar'
        with zipfile.ZipFile(smoke_jar, 'w') as archive:
            entry = zipfile.ZipInfo('classes.dex')
            padding = (-(30 + len(entry.filename) + 4)) % 4
            entry.extra = struct.pack('<HH', 0xFFFF, padding) + b'\0' * padding
            archive.writestr(entry, dex.read_bytes())

        app_apk = work / 'app.apk'
        shutil.copyfile(smoke_jar, app_apk)
        metadata = work / 'metadata.properties'
        metadata.write_text(
            '\n'.join(
                [
                    'package=org.shiraz.m2apredraw',
                    'application=android.app.Application',
                    'label=M2aPreDraw',
                    f'sourceDir={app_apk}',
                    f'dataDir={data_dir}',
                    f'nativeLibraryDir={ROOT / "build"}',
                    'minSdk=21',
                    'targetSdk=34',
                    'activity.count=2',
                    'activity.0.name=org.shiraz.m2apredraw.M2aPreDrawSmoke$NoRelayoutActivity',
                    'activity.1.name=org.shiraz.m2apredraw.M2aPreDrawSmoke$RelayoutActivity',
                    '',
                ]
            ),
            encoding='utf-8',
        )

        cases = [
            (
                'org.shiraz.m2apredraw.M2aPreDrawSmoke$NoRelayoutActivity',
                'M2A_PREDRAW_NO_RELAYOUT_OK preDrawCalls=2 drawCalls=1 drawnWhenUnready=0',
            ),
            (
                'org.shiraz.m2apredraw.M2aPreDrawSmoke$RelayoutActivity',
                'M2A_PREDRAW_RELAYOUT_OK preDrawCalls=4 layoutCalls=4 drawCalls=1 drawnWhenUnready=0',
            ),
        ]
        boot = ':'.join(str(ART_HOST / 'framework' / jar) for jar in ART_JARS)
        for activity_cls, expected in cases:
            cmd = [
                str(vm),
                f'-Xbootclasspath:{boot}',
                '-Xcheck:jni',
                '-Xusejit:false',
                '-Xint',
                '-Xnoimage-dex2oat',
                f'-Xcompiler:{ART_HOST / "bin/dex2oat"}',
                f'-Djava.library.path={ART_HOST / "lib64"}:{ROOT / "build"}',
                f'-Dshiraz.frameworkResources={framework_res}',
                f'-Djava.io.tmpdir={work / "tmp"}',
                '-cp',
                f'{framework_jar}:{smoke_jar}',
                'shiraz.runtime.ActivityRunner',
                'org.shiraz.m2apredraw',
                'android.app.Application',
                activity_cls,
                '64',
                '64',
                '1',
                str(data_dir),
                '-',
                str(metadata),
            ]
            res = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=30)
            self.assertEqual(
                res.returncode,
                0,
                f'{activity_cls} failed ({res.returncode}):\nstdout:\n{res.stdout}\nstderr:\n{res.stderr}',
            )
            self.assertIn(expected, res.stdout.splitlines())


if __name__ == '__main__':
    unittest.main()
