# SPDX-License-Identifier: GPL-3.0-only
"""Shared E2E acceptance harness, decorators, image/audio/telemetry checks."""

from __future__ import annotations

from dataclasses import dataclass
import functools
import importlib.util
import json
from pathlib import Path
import re
import struct
import subprocess
import sys
from typing import (
    Any,
    Callable,
    Dict,
    List,
    Mapping,
    Optional,
    Sequence,
    Tuple,
    Union,
)
import unittest
import zlib

ACCEPT_DIR = Path(__file__).resolve().parent
SHIRAZ_ROOT = ACCEPT_DIR.parent.parent
RUST_E2E_DIR = SHIRAZ_ROOT / 'rust' / 'tests' / 'e2e'
RUST_ROOT = SHIRAZ_ROOT / 'rust'

VALID_FEATURES = tuple(f'F{i}' for i in range(1, 17))
VALID_TARGETS = ('host', 'device')

_PNG_SIG = b'\x89PNG\r\n\x1a\n'
_VOL_NSAMPLES_RE = re.compile(r'n_samples:\s*(\d+)')
_VOL_MEAN_RE = re.compile(r'mean_volume:\s*(-?\d+(?:\.\d+)?|-inf)\s*dB')
_VOL_MAX_RE = re.compile(r'max_volume:\s*(-?\d+(?:\.\d+)?|-inf)\s*dB')
_FRAME_STATS_SUMMARY_RE = re.compile(r'SHIRAZ_FRAME_STATS\s+(.+)$')
_KV_TOKEN_RE = re.compile(r'([A-Za-z_][A-Za-z0-9_]*)=(\[[^\]]*\]|\S+)')

TRACE_FRAME_KEYS = (
    'SHIRAZ_FRAME_TIMING',
    'SHIRAZ_NAVIGATION_FRAME',
    'SHIRAZ_DRAW_TIMING',
    'SHIRAZ_NAVIGATION',
    'SHIRAZ_IME_VIEWPORT',
    'SHIRAZ_FRAME_CAPTURE',
    'SHIRAZ_MESSAGE_TIMING',
    'SHIRAZ_WINDOW_PRESENT',
    'SHIRAZ_TEXTURE_UPLOAD',
    'SHIRAZ_LIFECYCLE',
)
_TRACE_FRAME_RE = re.compile(
    r'(?:^|\s)(' + '|'.join(re.escape(k) for k in TRACE_FRAME_KEYS) + r')(?:\s+(.*))?$'
)


def _load_module_from_path(mod_name: str, path: Path) -> Any:
    existing = sys.modules.get(mod_name)
    if existing is not None:
        return existing
    spec = importlib.util.spec_from_file_location(mod_name, str(path))
    if spec is None or spec.loader is None:
        raise ImportError(f'Cannot load module {mod_name} from {path}')
    module = importlib.util.module_from_spec(spec)
    sys.modules[mod_name] = module
    spec.loader.exec_module(module)
    return module


device_probe = _load_module_from_path('device_probe', ACCEPT_DIR / 'device_probe.py')
_rust_fixtures = _load_module_from_path('_rust_e2e_fixtures', RUST_E2E_DIR / 'fixtures.py')
_rust_adapters = _load_module_from_path('_rust_e2e_adapters', RUST_E2E_DIR / 'adapters.py')

TempWorkspace = _rust_fixtures.TempWorkspace
build_apk = _rust_fixtures.build_apk
build_dex = _rust_fixtures.build_dex
build_axml_manifest = _rust_fixtures.build_axml_manifest
build_png = _rust_fixtures.build_png

ctl_socket_request = _rust_adapters.ctl_socket_request
rust_binary_path = _rust_adapters.rust_binary_path
rust_binaries_available = _rust_adapters.rust_binaries_available
CliResult = _rust_adapters.CliResult
DaemonHandle = _rust_adapters.DaemonHandle
CliProcess = _rust_adapters.CliProcess
check_repo_hygiene = _rust_adapters.check_repo_hygiene


def run_cli(
    args: Sequence[str],
    *,
    argv0_name: str = 'shiraz',
    env: Optional[Mapping[str, str]] = None,
    cwd: Optional[Union[str, Path]] = None,
    timeout: float = 30.0,
    mode: Optional[str] = 'rust',
    **kwargs: Any,
) -> Any:
    """Invoke Shiraz CLI defaulting unconditionally to Rust mode."""
    resolved_mode = 'rust' if mode is None else mode
    return _rust_adapters.run_cli(
        args,
        argv0_name=argv0_name,
        env=env,
        cwd=cwd,
        timeout=timeout,
        mode=resolved_mode,
        **kwargs,
    )


