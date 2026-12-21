#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Compile pinned Natural Earth geography into an offline Web Mercator map."""

import argparse
import collections
import io
import json
import math
import struct
from pathlib import Path

from pinned_source import source_bytes

REVISION = 'f1890d9f152c896d250a77557a5751a93d494776'
BASE = f'https://raw.githubusercontent.com/nvkelso/natural-earth-vector/{REVISION}/geojson/'
CACHE = Path(__file__).resolve().parents[1] / '.deps/natural-earth' / REVISION
LAYERS = {
    'land': 'e874b27a51d146452be360cafb3cc50c86001074a67d534113e6534682f9826b',
    'lakes': 'd350b75978b26fe839b797c2c529b2fb8f47fb3983c03f4964e36d5df9378a52',
    'rivers_lake_centerlines': 'f286e0ce978fde999ca2d7a78c764be08542e19b63cded52b05c12d5173ccc51',
    'admin_0_boundary_lines_land': '2faac4f6b34386f3d21b6e018cf151f241f00e5c936d44dd17d7d9bfb147fa48',
    'populated_places_simple': '8e70756b39fae9bcdc1e332bfc510c024c5edd3a13203ffd20092ee37b61d978',
}
RESOURCE = 'shiraz/runtime/gms/earth.bin'
EXTENT = 8192
LEVELS = (0, 2, 4, 6)


def sources():
    for layer, digest in LAYERS.items():
        name = f'ne_50m_{layer}.geojson'
        yield source_bytes(CACHE / name, BASE + name, digest, 2 * 1024 * 1024)


def mercator(point):
    lon, lat = point[:2]
    lat = math.radians(max(-85.05112878, min(85.05112878, lat)))
    return (lon + 180) / 360, (1 - math.asinh(math.tan(lat)) / math.pi) / 2


def paths(geometry):
    # The source already splits antimeridian crossings. Preserve the opposite
    # winding of interior rings, including after clipping to a tile boundary.
    kind = geometry['type']
    coords = geometry['coordinates']
    if kind == 'MultiPolygon':
        yield from (ring for polygon in coords for ring in polygon)
    elif kind in ('Polygon', 'MultiLineString'):
        yield from coords
    elif kind == 'LineString':
        yield coords
    else:
        raise ValueError(f'Unsupported Natural Earth geometry {kind}')


def clip(points, axis, split, side, fill):
    """Clip lines or closed rings against one edge without joining separate rivers."""
    prev = points[-1] if fill else points[0]
    inside = side * (prev[axis] - split) >= 0
    part = []
    for point in points:
        keep = side * (point[axis] - split) >= 0
        if keep != inside:
            t = (split - prev[axis]) / (point[axis] - prev[axis])
            part.append((prev[0] + t * (point[0] - prev[0]), prev[1] + t * (point[1] - prev[1])))
            if not keep and not fill:
                yield part
                part = []
        if keep:
            part.append(point)
        inside = keep
        prev = point
    if part:
        yield part


def strips(points, axis, size, fill):
    # A one-pixel overlap keeps the antialiasing edge out of the visible seam.
    low = min(p[axis] for p in points) * size
    high = max(p[axis] for p in points) * size
    for i in range(max(0, math.floor(low)), min(size, math.floor(high) + 1)):
        lo = (i - 1 / 256) / size
        hi = (i + 1 + 1 / 256) / size
        left = clip(points, axis, lo, 1, fill) if lo * size > low else [points]
        for part in left:
            right = clip(part, axis, hi, -1, fill) if hi * size < high else [part]
            for piece in right:
                if len(piece) >= (3 if fill else 2):
                    yield i, piece


def simplify(points, resolution):
    anchor = points[0]
    yield anchor
    for point in points[1:-1]:
        if max(abs(point[0] - anchor[0]), abs(point[1] - anchor[1])) > resolution:
            yield point
            anchor = point
    yield points[-1]


def tiles(shapes, level):
    size = 1 << level
    output = collections.defaultdict(bytearray)
    pair = struct.Struct('>hh')
    for layer, path in shapes:
        fill = layer < 2
        # Always keep full detail at the highest resolution.
        points = path if level == LEVELS[-1] else list(simplify(path, 0.24 / (size * 256)))
        for y, row in strips(points, 1, size, fill):
            for x, tile in strips(row, 0, size, fill):
                data = output[y * size + x]
                data += struct.pack('>BH', layer, len(tile))
                for u, v in tile:
                    data += pair.pack(
                        round((u * size - x) * EXTENT), round((v * size - y) * EXTENT)
                    )
    return output


def compile_map(layers):
    shapes = []
    places = []
    for layer, raw in enumerate(layers):
        for feature in json.loads(raw)['features']:
            geo = feature['geometry']
            if geo['type'] == 'Point':
                props = feature['properties']
                name = ' '.join(props['name'].split()).encode()
                places.append(
                    (
                        round(props['min_zoom'] * 10),
                        -props['pop_max'],
                        name,
                        mercator(geo['coordinates']),
                    )
                )
            else:
                for path in paths(geo):
                    if len(path) >= 2:
                        shapes.append((layer, list(map(mercator, path))))
    result = io.BytesIO()
    result.write(struct.pack('>4sH', b'SHZ1', len(places)))
    for zoom, _, name, (x, y) in sorted(places):
        result.write(
            struct.pack('>Biib', zoom, round(x * (1 << 28)), round(y * (1 << 28)), len(name))
        )
        result.write(name)
    for level in LEVELS:
        cells = tiles(shapes, level)
        result.write(struct.pack('>BH', level, len(cells)))
        for key, data in sorted(cells.items()):
            result.write(struct.pack('>HI', key, len(data)))
            result.write(data)
    return result.getvalue()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    try:
        blobs = list(sources())
        if args.output:
            args.output.write_bytes(compile_map(blobs))
    except (OSError, ValueError) as exc:
        raise SystemExit(f'Cannot prepare map data: {exc}') from exc
