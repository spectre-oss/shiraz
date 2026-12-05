# SPDX-License-Identifier: GPL-3.0-only
"""Unit tests for scripts/benchmark_startup.py."""

from __future__ import annotations

from pathlib import Path
import sys
import tempfile
import unittest

SCRIPTS_DIR = Path(__file__).resolve().parents[1] / 'scripts'
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import benchmark_startup  # noqa: E402


class BenchmarkStartupTest(unittest.TestCase):
    def test_parse_first_frame_marker(self):
        self.assertTrue(
            benchmark_startup.parse_first_frame_marker(
                'SHIRAZ_DRAW_TIMING draw_ms=19 setup_ms=1 layout_ms=0'
            )
        )
        self.assertFalse(benchmark_startup.parse_first_frame_marker('SHIRAZ_FRAME_TIMING draw=0'))
        self.assertFalse(benchmark_startup.parse_first_frame_marker(''))

    def test_summarize_samples_empty_single_and_multi(self):
        self.assertEqual(
            benchmark_startup.summarize_samples([]),
            {'count': 0, 'min_ms': None, 'median_ms': None, 'p95_ms': None, 'max_ms': None},
        )
        self.assertEqual(
            benchmark_startup.summarize_samples([42.356]),
            {'count': 1, 'min_ms': 42.36, 'median_ms': 42.36, 'p95_ms': 42.36, 'max_ms': 42.36},
        )
        multi = benchmark_startup.summarize_samples([100.0, 20.0, 40.0, 60.0])
        self.assertEqual(multi['count'], 4)
        self.assertEqual(multi['min_ms'], 20.0)
        self.assertEqual(multi['median_ms'], 50.0)
        self.assertEqual(multi['p95_ms'], 94.0)
        self.assertEqual(multi['max_ms'], 100.0)

    def test_parse_args_defaults_and_headless(self):
        defaults = benchmark_startup.parse_args(['--apk', 'context/apks/F-Droid.apk'])
        self.assertEqual(defaults.apk, Path('context/apks/F-Droid.apk'))
        self.assertEqual(defaults.mode, 'all')
        self.assertEqual(defaults.runs, 3)
        self.assertEqual(defaults.frames, 3)
        self.assertEqual(defaults.width, 360)
        self.assertEqual(defaults.height, 640)
        self.assertEqual(defaults.timeout, 60.0)
        self.assertFalse(defaults.headless)
        self.assertIsNone(defaults.output)

        custom = benchmark_startup.parse_args(
            [
                '--apk',
                'foo.apk',
                '--mode',
                'warm-pool',
                '--runs',
                '2',
                '--frames',
                '5',
                '--timeout',
                '90',
                '--headless',
                '--output',
                'build/out.json',
            ]
        )
        self.assertEqual(custom.mode, 'warm-pool')
        self.assertEqual(custom.runs, 2)
        self.assertEqual(custom.frames, 5)
        self.assertEqual(custom.timeout, 90.0)
        self.assertTrue(custom.headless)
        self.assertEqual(custom.output, Path('build/out.json'))

    def test_stash_and_restore_preserves_existing_and_cleans_new(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            existing_dir = root / 'data/apps/pkg'
            existing_dir.mkdir(parents=True)
            marker = existing_dir / 'db.sqlite'
            marker.write_text('original-data', encoding='utf-8')
            absent_dir = root / 'build/runs/sha256'
            stash_root = root / 'stash'

            stashed = benchmark_startup.stash_directories([existing_dir, absent_dir], stash_root)
            try:
                self.assertFalse(existing_dir.exists())
                self.assertFalse(absent_dir.exists())

                existing_dir.mkdir(parents=True)
                (existing_dir / 'bench.tmp').write_text('benchmark-only', encoding='utf-8')
                absent_dir.mkdir(parents=True)
                (absent_dir / 'run.log').write_text('ephemeral', encoding='utf-8')
            finally:
                benchmark_startup.restore_directories(stashed)

            self.assertTrue(marker.is_file())
            self.assertEqual(marker.read_text(encoding='utf-8'), 'original-data')
            self.assertFalse((existing_dir / 'bench.tmp').exists())
            self.assertFalse(absent_dir.exists())


if __name__ == '__main__':
    unittest.main()