def popen_cli(
    args: Sequence[str],
    *,
    argv0_name: str = 'shiraz',
    env: Optional[Mapping[str, str]] = None,
    cwd: Optional[Union[str, Path]] = None,
    mode: Optional[str] = 'rust',
) -> Any:
    """Spawn Shiraz CLI process defaulting unconditionally to Rust mode."""
    resolved_mode = 'rust' if mode is None else mode
    return _rust_adapters.popen_cli(
        args,
        argv0_name=argv0_name,
        env=env,
        cwd=cwd,
        mode=resolved_mode,
    )


def start_daemon(
    *,
    env: Mapping[str, str],
    registry_dir: Optional[Union[str, Path]] = None,
    no_prewarm: bool = True,
    no_aot: bool = True,
    no_sandbox: bool = False,
    extra_args: Sequence[str] = (),
    mode: Optional[str] = 'rust',
    timeout: float = 15.0,
) -> Any:
    """Start shiraz-daemon defaulting unconditionally to Rust mode."""
    resolved_mode = 'rust' if mode is None else mode
    return _rust_adapters.start_daemon(
        env=env,
        registry_dir=registry_dir,
        no_prewarm=no_prewarm,
        no_aot=no_aot,
        no_sandbox=no_sandbox,
        extra_args=extra_args,
        mode=resolved_mode,
        timeout=timeout,
    )


def tier(level: int) -> Callable[[Any], Any]:
    """Tag a TestCase class or test method with acceptance tier 1..4."""
    if level not in (1, 2, 3, 4):
        raise ValueError(f'Tier must be 1..4, got {level!r}')

    def decorator(obj: Any) -> Any:
        obj._accept_tier = level
        return obj

    return decorator


def feature(*names: str) -> Callable[[Any], Any]:
    """Tag a TestCase class or test method with one or more F1..F16 IDs."""
    if not names:
        raise ValueError('At least one feature name is required')
    normalized: List[str] = []
    for raw in names:
        name = raw.strip().upper()
        if name not in VALID_FEATURES:
            raise ValueError(f'Feature must be in F1..F16, got {raw!r}')
        if name not in normalized:
            normalized.append(name)
    feat_tuple = tuple(normalized)

    def decorator(obj: Any) -> Any:
        obj._accept_features = feat_tuple
        return obj

    return decorator


def target(kind: str) -> Callable[[Any], Any]:
    """Tag a TestCase class or test method with target ('host' or 'device')."""
    normalized = kind.strip().lower()
    if normalized not in VALID_TARGETS:
        raise ValueError(f'Target must be one of {VALID_TARGETS}, got {kind!r}')

    def decorator(obj: Any) -> Any:
        if isinstance(obj, type) and issubclass(obj, unittest.TestCase):
            obj._accept_target = normalized
            if normalized == 'device':
                orig_setup = obj.setUp

                @functools.wraps(orig_setup)
                def gated_setup(self: unittest.TestCase) -> None:
                    _, _, resolved_target = get_test_metadata(self)
                    if resolved_target == 'device':
                        device_probe.require_device_target()
                    orig_setup(self)

                obj.setUp = gated_setup  # type: ignore[method-assign]

                raw_setup_cls = obj.__dict__.get('setUpClass')
                if raw_setup_cls is not None:
                    orig_cls_fn = (
                        raw_setup_cls.__func__
                        if isinstance(raw_setup_cls, classmethod)
                        else raw_setup_cls
                    )

                    @classmethod
                    @functools.wraps(orig_cls_fn)
                    def gated_setup_class(cls: Any) -> None:
                        if getattr(cls, '_accept_target', None) == 'device':
                            device_probe.require_device_target()
                        orig_cls_fn(cls)

                    obj.setUpClass = gated_setup_class  # type: ignore[method-assign]
            return obj

        if callable(obj) and normalized == 'device':

            @functools.wraps(obj)
            def gated_fn(*args: Any, **kwargs: Any) -> Any:
                device_probe.require_device_target()
                return obj(*args, **kwargs)

            gated_fn._accept_target = normalized  # type: ignore[attr-defined]
            return gated_fn

        obj._accept_target = normalized
        return obj

    return decorator


def get_test_metadata(
    test_case: Any,
) -> Tuple[Optional[int], Tuple[str, ...], Optional[str]]:
    """Resolve (tier, features, target) from a TestCase instance, class, or callable."""
    if isinstance(test_case, unittest.TestCase):
        method_name = getattr(test_case, '_testMethodName', None)
        method = getattr(test_case, method_name, None) if method_name else None
        cls = type(test_case)
        t = getattr(method, '_accept_tier', None)
        if t is None:
            t = getattr(cls, '_accept_tier', None)
        f = getattr(method, '_accept_features', None)
        if not f:
            f = getattr(cls, '_accept_features', ())
        tgt = getattr(method, '_accept_target', None)
        if tgt is None:
            tgt = getattr(cls, '_accept_target', None)
        return t, tuple(f), tgt

    t = getattr(test_case, '_accept_tier', None)
    f = getattr(test_case, '_accept_features', ())
    tgt = getattr(test_case, '_accept_target', None)
    return t, tuple(f), tgt


