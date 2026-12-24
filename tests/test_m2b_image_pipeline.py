#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""M2B unit/smoke verification: opaque GPU texture retention, Canvas matrix preservation,
ImageView CENTER_CROP & content:// URI decoding, ImageDecoder EXIF 1-8, cropRect,
unpremultipliedRequired, and PostProcessor + MEMORY_POLICY_LOW_RAM."""

import os
from pathlib import Path
import shutil
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[1]


class M2bImagePipelineTests(unittest.TestCase):
    def test_m2b_image_pipeline_smoke(self):
        framework = ROOT / 'build/framework/classes'
        needed = [
            ROOT / 'build/libshiraz-bitmap.so',
            ROOT / 'build/libshiraz-image.so',
            ROOT / 'build/libshiraz-gpu.so',
            ROOT / 'build/libshiraz-jni.so',
        ]
        if not framework.is_dir() or not all(p.is_file() for p in needed):
            self.skipTest('host framework classes or native libs not built')
        core = (
            ROOT
            / 'context/art_standalone/out/host/common/obj/JAVA_LIBRARIES'
            / 'core-libart-hostdex_intermediates/classes.jar'
        )
        cp = f'{framework}:{core}' if core.is_file() else str(framework)
        work = ROOT / 'build/m2b-image-pipeline-smoke'
        if work.exists():
            shutil.rmtree(work)
        (work / 'tmp').mkdir(parents=True)
        subprocess.run(
            [
                'javac',
                '--release',
                '8',
                '-cp',
                cp,
                '-d',
                str(work),
                str(ROOT / 'tests/java/M2bImagePipelineSmoke.java'),
                str(ROOT / 'tests/java/BitmapOpacitySmoke.java'),
            ],
            check=True,
        )
        art_lib64 = ROOT / 'context/art_standalone/out/host/linux-x86/lib64'
        lib_paths = [str(ROOT / 'build')]
        if art_lib64.is_dir():
            lib_paths.append(str(art_lib64))
        for driver, expect_gpu in (('offscreen', 'true'), ('dummy', 'false')):
            env = os.environ.copy()
            env['SDL_VIDEODRIVER'] = driver
            if driver == 'dummy':
                env['SDL_RENDER_DRIVER'] = 'software'
            else:
                env.pop('SDL_RENDER_DRIVER', None)
                env.pop('SHIRAZ_CANVAS', None)
                env['SHIRAZ_TEST_SOFTWARE_GL'] = '1'
            existing_ld = env.get('LD_LIBRARY_PATH', '')
            if existing_ld:
                env['LD_LIBRARY_PATH'] = ':'.join(lib_paths + [existing_ld])
            else:
                env['LD_LIBRARY_PATH'] = ':'.join(lib_paths)
            res = subprocess.run(
                [
                    'java',
                    '-Xcheck:jni',
                    f'-Djava.io.tmpdir={work / "tmp"}',
                    f'-Djava.library.path={ROOT / "build"}',
                    f'-Dshiraz.expect.gpu={expect_gpu}',
                    '-cp',
                    f'{work}:{cp}',
                    'M2bImagePipelineSmoke',
                ],
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(
                res.returncode,
                0,
                f'M2bImagePipelineSmoke ({driver}) failed ({res.returncode}):\n'
                f'stdout:\n{res.stdout}\nstderr:\n{res.stderr}',
            )
            self.assertIn('M2B_IMAGE_PIPELINE_SMOKE_OK', res.stdout.splitlines())
            if driver == 'offscreen':
                self.assertIn('SHIRAZ_CANVAS backend=skia-ganesh gpu=1', res.stderr)

        op_res = subprocess.run(
            [
                'java',
                '-Xcheck:jni',
                f'-Djava.library.path={ROOT / "build"}',
                '-cp',
                f'{work}:{cp}',
                'BitmapOpacitySmoke',
            ],
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(
            op_res.returncode,
            0,
            f'BitmapOpacitySmoke failed ({op_res.returncode}):\n{op_res.stderr}',
        )
        self.assertIn('BITMAP_OPACITY_OK', op_res.stdout.splitlines())


if __name__ == '__main__':
    unittest.main()
