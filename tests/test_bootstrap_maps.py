# SPDX-License-Identifier: GPL-3.0-only
"""Offline verification of the build-only geography pipeline."""

import io
import json
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

scripts = str(Path(__file__).resolve().parents[1] / 'scripts')
sys.path.insert(0, scripts)
try:
    import bootstrap_maps as maps
    import pinned_source
finally:
    sys.path.remove(scripts)


class GeographyTest(unittest.TestCase):
    def test_pins_are_checked_before_use(self):
        with (
            tempfile.TemporaryDirectory() as name,
            patch.object(maps, 'CACHE', Path(name) / 'data'),
            patch.object(pinned_source.urllib.request, 'build_opener') as opener,
        ):
            opener.return_value.open.return_value = io.BytesIO(b'corrupt')
            with self.assertRaisesRegex(ValueError, 'SHA-256'):
                list(maps.sources())
            self.assertFalse(maps.CACHE.exists())
            opener.return_value.open.assert_called_once_with(
                maps.BASE + 'ne_50m_land.geojson', timeout=30
            )
            self.assertIn(maps.REVISION, maps.BASE)
            self.assertEqual(len(maps.LAYERS), 5)

    def test_projection_and_tile_clipping(self):
        self.assertEqual(maps.mercator((0, 0)), (0.5, 0.5))
        for x, y, expected in ((-180, 90, 0), (180, -90, 1)):
            for v in maps.mercator((x, y)):
                self.assertAlmostEqual(v, expected)
        line = [(0.25, 0), (1, 0.5), (0.25, 1)]
        parts = list(maps.clip(line, 0, 0.5, -1, False))
        self.assertEqual(len(parts), 2)
        self.assertLess(parts[0][-1][1], parts[1][0][1])
        ring = list(maps.clip(line, 0, 0.5, -1, True))
        self.assertEqual(ring, [parts[0] + parts[1]])

    def test_stable_binary_layout(self):
        def source(kind, coords, props=None):
            return json.dumps(
                {
                    'features': [
                        {
                            'geometry': {'type': kind, 'coordinates': coords},
                            'properties': props,
                        }
                    ]
                }
            )

        coast = [[-9, -9], [-9, 9], [9, 9], [9, -9], [-9, -9]]
        layers = [
            source('MultiPolygon', [[coast]]),
            source('Point', [0, 0], {'name': 'A  B', 'min_zoom': 1.7, 'pop_max': 3000}),
        ]
        data = maps.compile_map(layers)
        self.assertEqual(maps.compile_map(layers), data)
        self.assertEqual(
            struct.unpack_from('>4sHBiib3s', data), (b'SHZ1', 1, 17, 1 << 27, 1 << 27, 3, b'A B')
        )
        pos = 19
        for expected in maps.LEVELS:
            level, cells = struct.unpack_from('>BH', data, pos)
            self.assertEqual(level, expected)
            self.assertGreater(cells, 0)
            pos += 3
            for _ in range(cells):
                key, length, layer, count = struct.unpack_from('>HIBH', data, pos)
                self.assertLess(key, 1 << (2 * level))
                self.assertEqual(layer, 0)
                self.assertEqual(length, 3 + count * 4)
                self.assertGreaterEqual(count, 3)
                for n in range(count):
                    for value in struct.unpack_from('>hh', data, pos + 9 + 4 * n):
                        self.assertTrue(-32 <= value <= maps.EXTENT + 32)
                pos += 6 + length
        self.assertEqual(pos, len(data))