@dataclass(frozen=True)
class ImageRGBA:
    width: int
    height: int
    data: bytes


def _paeth_predictor(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa = abs(p - a)
    pb = abs(p - b)
    pc = abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def build_png_rgba(
    width: int,
    height: int,
    rgba_bytes: bytes,
    *,
    filter_type: int = 0,
) -> bytes:
    """Encode raw RGBA bytes into a valid 8-bit color_type=6 PNG (filter 0..4)."""
    if width <= 0 or height <= 0:
        raise ValueError(f'Invalid PNG dimensions: {width}x{height}')
    if len(rgba_bytes) != width * height * 4:
        raise ValueError(f'Expected {width * height * 4} RGBA bytes, got {len(rgba_bytes)}')
    if filter_type not in (0, 1, 2, 3, 4):
        raise ValueError(f'Unsupported PNG filter_type: {filter_type}')

    bpp = 4
    stride = width * bpp
    raw = bytearray()
    prev_row = bytes(stride)
    for y in range(height):
        row = rgba_bytes[y * stride : (y + 1) * stride]
        raw.append(filter_type)
        if filter_type == 0:
            raw.extend(row)
        else:
            for i in range(stride):
                x_val = row[i]
                a = row[i - bpp] if i >= bpp else 0
                b = prev_row[i]
                c = prev_row[i - bpp] if i >= bpp else 0
                if filter_type == 1:
                    pred = a
                elif filter_type == 2:
                    pred = b
                elif filter_type == 3:
                    pred = (a + b) >> 1
                else:
                    pred = _paeth_predictor(a, b, c)
                raw.append((x_val - pred) & 0xFF)
        prev_row = row

    def chunk(ctype: bytes, payload: bytes) -> bytes:
        crc = zlib.crc32(ctype + payload) & 0xFFFFFFFF
        return struct.pack('>I4s', len(payload), ctype) + payload + struct.pack('>I', crc)

    ihdr = struct.pack('>IIBBBBB', width, height, 8, 6, 0, 0, 0)
    idat = zlib.compress(bytes(raw))
    return _PNG_SIG + chunk(b'IHDR', ihdr) + chunk(b'IDAT', idat) + chunk(b'IEND', b'')


def _unfilter_scanlines(
    raw: bytes,
    width: int,
    height: int,
    channels: int,
    bit_depth: int,
) -> bytes:
    bpp = max(1, (channels * bit_depth + 7) // 8)
    stride = (width * channels * bit_depth + 7) // 8
    expected_len = height * (1 + stride)
    if len(raw) != expected_len:
        raise ValueError(f'Unexpected PNG data length {len(raw)} != {expected_len}')

    out = bytearray(height * stride)
    prev = bytes(stride)
    for y in range(height):
        src_off = y * (1 + stride)
        ftype = raw[src_off]
        src_row = raw[src_off + 1 : src_off + 1 + stride]
        dst_off = y * stride
        if ftype == 0:
            out[dst_off : dst_off + stride] = src_row
        elif ftype in (1, 2, 3, 4):
            recon = bytearray(stride)
            for i in range(stride):
                a = recon[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                if ftype == 1:
                    pred = a
                elif ftype == 2:
                    pred = b
                elif ftype == 3:
                    pred = (a + b) >> 1
                else:
                    pred = _paeth_predictor(a, b, c)
                recon[i] = (src_row[i] + pred) & 0xFF
            out[dst_off : dst_off + stride] = recon
        else:
            raise ValueError(f'Unsupported PNG scanline filter type: {ftype}')
        prev = out[dst_off : dst_off + stride]
    return bytes(out)


def _unpack_subbyte_samples(row: bytes, width: int, bit_depth: int) -> List[int]:
    if bit_depth == 8:
        return list(row[:width])
    mask = (1 << bit_depth) - 1
    samples_per_byte = 8 // bit_depth
    vals: List[int] = []
    for x in range(width):
        byte_val = row[x // samples_per_byte]
        shift = 8 - bit_depth * ((x % samples_per_byte) + 1)
        vals.append((byte_val >> shift) & mask)
    return vals


def parse_png_rgba(blob: bytes) -> ImageRGBA:
    """Decode and validate a non-interlaced PNG (color types 0, 2, 3, 4, 6) to RGBA."""
    if not blob.startswith(_PNG_SIG):
        raise ValueError('Invalid PNG signature')

    pos = len(_PNG_SIG)
    ihdr_data: Optional[bytes] = None
    plte_data: Optional[bytes] = None
    trns_data: Optional[bytes] = None
    idats: List[bytes] = []
    saw_iend = False

    while pos < len(blob):
        if pos + 8 > len(blob):
            raise ValueError('Truncated PNG chunk header')
        length, ctype = struct.unpack('>I4s', blob[pos : pos + 8])
        pos += 8
        if pos + length + 4 > len(blob):
            raise ValueError(f'Truncated PNG chunk {ctype!r}')
        cdata = blob[pos : pos + length]
        pos += length
        (expected_crc,) = struct.unpack('>I', blob[pos : pos + 4])
        pos += 4
        actual_crc = zlib.crc32(ctype + cdata) & 0xFFFFFFFF
        if actual_crc != expected_crc:
            raise ValueError(f'PNG CRC mismatch in {ctype!r}: {actual_crc:#x} != {expected_crc:#x}')

        if ctype == b'IHDR':
            if ihdr_data is not None or len(cdata) != 13:
                raise ValueError('Invalid or duplicate IHDR chunk')
            ihdr_data = cdata
        elif ctype == b'PLTE':
            if len(cdata) % 3 != 0 or not cdata:
                raise ValueError('Invalid PLTE chunk length')
            plte_data = cdata
        elif ctype == b'tRNS':
            trns_data = cdata
        elif ctype == b'IDAT':
            idats.append(cdata)
        elif ctype == b'IEND':
            saw_iend = True
            break

    if ihdr_data is None or not saw_iend or not idats:
        raise ValueError('Incomplete PNG: missing IHDR, IDAT, or IEND')

    width, height, bit_depth, color_type, comp, flt, interlace = struct.unpack(
        '>IIBBBBB', ihdr_data
    )
    if width <= 0 or height <= 0:
        raise ValueError(f'Invalid PNG dimensions: {width}x{height}')
    if comp != 0 or flt != 0:
        raise ValueError(f'Unsupported PNG compression={comp} filter={flt}')
    if interlace != 0:
        raise ValueError('Interlaced PNG is not supported')

    valid_depths = {
        0: (1, 2, 4, 8, 16),
        2: (8, 16),
        3: (1, 2, 4, 8),
        4: (8, 16),
        6: (8, 16),
    }
    if color_type not in valid_depths or bit_depth not in valid_depths[color_type]:
        raise ValueError(f'Unsupported PNG color_type={color_type} bit_depth={bit_depth}')
    if color_type == 3 and plte_data is None:
        raise ValueError('Indexed PNG (color_type=3) missing PLTE chunk')

    channels = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}[color_type]
    raw = zlib.decompress(b''.join(idats))
    unfiltered = _unfilter_scanlines(raw, width, height, channels, bit_depth)
    stride = (width * channels * bit_depth + 7) // 8

    rgba = bytearray(width * height * 4)
    if color_type == 6 and bit_depth == 8:
        rgba[:] = unfiltered
        return ImageRGBA(width=width, height=height, data=bytes(rgba))

    trns_gray: Optional[int] = None
    trns_rgb: Optional[Tuple[int, int, int]] = None
    if color_type == 0 and trns_data and len(trns_data) >= 2:
        (trns_gray,) = struct.unpack('>H', trns_data[:2])
    elif color_type == 2 and trns_data and len(trns_data) >= 6:
        trns_rgb = struct.unpack('>HHH', trns_data[:6])

    for y in range(height):
        row = unfiltered[y * stride : (y + 1) * stride]
        dst_row = y * width * 4
        if color_type == 6 and bit_depth == 16:
            for x in range(width):
                s = x * 8
                d = dst_row + x * 4
                rgba[d] = row[s]
                rgba[d + 1] = row[s + 2]
                rgba[d + 2] = row[s + 4]
                rgba[d + 3] = row[s + 6]
        elif color_type == 2:
            step = 3 if bit_depth == 8 else 6
            for x in range(width):
                s = x * step
                d = dst_row + x * 4
                if bit_depth == 8:
                    r, g, b = row[s], row[s + 1], row[s + 2]
                    raw_rgb = (r, g, b)
                else:
                    r16, g16, b16 = struct.unpack('>HHH', row[s : s + 6])
                    r, g, b = r16 >> 8, g16 >> 8, b16 >> 8
                    raw_rgb = (r16, g16, b16)
                a = 0 if trns_rgb is not None and raw_rgb == trns_rgb else 255
                rgba[d : d + 4] = bytes((r, g, b, a))
        elif color_type == 4:
            step = 2 if bit_depth == 8 else 4
            for x in range(width):
                s = x * step
                d = dst_row + x * 4
                g_val = row[s]
                a_val = row[s + 1] if bit_depth == 8 else row[s + 2]
                rgba[d : d + 4] = bytes((g_val, g_val, g_val, a_val))
        elif color_type == 0:
            if bit_depth == 16:
                for x in range(width):
                    (raw_g,) = struct.unpack('>H', row[x * 2 : x * 2 + 2])
                    g_val = raw_g >> 8
                    a_val = 0 if trns_gray is not None and raw_g == trns_gray else 255
                    rgba[dst_row + x * 4 : dst_row + x * 4 + 4] = bytes(
                        (g_val, g_val, g_val, a_val)
                    )
            else:
                samples = _unpack_subbyte_samples(row, width, bit_depth)
                max_sample = (1 << bit_depth) - 1
                for x, raw_g in enumerate(samples):
                    g_val = (raw_g * 255) // max_sample
                    a_val = 0 if trns_gray is not None and raw_g == trns_gray else 255
                    rgba[dst_row + x * 4 : dst_row + x * 4 + 4] = bytes(
                        (g_val, g_val, g_val, a_val)
                    )
        elif color_type == 3:
            assert plte_data is not None
            samples = _unpack_subbyte_samples(row, width, bit_depth)
            palette_len = len(plte_data) // 3
            for x, idx in enumerate(samples):
                if idx >= palette_len:
                    raise ValueError(f'PNG palette index {idx} out of range ({palette_len})')
                p = idx * 3
                a_val = trns_data[idx] if trns_data and idx < len(trns_data) else 255
                rgba[dst_row + x * 4 : dst_row + x * 4 + 4] = bytes(
                    (plte_data[p], plte_data[p + 1], plte_data[p + 2], a_val)
                )

    return ImageRGBA(width=width, height=height, data=bytes(rgba))


def _read_ppm_tokens(blob: bytes, count: int) -> Tuple[List[bytes], int]:
    tokens: List[bytes] = []
    pos = 0
    n = len(blob)
    while len(tokens) < count and pos < n:
        ch = blob[pos : pos + 1]
        if ch in b' \t\r\n':
            pos += 1
            continue
        if ch == b'#':
            nl = blob.find(b'\n', pos)
            pos = n if nl == -1 else nl + 1
            continue
        start = pos
        while pos < n and blob[pos : pos + 1] not in b' \t\r\n#':
            pos += 1
        tokens.append(blob[start:pos])
    if len(tokens) < count:
        raise ValueError('Truncated PPM header')
    return tokens, pos


def parse_ppm_rgba(blob: bytes) -> ImageRGBA:
    """Decode binary (P6) or ASCII (P3) PPM bytes into RGBA."""
    tokens, pos = _read_ppm_tokens(blob, 4)
    magic = tokens[0]
    if magic not in (b'P6', b'P3'):
        raise ValueError(f'Unsupported PPM magic: {magic!r}')
    width = int(tokens[1])
    height = int(tokens[2])
    maxval = int(tokens[3])
    if width <= 0 or height <= 0 or not 1 <= maxval <= 65535:
        raise ValueError(f'Invalid PPM parameters: {width}x{height} maxval={maxval}')

    rgba = bytearray(width * height * 4)
    if magic == b'P6':
        if pos >= len(blob) or blob[pos : pos + 1] not in b' \t\r\n':
            raise ValueError('Missing whitespace delimiter after P6 maxval')
        pos += 1
        sample_bytes = 1 if maxval < 256 else 2
        expected = width * height * 3 * sample_bytes
        payload = blob[pos:]
        if len(payload) < expected:
            raise ValueError(f'Truncated P6 pixel data: {len(payload)} < {expected}')
        for i in range(width * height):
            d = i * 4
            if sample_bytes == 1:
                s = i * 3
                r, g, b = payload[s], payload[s + 1], payload[s + 2]
            else:
                s = i * 6
                r, g, b = struct.unpack('>HHH', payload[s : s + 6])
            if maxval != 255:
                r = (r * 255 + maxval // 2) // maxval
                g = (g * 255 + maxval // 2) // maxval
                b = (b * 255 + maxval // 2) // maxval
            rgba[d : d + 4] = bytes((r, g, b, 255))
        return ImageRGBA(width=width, height=height, data=bytes(rgba))

    body_tokens, _ = _read_ppm_tokens(blob[pos:], width * height * 3)
    for i in range(width * height):
        r = int(body_tokens[i * 3])
        g = int(body_tokens[i * 3 + 1])
        b = int(body_tokens[i * 3 + 2])
        if maxval != 255:
            r = (r * 255 + maxval // 2) // maxval
            g = (g * 255 + maxval // 2) // maxval
            b = (b * 255 + maxval // 2) // maxval
        rgba[i * 4 : i * 4 + 4] = bytes((r, g, b, 255))
    return ImageRGBA(width=width, height=height, data=bytes(rgba))


def load_image_rgba(source: Union[Path, str, bytes, bytearray]) -> ImageRGBA:
    """Load PNG or PPM image from bytes or filesystem path into ImageRGBA."""
    if isinstance(source, (bytes, bytearray)):
        blob = bytes(source)
    else:
        blob = Path(source).read_bytes()
    if blob.startswith(_PNG_SIG):
        return parse_png_rgba(blob)
    if blob.startswith((b'P6', b'P3')):
        return parse_ppm_rgba(blob)
    raise ValueError('Unsupported image format (expected PNG or PPM P6/P3)')


def crop_rgba(img: ImageRGBA, x: int, y: int, w: int, h: int) -> ImageRGBA:
    if x < 0 or y < 0 or w <= 0 or h <= 0 or x + w > img.width or y + h > img.height:
        raise ValueError(f'Crop {(x, y, w, h)} out of bounds for {img.width}x{img.height}')
    out = bytearray(w * h * 4)
    src_stride = img.width * 4
    dst_stride = w * 4
    for row in range(h):
        src_off = (y + row) * src_stride + x * 4
        dst_off = row * dst_stride
        out[dst_off : dst_off + dst_stride] = img.data[src_off : src_off + dst_stride]
    return ImageRGBA(width=w, height=h, data=bytes(out))


def non_black_stats(
    img: ImageRGBA,
    region: Optional[Tuple[int, int, int, int]] = None,
    threshold: int = 10,
) -> Dict[str, float]:
    target_img = crop_rgba(img, *region) if region is not None else img
    data = target_img.data
    n_px = target_img.width * target_img.height
    non_black = 0
    luma_sum = 0.0
    luma_sq_sum = 0.0
    for off in range(0, len(data), 4):
        r = data[off]
        g = data[off + 1]
        b = data[off + 2]
        if r > threshold or g > threshold or b > threshold:
            non_black += 1
        luma = 0.2126 * r + 0.7152 * g + 0.0722 * b
        luma_sum += luma
        luma_sq_sum += luma * luma
    mean_luma = luma_sum / n_px
    variance = max(0.0, (luma_sq_sum / n_px) - (mean_luma * mean_luma))
    return {
        'non_black_ratio': non_black / float(n_px),
        'mean_luma': mean_luma,
        'luma_variance': variance,
        'pixel_count': float(n_px),
    }


def image_variance(
    img: ImageRGBA,
    region: Optional[Tuple[int, int, int, int]] = None,
) -> float:
    return non_black_stats(img, region=region)['luma_variance']


def is_region_non_black(
    img: ImageRGBA,
    region: Optional[Tuple[int, int, int, int]] = None,
    *,
    threshold: int = 10,
    min_ratio: float = 0.01,
) -> bool:
    stats = non_black_stats(img, region=region, threshold=threshold)
    return stats['non_black_ratio'] >= min_ratio


def compare_images(
    a: ImageRGBA,
    b: ImageRGBA,
    region: Optional[Tuple[int, int, int, int]] = None,
    *,
    diff_threshold: int = 4,
) -> Dict[str, float]:
    img_a = crop_rgba(a, *region) if region is not None else a
    img_b = crop_rgba(b, *region) if region is not None else b
    if img_a.width != img_b.width or img_a.height != img_b.height:
        raise ValueError(
            f'Image dimension mismatch: {img_a.width}x{img_a.height} vs '
            f'{img_b.width}x{img_b.height}'
        )
    n_px = img_a.width * img_a.height
    da = img_a.data
    db = img_b.data
    abs_sum = 0
    max_diff = 0
    changed = 0
    for off in range(0, len(da), 4):
        dr = abs(da[off] - db[off])
        dg = abs(da[off + 1] - db[off + 1])
        db_val = abs(da[off + 2] - db[off + 2])
        abs_sum += dr + dg + db_val
        px_max = max(dr, dg, db_val)
        if px_max > max_diff:
            max_diff = px_max
        if px_max > diff_threshold:
            changed += 1
    return {
        'mae': abs_sum / float(n_px * 3),
        'max_diff': float(max_diff),
        'changed_ratio': changed / float(n_px),
    }


def _region_mean_luma(img: ImageRGBA, rect: Tuple[int, int, int, int]) -> Optional[float]:
    rx, ry, rw, rh = rect
    if rw <= 0 or rh <= 0:
        return None
    return non_black_stats(img, region=(rx, ry, rw, rh))['mean_luma']


def check_shadow_halo(
    img: ImageRGBA,
    card_bbox: Tuple[int, int, int, int],
    *,
    band_px: int = 24,
    margin_px: int = 8,
) -> Dict[str, Any]:
    """Measure shadow halo darkening and left/right, top/bottom symmetry around card_bbox."""
    cx, cy, cw, ch = card_bbox
    if cw <= 0 or ch <= 0 or cx < 0 or cy < 0 or cx + cw > img.width or cy + ch > img.height:
        raise ValueError(f'Invalid card_bbox {card_bbox} for {img.width}x{img.height}')
    if band_px <= 0:
        raise ValueError(f'band_px must be positive, got {band_px}')

    left_rect = (max(0, cx - band_px), cy, min(cx, band_px), ch)
    right_rect = (cx + cw, cy, max(0, min(img.width - (cx + cw), band_px)), ch)
    top_rect = (cx, max(0, cy - band_px), cw, min(cy, band_px))
    bottom_rect = (cx, cy + ch, cw, max(0, min(img.height - (cy + ch), band_px)))

    left_mean = _region_mean_luma(img, left_rect)
    right_mean = _region_mean_luma(img, right_rect)
    top_mean = _region_mean_luma(img, top_rect)
    bottom_mean = _region_mean_luma(img, bottom_rect)

    band_means = [m for m in (left_mean, right_mean, top_mean, bottom_mean) if m is not None]
    if not band_means:
        raise ValueError('No exterior halo pixels available around card_bbox')

    hx0 = max(0, cx - band_px)
    hy0 = max(0, cy - band_px)
    hx1 = min(img.width, cx + cw + band_px)
    hy1 = min(img.height, cy + ch + band_px)

    ox0 = max(0, hx0 - margin_px)
    oy0 = max(0, hy0 - margin_px)
    ox1 = min(img.width, hx1 + margin_px)
    oy1 = min(img.height, hy1 + margin_px)

    bg_sum = 0.0
    bg_count = 0
    data = img.data
    for py in range(oy0, oy1):
        row_off = py * img.width * 4
        in_y = hy0 <= py < hy1
        for px in range(ox0, ox1):
            if in_y and hx0 <= px < hx1:
                continue
            off = row_off + px * 4
            bg_sum += 0.2126 * data[off] + 0.7152 * data[off + 1] + 0.0722 * data[off + 2]
            bg_count += 1

    bg_mean_luma = (
        bg_sum / bg_count
        if bg_count > 0
        else non_black_stats(img, region=(cx, cy, cw, ch))['mean_luma']
    )

    halo_mean = sum(band_means) / len(band_means)
    darkening_delta = bg_mean_luma - halo_mean
    left_dark = (bg_mean_luma - left_mean) if left_mean is not None else 0.0
    right_dark = (bg_mean_luma - right_mean) if right_mean is not None else 0.0
    top_dark = (bg_mean_luma - top_mean) if top_mean is not None else 0.0
    bottom_dark = (bg_mean_luma - bottom_mean) if bottom_mean is not None else 0.0

    lr_asym = (
        abs(left_mean - right_mean)
        if left_mean is not None and right_mean is not None
        else float('inf')
    )
    tb_asym = (
        abs(top_mean - bottom_mean)
        if top_mean is not None and bottom_mean is not None
        else float('inf')
    )
    available_darks = [
        bg_mean_luma - m for m in (left_mean, right_mean, top_mean, bottom_mean) if m is not None
    ]
    has_halo = darkening_delta > 1.0 and all(d > 0.25 for d in available_darks)

    return {
        'bg_mean_luma': bg_mean_luma,
        'halo_mean_luma': halo_mean,
        'left_mean': left_mean,
        'right_mean': right_mean,
        'top_mean': top_mean,
        'bottom_mean': bottom_mean,
        'left_darkening': left_dark,
        'right_darkening': right_dark,
        'top_darkening': top_dark,
        'bottom_darkening': bottom_dark,
        'darkening_delta': darkening_delta,
        'lr_asymmetry': lr_asym,
        'tb_asymmetry': tb_asym,
        'has_halo': has_halo,
    }


@dataclass(frozen=True)
class AudioInspection:
    duration_sec: float
    codec: str
    sample_rate: int
    channels: int
    mean_volume_db: float
    max_volume_db: float
    n_samples: int
    is_non_silent: bool


def _parse_db_value(raw: str) -> float:
    return float('-inf') if raw == '-inf' else float(raw)


def inspect_audio_file(
    path: Union[Path, str],
    *,
    silence_threshold_db: float = -75.0,
    timeout: float = 30.0,
) -> AudioInspection:
    """Inspect audio file stream metadata and volume using ffprobe and ffmpeg."""
    audio_path = Path(path)
    if not audio_path.is_file():
        raise FileNotFoundError(f'Audio file not found: {audio_path}')

    probe = subprocess.run(
        [
            'ffprobe',
            '-v',
            'quiet',
            '-print_format',
            'json',
            '-show_format',
            '-show_streams',
            str(audio_path),
        ],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=True,
    )
    meta = json.loads(probe.stdout)
    streams = meta.get('streams') or []
    audio_stream = next(
        (s for s in streams if isinstance(s, dict) and s.get('codec_type') == 'audio'),
        None,
    )
    if audio_stream is None:
        raise ValueError(f'No audio stream found in {audio_path}')

    fmt = meta.get('format') or {}
    duration_raw = audio_stream.get('duration') or fmt.get('duration') or '0'
    duration_sec = float(duration_raw)
    codec = str(audio_stream.get('codec_name') or '')
    sample_rate = int(audio_stream.get('sample_rate') or 0)
    channels = int(audio_stream.get('channels') or 0)

    vol = subprocess.run(
        [
            'ffmpeg',
            '-nostdin',
            '-hide_banner',
            '-i',
            str(audio_path),
            '-af',
            'volumedetect',
            '-f',
            'null',
            '-',
        ],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=True,
    )
    stderr = vol.stderr or ''
    n_matches = _VOL_NSAMPLES_RE.findall(stderr)
    mean_matches = _VOL_MEAN_RE.findall(stderr)
    max_matches = _VOL_MAX_RE.findall(stderr)
    if not n_matches or not mean_matches or not max_matches:
        raise ValueError(f'Failed to parse ffmpeg volumedetect output: {stderr[-400:]}')

    n_samples = int(n_matches[-1])
    mean_db = _parse_db_value(mean_matches[-1])
    max_db = _parse_db_value(max_matches[-1])
    is_non_silent = n_samples > 0 and max_db > silence_threshold_db

    return AudioInspection(
        duration_sec=duration_sec,
        codec=codec,
        sample_rate=sample_rate,
        channels=channels,
        mean_volume_db=mean_db,
        max_volume_db=max_db,
        n_samples=n_samples,
        is_non_silent=is_non_silent,
    )


def parse_frame_stats_file(source: Union[Path, str]) -> List[Dict[str, Any]]:
    """Parse SHIRAZ_FRAME_STATS file lines: index frame tick present total presented end."""
    if isinstance(source, Path):
        text = source.read_text(encoding='utf-8')
    elif isinstance(source, str) and '\n' not in source and Path(source).is_file():
        text = Path(source).read_text(encoding='utf-8')
    else:
        text = str(source)

    rows: List[Dict[str, Any]] = []
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        parts = line.split()
        if len(parts) != 7:
            raise ValueError(f'Expected 7 fields in frame stats row, got {len(parts)}: {line!r}')
        rows.append(
            {
                'index': int(parts[0]),
                'frame': int(parts[1]),
                'tick_ms': float(parts[2]),
                'present_ms': float(parts[3]),
                'total_ms': float(parts[4]),
                'presented': bool(int(parts[5])),
                'end_ms': float(parts[6]),
            }
        )
    return rows


def parse_frame_stats_summary(text: str) -> Optional[Dict[str, float]]:
    """Parse final SHIRAZ_FRAME_STATS stderr summary line."""
    summary: Optional[Dict[str, float]] = None
    for raw in text.splitlines():
        match = _FRAME_STATS_SUMMARY_RE.search(raw.strip())
        if not match:
            continue
        parsed: Dict[str, float] = {}
        for k, v in _KV_TOKEN_RE.findall(match.group(1)):
            parsed[k] = int(v) if k in ('frames', 'presented') else float(v)
        if parsed:
            summary = parsed
    return summary


def parse_frame_stats(
    file_source: Optional[Union[Path, str]] = None,
    stderr_text: Optional[str] = None,
) -> Dict[str, Any]:
    """Parse both SHIRAZ_FRAME_STATS sample file and stderr summary."""
    return {
        'samples': parse_frame_stats_file(file_source) if file_source is not None else [],
        'summary': parse_frame_stats_summary(stderr_text) if stderr_text is not None else None,
    }


def _coerce_trace_value(raw: str) -> Any:
    if raw == 'true':
        return True
    if raw == 'false':
        return False
    if re.fullmatch(r'-?\d+', raw):
        return int(raw)
    if re.fullmatch(r'-?\d+\.\d+', raw):
        return float(raw)
    return raw


def parse_trace_frames(text: str) -> Dict[str, List[Dict[str, Any]]]:
    """Extract SHIRAZ_TRACE_FRAMES and presentation trace events from stderr logs."""
    result: Dict[str, List[Dict[str, Any]]] = {key: [] for key in TRACE_FRAME_KEYS}
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        match = _TRACE_FRAME_RE.search(line)
        if not match:
            continue
        matched_key = match.group(1)
        rest = (match.group(2) or '').strip()
        entry: Dict[str, Any] = {'raw': line}
        if matched_key in ('SHIRAZ_IME_VIEWPORT', 'SHIRAZ_FRAME_CAPTURE'):
            dims_match = re.match(r'^(\d+)x(\d+)\b(.*)$', rest)
            if dims_match:
                entry['width'] = int(dims_match.group(1))
                entry['height'] = int(dims_match.group(2))
                rest = dims_match.group(3).strip()
        for k, v in _KV_TOKEN_RE.findall(rest):
            entry[k] = _coerce_trace_value(v)
        result[matched_key].append(entry)
    return result


def run_cargo_test(
    crate_or_args: Union[str, Sequence[str]],
    *,
    locked: bool = True,
    timeout: float = 180.0,
    check: bool = False,
) -> subprocess.CompletedProcess[str]:
    """Run `cargo test` in rust/ for a crate name or explicit cargo test args."""
    if isinstance(crate_or_args, str):
        cmd = ['cargo', 'test', '-p', crate_or_args]
        if locked:
            cmd.append('--locked')
    else:
        cmd = ['cargo', 'test', *crate_or_args]
    return subprocess.run(
        cmd,
        cwd=str(RUST_ROOT),
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=check,
    )


def run_commit_guard(
    *,
    check: bool = False,
    timeout: float = 30.0,
) -> subprocess.CompletedProcess[str]:
    """Run scripts/commit_guard.py in repository root."""
    return subprocess.run(
        [sys.executable, str(SHIRAZ_ROOT / 'scripts' / 'commit_guard.py')],
        cwd=str(SHIRAZ_ROOT),
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=check,
    )
