# SPDX-License-Identifier: GPL-3.0-only
"""Dynamic pure-stdlib fixture builders for Shiraz E2E tests (Tiers 1-4).

All binary fixtures (APKs, DEX, AXML, ARSC, ELF, PNG, WebP, SQLite, Unix sockets)
are synthesized dynamically in memory or inside `tempfile.TemporaryDirectory` so
no binary artifacts are ever committed to `rust/tests/e2e/`.
"""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import socket
import struct
import tempfile
from typing import Dict, List, Mapping, Optional, Sequence, Tuple
import zipfile
import zlib

ANDROID_NS = 'http://schemas.android.com/apk/res/android'

DELTACHAT_APK = Path('/home/spectre/shiraz/tmp-shiraz-check/deltachat-gplay-release-2.62.0.apk')
OSMAND_APK = Path('/home/spectre/net.osmand-5.5.1.apk')
FDROID_APK = Path('/home/spectre/Downloads/F-Droid.apk')

DEVICE_PROFILE_KEYS = (
    'build.model',
    'build.manufacturer',
    'build.brand',
    'build.device',
    'build.product',
    'build.hardware',
    'build.board',
    'build.bootloader',
    'build.serial',
    'build.host',
    'build.user',
    'build.time',
    'build.id',
    'build.incremental',
    'build.release',
    'build.securityPatch',
    'build.type',
    'build.tags',
    'build.display',
    'build.abi',
    'settings.androidId',
    'settings.screenBrightness',
    'input.touchscreen',
    'sensors.available',
    'network.transport',
    'network.connected',
    'wifi.enabled',
    'telephony.simCountryIso',
    'telephony.simOperator',
    'telephony.networkCountryIso',
    'telephony.networkOperatorName',
    'telephony.phoneType',
    'telephony.simState',
    'telephony.networkType',
)


class TempWorkspace:
    """Isolated per-test XDG + HOME + XDG_RUNTIME_DIR temporary workspace."""

    def __init__(self, prefix: str = 'shiraz-e2e-') -> None:
        self._tmp = tempfile.TemporaryDirectory(prefix=prefix)
        self.root = Path(self._tmp.name)
        self.home = self.root / 'home'
        self.data_home = self.root / 'xdg-data'
        self.cache_home = self.root / 'xdg-cache'
        self.config_home = self.root / 'xdg-config'
        self.state_home = self.root / 'xdg-state'
        self.runtime_dir = self.root / 'xdg-runtime'
        for d in (
            self.home,
            self.data_home,
            self.cache_home,
            self.config_home,
            self.state_home,
            self.runtime_dir,
        ):
            d.mkdir(mode=0o700, parents=True, exist_ok=True)
        self._sockets: List[socket.socket] = []

    def env(self, extra: Optional[Mapping[str, str]] = None) -> Dict[str, str]:
        env = dict(os.environ)
        env.update(
            {
                'HOME': str(self.home),
                'XDG_DATA_HOME': str(self.data_home),
                'XDG_CACHE_HOME': str(self.cache_home),
                'XDG_CONFIG_HOME': str(self.config_home),
                'XDG_STATE_HOME': str(self.state_home),
                'XDG_RUNTIME_DIR': str(self.runtime_dir),
            }
        )
        for key in list(env):
            if key.startswith('SHIRAZ_HOST_XDG_'):
                del env[key]
        if extra:
            env.update(extra)
        return env

    def create_wayland_socket(self, name: str = 'wayland-1') -> Path:
        sock_path = self.runtime_dir / name
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.bind(str(sock_path))
        sock.listen(1)
        self._sockets.append(sock)
        return sock_path

    def cleanup(self) -> None:
        for sock in self._sockets:
            try:
                sock.close()
            except OSError:
                pass
        self._sockets.clear()
        self._tmp.cleanup()

    def __enter__(self) -> 'TempWorkspace':
        return self

    def __exit__(self, *_: object) -> None:
        self.cleanup()


def _uleb128(value: int) -> bytes:
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            out.append(byte | 0x80)
        else:
            out.append(byte)
            return bytes(out)


def build_dex(
    *,
    class_name: str = 'Lsample/Main;',
    magic_version: bytes = b'035',
    include_framework_method: bool = True,
) -> bytes:
    """Build a valid minimal DEX file (112B header, sorted strings, class def)."""
    if include_framework_method:
        strings = sorted(
            ['Landroid/app/Activity;', 'Landroid/os/Bundle;', class_name, 'V', 'onCreate']
        )
        type_strings = [
            'Landroid/app/Activity;',
            'Landroid/os/Bundle;',
            class_name,
            'V',
        ]
    else:
        strings = sorted([class_name, 'Ljava/lang/Object;', 'V', 'run'])
        type_strings = [class_name, 'Ljava/lang/Object;', 'V']

    string_idx = {s: i for i, s in enumerate(strings)}
    count = len(strings)
    type_count = len(type_strings)
    string_off = 112
    type_off = string_off + count * 4
    proto_off = type_off + type_count * 4
    method_off = proto_off + 12
    class_off = method_off + 8
    params_off = class_off + 32
    data_off = params_off + (6 if include_framework_method else 0)
    data = bytearray(data_off)
    string_offsets = []
    for text in strings:
        string_offsets.append(len(data))
        raw = text.encode('utf-8')
        data.extend(_uleb128(len(text)) + raw + b'\x00')
    data[:8] = b'dex\n' + magic_version + b'\x00'
    struct.pack_into('<III', data, 32, len(data), 112, 0x12345678)
    for off, size, start in [
        (56, count, string_off),
        (64, type_count, type_off),
        (72, 1, proto_off),
        (88, 1, method_off),
        (96, 1, class_off),
    ]:
        struct.pack_into('<II', data, off, size, start)
    for i, pos in enumerate(string_offsets):
        struct.pack_into('<I', data, string_off + i * 4, pos)
    for i, tname in enumerate(type_strings):
        struct.pack_into('<I', data, type_off + i * 4, string_idx[tname])
    if include_framework_method:
        v_type_idx = type_strings.index('V')
        struct.pack_into('<III', data, proto_off, string_idx['V'], v_type_idx, params_off)
        struct.pack_into('<HHI', data, method_off, 0, 0, string_idx['onCreate'])
        struct.pack_into('<I', data, class_off, type_strings.index(class_name))
        struct.pack_into('<IH', data, params_off, 1, type_strings.index('Landroid/os/Bundle;'))
    else:
        v_type_idx = type_strings.index('V')
        struct.pack_into('<III', data, proto_off, string_idx['V'], v_type_idx, 0)
        struct.pack_into('<HHI', data, method_off, 1, 0, string_idx['run'])
        struct.pack_into('<I', data, class_off, type_strings.index(class_name))
    data[12:32] = hashlib.sha1(data[32:]).digest()
    struct.pack_into('<I', data, 8, zlib.adler32(data[12:]) & 0xFFFFFFFF)
    return bytes(data)


def build_corrupted_dex(kind: str = 'bad_magic') -> bytes:
    """Build malformed DEX variants for negative testing."""
    valid = bytearray(build_dex())
    if kind == 'bad_magic':
        valid[:8] = b'dex\n999\x00'
    elif kind == 'bad_endian':
        struct.pack_into('<I', valid, 40, 0x78563412)
    elif kind == 'truncated':
        return bytes(valid[:64])
    elif kind == 'bad_string_offset':
        struct.pack_into('<I', valid, 112, 0x7FFFFFF0)
    else:
        raise ValueError(f'Unknown corrupted DEX kind: {kind}')
    return bytes(valid)


def build_plain_manifest_xml(
    package: str = 'sample.app',
    *,
    label: str = 'Sample App',
    activity: str = '.MainActivity',
    services: Sequence[Mapping[str, str]] = (),
    receivers: Sequence[Mapping[str, str]] = (),
    providers: Sequence[Mapping[str, str]] = (),
    min_sdk: int = 24,
    version_code: int = 1,
    version_name: str = '1.0',
    application_attrs: Optional[Mapping[str, str]] = None,
) -> bytes:
    """Build a plain UTF-8 AndroidManifest.xml string."""
    parts = [
        '<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
        f'package="{package}" android:versionCode="{version_code}" '
        f'android:versionName="{version_name}">',
        f'  <uses-sdk android:minSdkVersion="{min_sdk}"/>',
    ]
    app_extra = ''
    if application_attrs:
        app_extra = ' ' + ' '.join(f'android:{k}="{v}"' for k, v in application_attrs.items())
    parts.append(f'  <application android:label="{label}"{app_extra}>')
    if activity:
        parts.append(
            f'    <activity android:name="{activity}" android:exported="true">'
            '<intent-filter>'
            '<action android:name="android.intent.action.MAIN"/>'
            '<category android:name="android.intent.category.LAUNCHER"/>'
            '</intent-filter></activity>'
        )
    for svc in services:
        attrs = ' '.join(f'android:{k}="{v}"' for k, v in svc.items())
        parts.append(f'    <service {attrs}/>')
    for rcv in receivers:
        attrs = ' '.join(f'android:{k}="{v}"' for k, v in rcv.items())
        parts.append(f'    <receiver {attrs}/>')
    for prv in providers:
        attrs = ' '.join(f'android:{k}="{v}"' for k, v in prv.items())
        parts.append(f'    <provider {attrs}/>')
    parts.append('  </application>')
    parts.append('</manifest>')
    return ('\n'.join(parts) + '\n').encode('utf-8')


def build_invalid_doctype_xml(package: str = 'sample.app') -> bytes:
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<!DOCTYPE manifest [<!ENTITY x "y">]>\n'
        f'<manifest package="{package}"><application/></manifest>\n'
    ).encode('utf-8')


def _res_pool_len8(val: int) -> bytes:
    if val < 128:
        return bytes([val])
    return bytes([(0x80 | (val >> 8)) & 0xFF, val & 0xFF])


def build_res_string_pool(strings: Sequence[str], *, utf8: bool = True) -> bytes:
    """Build an Android ResStringPool chunk (type 0x0001)."""
    offsets = []
    data = bytearray()
    for text in strings:
        offsets.append(len(data))
        raw16 = text.encode('utf-16-le')
        unit_len = len(raw16) // 2
        if utf8:
            raw = text.encode('utf-8')
            data.extend(_res_pool_len8(unit_len) + _res_pool_len8(len(raw)) + raw + b'\x00')
        else:
            data.extend(struct.pack('<H', unit_len) + raw16 + b'\x00\x00')
    while len(data) % 4:
        data.append(0)
    header = 28
    start = header + 4 * len(strings)
    body = b''.join(struct.pack('<I', o) for o in offsets) + bytes(data)
    return (
        struct.pack(
            '<HHIIIIII',
            1,
            header,
            header + len(body),
            len(strings),
            0,
            0x100 if utf8 else 0,
            start,
            0,
        )
        + body
    )


def build_axml_manifest(
    *,
    package: str = 'sample.app',
    utf8: bool = True,
    label_res_id: Optional[int] = 0x7F010001,
    icon_res_id: Optional[int] = 0x7F010002,
    label_literal: Optional[str] = None,
    with_res_map: bool = False,
    foreground_service_type: Optional[int] = None,
    service_metadata: bool = False,
) -> bytes:
    """Build a binary Android AXML manifest."""
    strings: List[str] = [ANDROID_NS]

    def idx(value: Optional[str]) -> int:
        if value is None:
            return 0xFFFFFFFF
        if value not in strings:
            strings.append(value)
        return strings.index(value)

    if with_res_map:
        # Reserve indices 1..2 for attribute names with resource IDs.
        idx('label')
        idx('icon')

    def node(tag: str, attrs: Sequence[Tuple[Optional[str], str, object]], children: bytes = b''):
        attr_bytes = bytearray()
        for ns, name, val in attrs:
            if isinstance(val, tuple):
                dtype, data = val
                raw_idx = 0xFFFFFFFF
            elif isinstance(val, int):
                dtype, data = 0x10, val
                raw_idx = 0xFFFFFFFF
            else:
                dtype, data = 0x03, idx(str(val))
                raw_idx = data
            attr_bytes.extend(
                struct.pack('<IIIHBBI', idx(ns), idx(name), raw_idx, 8, 0, dtype, data)
            )
        head = struct.pack('<HHIII', 0x102, 16, 36 + len(attr_bytes), 1, 0xFFFFFFFF)
        head += struct.pack(
            '<IIHHHHHH', 0xFFFFFFFF, idx(tag), 20, 20, len(attrs), 0, 0, 0
        )
        end = struct.pack('<HHIIIII', 0x103, 16, 24, 1, 0xFFFFFFFF, 0xFFFFFFFF, idx(tag))
        return head + bytes(attr_bytes) + children + end

    intent = node(
        'intent-filter',
        (),
        node('action', [(ANDROID_NS, 'name', 'android.intent.action.MAIN')])
        + node('category', [(ANDROID_NS, 'name', 'android.intent.category.LAUNCHER')]),
    )
    activity = node('activity', [(ANDROID_NS, 'name', '.Main')], intent)

    svc_bytes = b''
    if foreground_service_type is not None or service_metadata:
        svc_attrs: List[Tuple[Optional[str], str, object]] = [(ANDROID_NS, 'name', '.Worker')]
        if foreground_service_type is not None:
            svc_attrs.append((ANDROID_NS, 'foregroundServiceType', (0x11, foreground_service_type)))
        svc_children = b''
        if service_metadata:
            svc_children = node(
                'meta-data',
                [(ANDROID_NS, 'name', 'meta_key'), (ANDROID_NS, 'value', 'meta_val')],
            )
        svc_bytes = node('service', svc_attrs, svc_children)

    app_attrs: List[Tuple[Optional[str], str, object]] = []
    if label_literal is not None:
        app_attrs.append((ANDROID_NS, 'label', label_literal))
    elif label_res_id is not None:
        app_attrs.append((ANDROID_NS, 'label', (0x01, label_res_id)))
    if icon_res_id is not None:
        app_attrs.append((ANDROID_NS, 'icon', (0x01, icon_res_id)))

    tree = node(
        'manifest',
        [(None, 'package', package)],
        node('uses-sdk', [(ANDROID_NS, 'minSdkVersion', 24)])
        + node('application', app_attrs, activity + svc_bytes),
    )

    res_map = b''
    if with_res_map:
        ids = [0, 0x01010001, 0x01010002]
        res_map = struct.pack('<HHI', 0x0180, 8, 8 + 4 * len(ids)) + struct.pack(
            '<' + 'I' * len(ids), *ids
        )

    pooled = build_res_string_pool(strings, utf8=utf8)
    total = 8 + len(pooled) + len(res_map) + len(tree)
    return struct.pack('<HHI', 3, 8, total) + pooled + res_map + tree


def build_arsc_config(
    *,
    sdk: int = 0,
    ui_mode: int = 0,
    density: int = 0,
    language: bytes = b'\x00\x00\x00\x00',
    extra_offset: Optional[int] = None,
    extra_byte: int = 1,
) -> bytes:
    """Build a 64-byte ResTable_config struct."""
    config = bytearray(64)
    struct.pack_into('<I', config, 0, len(config))
    config[8:12] = language
    struct.pack_into('<BBH', config, 12, 0, 0, density)
    struct.pack_into('<H', config, 24, sdk)
    config[29] = ui_mode
    if extra_offset is not None:
        config[extra_offset] = extra_byte
    return bytes(config)


def build_arsc_type_chunk(
    type_id: int,
    entries: Mapping[int, Tuple[int, int, bool]],
    *,
    density: int = 0,
    flags: int = 0,
    language: bytes = b'\x00\x00\x00\x00',
    sdk: int = 0,
    ui_mode: int = 0,
    extra_offset: Optional[int] = None,
) -> bytes:
    """Build a ResTable_type chunk (0x0201); flags 1=sparse, 2=offset16."""
    config = build_arsc_config(
        sdk=sdk,
        ui_mode=ui_mode,
        density=density,
        language=language,
        extra_offset=extra_offset,
    )
    blobs = bytearray()
    offsets: Dict[int, int] = {}
    for index, (data_type, data, compact) in sorted(entries.items()):
        offsets[index] = len(blobs)
        if compact:
            blobs.extend(struct.pack('<HHI', 0, 0x0008 | (data_type << 8), data))
        else:
            blobs.extend(struct.pack('<HHI', 8, 0, 0) + struct.pack('<HBBI', 8, 0, data_type, data))
    count = (max(entries) + 1 if entries else 0) if not (flags & 1) else len(entries)
    if flags & 1:
        table = b''.join(struct.pack('<HH', i, offsets[i] // 4) for i in sorted(offsets))
    elif flags & 2:
        table = b''.join(
            struct.pack('<H', offsets[i] // 4 if i in offsets else 0xFFFF) for i in range(count)
        )
    else:
        table = b''.join(struct.pack('<I', offsets.get(i, 0xFFFFFFFF)) for i in range(count))
    while len(table) % 4:
        table += b'\xff\xff'
    header = 20 + len(config)
    entries_start = header + len(table)
    return (
        struct.pack(
            '<HHIBBHII',
            0x0201,
            header,
            entries_start + len(blobs),
            type_id,
            flags,
            0,
            count,
            entries_start,
        )
        + config
        + table
        + bytes(blobs)
    )


def build_arsc_table(
    strings: Sequence[str],
    chunks: Sequence[bytes],
    *,
    package_name: str = 'sample.app',
    package_id: int = 0x7F,
    utf8: bool = True,
) -> bytes:
    """Build a complete resources.arsc ResTable binary."""
    package_header = 288
    name = package_name.encode('utf-16-le').ljust(256, b'\x00')
    body = b''.join(chunks)
    package = (
        struct.pack('<HHII', 0x0200, package_header, package_header + len(body), package_id)
        + name
        + struct.pack('<IIIII', 0, 0, 0, 0, 0)
        + body
    )
    pooled = build_res_string_pool(strings, utf8=utf8)
    return struct.pack('<HHII', 2, 12, 12 + len(pooled) + len(package), 1) + pooled + package


def build_arsc_ref_chain(depth: int, final_label: str = 'Resolved Label') -> bytes:
    """Build a resources.arsc chain 0x7f010000 -> ... -> string(final_label)."""
    entries: Dict[int, Tuple[int, int, bool]] = {}
    for i in range(depth):
        entries[i] = (0x01, 0x7F010000 + i + 1, False)
    entries[depth] = (0x03, 0, False)
    return build_arsc_table([final_label], [build_arsc_type_chunk(1, entries)])


def build_elf(
    *,
    bits: int = 64,
    machine: Optional[int] = None,
    needed: str = 'libandroid.so',
    undefined_sym: str = 'ANativeWindow_lock',
    extra_strings: Sequence[str] = (),
) -> bytes:
    """Build a valid 32-bit or 64-bit little-endian ELF with STRTAB, DYNSYM, DYNAMIC."""
    if machine is None:
        machine = 62 if bits == 64 else 3
    header = 64 if bits == 64 else 52
    stride = 64 if bits == 64 else 40
    sections = 4
    offset = header + sections * stride
    sym_bytes = undefined_sym.encode('ascii')
    needed_bytes = needed.encode('ascii')
    extra_blob = b''.join(s.encode('ascii') + b'\x00' for s in extra_strings)
    strings = b'\x00' + sym_bytes + b'\x00' + needed_bytes + b'\x00' + extra_blob
    needed_off = 1 + len(sym_bytes) + 1
    symbol_size = 24 if bits == 64 else 16
    dynamic_size = 16 if bits == 64 else 8
    symoff = offset + len(strings)
    dynoff = symoff + 2 * symbol_size
    blob = bytearray(dynoff + dynamic_size * 2)
    blob[:7] = b'\x7fELF' + bytes([2 if bits == 64 else 1, 1, 1])
    struct.pack_into('<HHI', blob, 16, 3, machine, 1)  # ET_DYN, e_machine, e_version
    if bits == 64:
        struct.pack_into('<Q', blob, 40, header)
        struct.pack_into('<H', blob, 52, header)
        struct.pack_into('<HH', blob, 58, stride, sections)
        sym = struct.pack('<IBBHQQ', 1, 0x12, 0, 0, 0, 0)
        dyn = struct.pack('<qQqQ', 1, needed_off, 0, 0)
        fmt = '<IIQQQQIIQQ'
    else:
        struct.pack_into('<I', blob, 32, header)
        struct.pack_into('<H', blob, 40, header)
        struct.pack_into('<HH', blob, 46, stride, sections)
        sym = struct.pack('<IIIBBH', 1, 0, 0, 0x12, 0, 0)
        dyn = struct.pack('<iIiI', 1, needed_off, 0, 0)
        fmt = '<IIIIIIIIII'
    for i, kind, off, size, link, ent in [
        (1, 3, offset, len(strings), 0, 0),
        (2, 11, symoff, symbol_size * 2, 1, symbol_size),
        (3, 6, dynoff, len(dyn), 1, dynamic_size),
    ]:
        struct.pack_into(fmt, blob, header + i * stride, 0, kind, 0, 0, off, size, link, 0, 1, ent)
    blob[offset : offset + len(strings)] = strings
    blob[symoff + symbol_size : symoff + 2 * symbol_size] = sym
    blob[dynoff:] = dyn
    return bytes(blob)


def build_elf_arch_stub(machine: int = 183, bits: int = 64) -> bytes:
    """Build a minimal 64-byte ELF header stub for ABI/architecture detection."""
    blob = bytearray(64)
    blob[:7] = b'\x7fELF' + bytes([2 if bits == 64 else 1, 1, 1])
    struct.pack_into('<HHI', blob, 16, 3, machine, 1)
    struct.pack_into('<H', blob, 52 if bits == 64 else 40, 64 if bits == 64 else 52)
    return bytes(blob)


def build_png(
    width: int = 1,
    height: int = 1,
    rgba: Tuple[int, int, int, int] = (46, 134, 222, 255),
) -> bytes:
    """Build a valid minimal RGBA PNG image using pure stdlib zlib."""

    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack('>I', len(data)) + tag + data + struct.pack('>I', crc)

    ihdr = struct.pack('>IIBBBBB', width, height, 8, 6, 0, 0, 0)
    row = b'\x00' + bytes(rgba) * width
    idat = zlib.compress(row * height, 9)
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', ihdr) + chunk(b'IDAT', idat) + chunk(b'IEND', b'')


def build_webp_stub() -> bytes:
    return b'RIFF' + struct.pack('<I', 20) + b'WEBPVP8 ' + bytes(16)


def build_jpg_stub() -> bytes:
    return b'\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xd9'


def build_adaptive_icon_xml(bg_color: int = 0xFF336699, fg_res_id: int = 0x7F010003) -> bytes:
    """Build binary AXML <adaptive-icon> referencing a background color and foreground drawable."""
    strings = [ANDROID_NS, 'adaptive-icon', 'background', 'foreground', 'drawable']

    def idx(text: str) -> int:
        return strings.index(text)

    def elem(tag: str, attrs: Sequence[Tuple[str, int, int]], children: bytes = b'') -> bytes:
        body = bytearray(
            struct.pack('<IIHHHHHH', 0xFFFFFFFF, idx(tag), 20, 20, len(attrs), 0, 0, 0)
        )
        for name, dtype, data in attrs:
            body.extend(struct.pack('<IIIHBBI', 0, idx(name), 0xFFFFFFFF, 8, 0, dtype, data))
        start = struct.pack('<HHIII', 0x102, 16, 16 + len(body), 1, 0xFFFFFFFF) + bytes(body)
        end = struct.pack('<HHIIIII', 0x103, 16, 24, 1, 0xFFFFFFFF, 0xFFFFFFFF, idx(tag))
        return start + children + end

    children = elem('background', [('drawable', 0x1C, bg_color)]) + elem(
        'foreground', [('drawable', 0x01, fg_res_id)]
    )
    tree = elem('adaptive-icon', [], children)
    pooled = build_res_string_pool(strings, utf8=False)
    return struct.pack('<HHI', 3, 8, 8 + len(pooled) + len(tree)) + pooled + tree


def build_vector_xml() -> bytes:
    return (
        '<vector xmlns:android="http://schemas.android.com/apk/res/android" '
        'android:width="24dp" android:height="24dp"/>'
    ).encode('utf-8')


def build_apk(
    dest: Path,
    *,
    manifest_bytes: Optional[bytes] = None,
    dex_bytes: Optional[bytes] = None,
    arsc_bytes: Optional[bytes] = None,
    extra_files: Optional[Mapping[str, bytes]] = None,
    include_dex: bool = True,
) -> Path:
    """Assemble a dynamic APK ZIP archive inside `dest`."""
    if manifest_bytes is None:
        manifest_bytes = build_plain_manifest_xml()
    if include_dex and dex_bytes is None:
        dex_bytes = build_dex()
    with zipfile.ZipFile(dest, 'w', compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr('AndroidManifest.xml', manifest_bytes)
        if include_dex and dex_bytes is not None:
            zf.writestr('classes.dex', dex_bytes)
        if arsc_bytes is not None:
            zf.writestr('resources.arsc', arsc_bytes)
        if extra_files:
            for name, payload in extra_files.items():
                zf.writestr(name, payload)
    return dest


def build_malformed_zip(dest: Path, kind: str) -> Path:
    """Create malformed ZIP/APK archives for security & boundary tests."""
    if kind == 'traversal':
        with zipfile.ZipFile(dest, 'w') as zf:
            zf.writestr('AndroidManifest.xml', build_plain_manifest_xml())
            zf.writestr('../escape.txt', b'bad')
    elif kind == 'duplicate':
        with zipfile.ZipFile(dest, 'w') as zf:
            zf.writestr('AndroidManifest.xml', build_plain_manifest_xml())
            zf.writestr('classes.dex', build_dex())
            zf.writestr('classes.dex', build_dex())
    elif kind == 'missing_manifest':
        with zipfile.ZipFile(dest, 'w') as zf:
            zf.writestr('classes.dex', build_dex())
    elif kind == 'encrypted':
        # Build a tiny ZIP with central-directory & local general-purpose bit 0 set.
        buf = bytearray()
        name = b'AndroidManifest.xml'
        body = b'<manifest package="a.b"/>'
        crc = zlib.crc32(body) & 0xFFFFFFFF
        local = (
            struct.pack(
                '<IHHHHHIIIHH',
                0x04034B50,
                20,
                1,
                0,
                0,
                0,
                crc,
                len(body),
                len(body),
                len(name),
                0,
            )
            + name
            + body
        )
        cd_off = len(local)
        cd = (
            struct.pack(
                '<IHHHHHHIIIHHHHHII',
                0x02014B50,
                20,
                20,
                1,
                0,
                0,
                0,
                crc,
                len(body),
                len(body),
                len(name),
                0,
                0,
                0,
                0,
                0,
                0,
            )
            + name
        )
        eocd = struct.pack('<IHHHHIIH', 0x06054B50, 0, 0, 1, 1, len(cd), cd_off, 0)
        buf.extend(local)
        buf.extend(cd)
        buf.extend(eocd)
        dest.write_bytes(bytes(buf))
    else:
        raise ValueError(f'Unknown malformed zip kind: {kind}')
    return dest


# ---- Wire Payload Codecs (Spec 01/02/03/05/07) ----


def encode_1zhs(payload_obj: object, *, fd_count: int = 0) -> bytes:
    """Encode a 1ZHS frame (12B LE header <III + compact UTF-8 JSON)."""
    raw = json.dumps(payload_obj, separators=(',', ':'), allow_nan=False).encode('utf-8')
    return struct.pack('<III', 0x315A4853, len(raw), fd_count) + raw


def decode_1zhs(frame: bytes) -> Tuple[object, int]:
    """Decode a raw 1ZHS frame buffer."""
    if len(frame) < 12:
        raise ValueError('Short 1ZHS header')
    magic, size, fd_count = struct.unpack_from('<III', frame, 0)
    if magic != 0x315A4853:
        raise ValueError('Bad 1ZHS magic')
    if len(frame) != 12 + size:
        raise ValueError('1ZHS payload size mismatch')
    return json.loads(frame[12:].decode('utf-8')), fd_count


def encode_warm_pool(
    *,
    data_dir: str,
    app_lib_dir: str,
    cp_apk: str,
    env_pairs: Sequence[Tuple[str, str]] = (),
    prop_pairs: Sequence[Tuple[str, str]] = (),
    activity_args: Sequence[str] = (),
) -> bytes:
    """Encode a big-endian WarmPool handoff payload."""
    parts: List[bytes] = []

    def add_str(s: str) -> None:
        raw = s.encode('utf-8')
        parts.append(struct.pack('>I', len(raw)) + raw)

    add_str(data_dir)
    add_str(app_lib_dir)
    add_str(cp_apk)
    parts.append(struct.pack('>I', len(env_pairs)))
    for k, v in env_pairs:
        add_str(k)
        add_str(v)
    parts.append(struct.pack('>I', len(prop_pairs)))
    for k, v in prop_pairs:
        add_str(k)
        add_str(v)
    parts.append(struct.pack('>I', len(activity_args)))
    for arg in activity_args:
        add_str(arg)
    return b''.join(parts)


def decode_warm_pool(blob: bytes) -> Dict[str, object]:
    """Decode a big-endian WarmPool handoff payload."""
    pos = 0

    def take_str() -> str:
        nonlocal pos
        if pos + 4 > len(blob):
            raise ValueError('Truncated WarmPool length')
        (n,) = struct.unpack_from('>I', blob, pos)
        pos += 4
        if pos + n > len(blob):
            raise ValueError('Truncated WarmPool string')
        s = blob[pos : pos + n].decode('utf-8')
        pos += n
        return s

    def take_u32() -> int:
        nonlocal pos
        if pos + 4 > len(blob):
            raise ValueError('Truncated WarmPool count')
        (n,) = struct.unpack_from('>I', blob, pos)
        pos += 4
        return n

    data_dir = take_str()
    app_lib_dir = take_str()
    cp_apk = take_str()
    env_count = take_u32()
    if env_count > 256:
        raise ValueError('WarmPool env_count > 256')
    env_pairs = [(take_str(), take_str()) for _ in range(env_count)]
    prop_count = take_u32()
    if prop_count > 128:
        raise ValueError('WarmPool prop_count > 128')
    prop_pairs = [(take_str(), take_str()) for _ in range(prop_count)]
    arg_count = take_u32()
    if arg_count > 64:
        raise ValueError('WarmPool arg_count > 64')
    activity_args = [take_str() for _ in range(arg_count)]
    if pos != len(blob):
        raise ValueError('Trailing WarmPool bytes')
    return {
        'data_dir': data_dir,
        'app_lib_dir': app_lib_dir,
        'cp_apk': cp_apk,
        'env_pairs': env_pairs,
        'prop_pairs': prop_pairs,
        'activity_args': activity_args,
    }


def encode_sync_dispatch(claim: Mapping[str, object]) -> bytes:
    """Encode a big-endian SyncDispatch binary payload (version 3)."""
    adapter = claim['adapter']
    account = claim['account']
    extras = claim['extras']
    out = bytearray(struct.pack('!I', 3))

    def put_str(val: str) -> None:
        raw = val.encode('utf-8')
        out.extend(struct.pack('!I', len(raw)) + raw)

    for s in (
        claim['request_id'],
        adapter['package'],
        adapter['component'],
        adapter['authority'],
        account['name'],
        account['type'],
    ):
        put_str(str(s))
    out.extend(struct.pack('!I', len(extras)))
    tags = {
        'null': 0,
        'boolean': 1,
        'int': 2,
        'long': 3,
        'float': 4,
        'double': 5,
        'string': 6,
        'account': 7,
    }
    for k, item in sorted(extras.items()):
        put_str(k)
        kind, val = item['type'], item['value']
        out.append(tags[kind])
        if kind in ('boolean', 'int', 'long', 'float', 'double'):
            fmt = {'boolean': '!B', 'int': '!i', 'long': '!q', 'float': '!f', 'double': '!d'}[kind]
            out.extend(struct.pack(fmt, val))
        elif kind == 'string':
            put_str(val)
        elif kind == 'account':
            put_str(val['name'])
            put_str(val['type'])
    return bytes(out)


def encode_spr(values: Mapping[str, object]) -> bytes:
    """Encode Java HostPreferences .spr binary store (MAGIC 0x53505231)."""
    out = bytearray(struct.pack('>II', 0x53505231, len(values)))

    def put_str(s: Optional[str]) -> None:
        if s is None:
            out.extend(struct.pack('>i', -1))
            return
        raw16 = s.encode('utf-16-be')
        out.extend(struct.pack('>i', len(raw16) // 2))
        out.extend(raw16)

    for key, val in sorted(values.items()):
        put_str(key)
        if isinstance(val, bool):
            out.extend(struct.pack('>BB', 5, 1 if val else 0))
        elif isinstance(val, int):
            if -(1 << 31) <= val < (1 << 31):
                out.extend(struct.pack('>Bi', 2, val))
            else:
                out.extend(struct.pack('>Bq', 3, val))
        elif isinstance(val, float):
            bits = struct.unpack('>i', struct.pack('>f', val))[0]
            out.extend(struct.pack('>Bi', 4, bits))
        elif isinstance(val, str):
            out.append(1)
            put_str(val)
        elif isinstance(val, (set, frozenset, list, tuple)):
            items = list(val)
            out.extend(struct.pack('>Bi', 6, len(items)))
            for item in items:
                put_str(item)
        else:
            raise ValueError(f'Unsupported .spr value type: {type(val).__name__}')
    return bytes(out)


def decode_spr(blob: bytes) -> Dict[str, object]:
    """Decode Java HostPreferences .spr binary store."""
    if len(blob) < 8:
        raise ValueError('Short .spr header')
    magic, count = struct.unpack_from('>Ii', blob, 0)
    if magic != 0x53505231 or count < 0 or count > 65536:
        raise ValueError('Invalid .spr magic or count')
    pos = 8

    def take_str() -> Optional[str]:
        nonlocal pos
        if pos + 4 > len(blob):
            raise ValueError('Truncated .spr string len')
        (n,) = struct.unpack_from('>i', blob, pos)
        pos += 4
        if n == -1:
            return None
        if n < 0 or pos + n * 2 > len(blob):
            raise ValueError('Invalid .spr string len')
        s = blob[pos : pos + n * 2].decode('utf-16-be')
        pos += n * 2
        return s

    out: Dict[str, object] = {}
    for _ in range(count):
        key = take_str()
        if key is None or key in out:
            raise ValueError('Invalid or duplicate .spr key')
        if pos >= len(blob):
            raise ValueError('Truncated .spr tag')
        tag = blob[pos]
        pos += 1
        if tag == 1:
            val = take_str()
            if val is None:
                raise ValueError('Null .spr string value')
            out[key] = val
        elif tag == 2:
            (out[key],) = struct.unpack_from('>i', blob, pos)
            pos += 4
        elif tag == 3:
            (out[key],) = struct.unpack_from('>q', blob, pos)
            pos += 8
        elif tag == 4:
            (bits,) = struct.unpack_from('>i', blob, pos)
            pos += 4
            (out[key],) = struct.unpack('>f', struct.pack('>i', bits))
        elif tag == 5:
            b = blob[pos]
            pos += 1
            if b not in (0, 1):
                raise ValueError('Invalid .spr boolean')
            out[key] = b == 1
        elif tag == 6:
            (sc,) = struct.unpack_from('>i', blob, pos)
            pos += 4
            if sc < 0 or sc > 65536:
                raise ValueError('Invalid .spr set count')
            items = set()
            for _ in range(sc):
                item = take_str()
                if item is None or item in items:
                    raise ValueError('Invalid or duplicate .spr set item')
                items.add(item)
            out[key] = items
        else:
            raise ValueError(f'Unknown .spr tag {tag}')
    if pos != len(blob):
        raise ValueError('Trailing .spr bytes')
    return out


def encode_shzmap2(
    uuid_bytes: bytes,
    mappings: Sequence[Tuple[int, int, int, int, int]],
    paths: Sequence[bytes],
) -> bytes:
    """Encode a SHZMAP2 named cache catalog."""
    out = bytearray(b'SHZMAP2\x00' + uuid_bytes + struct.pack('<I', len(mappings)))
    for entry, path in zip(mappings, paths):
        out.extend(struct.pack('<QQQQQ', *entry))
        out.extend(struct.pack('<I', len(path)) + path)
    return bytes(out)


def encode_shzf(
    *,
    width: int = 2,
    height: int = 2,
    revision: int = 1,
    flags: int = 0,
    pid: int = 1234,
    pixels: Optional[bytes] = None,
) -> bytes:
    """Encode a SHZF shared-memory frame export (4096B LE header + BGRA pixels)."""
    stride = width * 4
    header = bytearray(4096)
    struct.pack_into(
        '<IIQIIIII', header, 0, 0x465A4853, 1, revision, width, height, stride, flags, pid
    )
    if pixels is None:
        pixels = b'\x10\x20\x30\xff' * (width * height)
    return bytes(header) + pixels


def properties_text_encode(values: Mapping[str, object]) -> str:
    """Encode dict in Java Properties.load(Reader) escaping format."""
    escapes = {
        '\\': '\\\\',
        '\n': '\\n',
        '\r': '\\r',
        '\t': '\\t',
        '\f': '\\f',
        ' ': '\\ ',
        '=': '\\=',
        ':': '\\:',
        '#': '\\#',
        '!': '\\!',
    }

    def esc(val: object) -> str:
        return ''.join(
            escapes.get(ch, ('\\u%04x' % ord(ch)) if ord(ch) < 32 else ch) for ch in str(val)
        )

    return ''.join(
        f'{esc(k)}={esc(v)}\n' for k, v in sorted(values.items()) if v is not None
    )


# ---- Platform & Runtime Mock Builders ----


def build_sysfs_big_little(
    base: Path,
    *,
    little_count: int = 4,
    big_count: int = 4,
    little_freq: int = 1766400,
    big_freq: int = 2649600,
    use_scaling: bool = False,
) -> Path:
    """Build a synthetic /sys/devices/system/cpu big.LITTLE sysfs tree."""
    fname = 'scaling_max_freq' if use_scaling else 'cpuinfo_max_freq'
    for idx in range(little_count + big_count):
        cpufreq = base / f'cpu{idx}' / 'cpufreq'
        cpufreq.mkdir(parents=True, exist_ok=True)
        freq = little_freq if idx < little_count else big_freq
        (cpufreq / fname).write_text(f'{freq}\n', encoding='ascii')
    return base


def build_sysfs_devfreq(
    base: Path,
    *,
    name: str = '5000000.qcom,kgsl-3d0-gpu',
    min_freq: int = 180000000,
    max_freq: int = 710000000,
) -> Path:
    """Build a synthetic /sys/class/devfreq/*gpu* sysfs directory."""
    gpu_dir = base / name
    gpu_dir.mkdir(parents=True, exist_ok=True)
    (gpu_dir / 'min_freq').write_text(f'{min_freq}\n', encoding='ascii')
    (gpu_dir / 'max_freq').write_text(f'{max_freq}\n', encoding='ascii')
    return gpu_dir


def build_mock_nix_tree(root: Path, *, arch: str = 'x86_64') -> Dict[str, Path]:
    """Create a synthetic NixOS /nix/store + bin/_shiraz-env.sh + loader tree."""
    is_arm = arch in ('aarch64', 'arm64')
    loader_name = 'ld-linux-aarch64.so.1' if is_arm else 'ld-linux-x86-64.so.2'
    nix_store = root / 'nix' / 'store'
    glibc_lib = nix_store / f'aaaa-{arch}-glibc-2.42' / 'lib'
    glibc_lib.mkdir(parents=True, exist_ok=True)
    loader = glibc_lib / loader_name
    loader.write_bytes(build_elf_arch_stub(183 if arch in ('aarch64', 'arm64') else 62))
    glvnd_lib = nix_store / f'bbbb-{arch}-libglvnd' / 'lib'
    glvnd_lib.mkdir(parents=True, exist_ok=True)
    (glvnd_lib / 'libEGL.so.1').write_bytes(b'\x7fELF' + bytes(60))

    bin_dir = root / 'bin'
    bin_dir.mkdir(parents=True, exist_ok=True)
    env_sh = bin_dir / '_shiraz-env.sh'
    env_sh.write_text(
        f'export SHIRAZ_RUNTIME_LOADER="{loader}"\n'
        f'export SHIRAZ_PREPEND_LIBRARY_PATH="{glibc_lib}:{glvnd_lib}"\n'
        'export SHIRAZ_LOCAL_LIB_DIR="$ROOT/.local/lib-nix"\n',
        encoding='utf-8',
    )
    local_lib_nix = root / '.local' / 'lib-nix'
    local_lib_nix.mkdir(parents=True, exist_ok=True)
    maps_file = root / 'proc_maps.txt'
    maps_file.write_text(
        f'7f0000000000-7f0000020000 r-xp 00000000 00:01 100 {loader}\n'
        f'7f0000100000-7f0000110000 r-xp 00000000 00:01 101 {glvnd_lib / "libEGL.so.1"}\n',
        encoding='utf-8',
    )
    return {
        'root': root,
        'loader': loader,
        'env_sh': env_sh,
        'maps': maps_file,
        'nix_store': nix_store,
        'local_lib_nix': local_lib_nix,
    }


def build_device_profile(
    dest: Path, *, abi: str = 'x86_64', overrides: Optional[Mapping[str, str]] = None
) -> Path:
    """Write a complete 34-key device_profile.properties file."""
    vals = {
        'build.model': 'Pixel 4a',
        'build.manufacturer': 'Google',
        'build.brand': 'google',
        'build.device': 'sunfish',
        'build.product': 'sunfish',
        'build.hardware': 'sunfish',
        'build.board': 'sunfish',
        'build.bootloader': 'b5-0.3',
        'build.serial': 'EMULATOR1234ABCD',
        'build.host': 'abfarm-01',
        'build.user': 'android-build',
        'build.time': '1700000000',
        'build.id': 'OPM1.171019.011',
        'build.incremental': '4448085',
        'build.release': '8.1.0',
        'build.securityPatch': '2021-08-05',
        'build.type': 'user',
        'build.tags': 'release-keys',
        'build.display': 'sunfish-user 8.1.0 OPM1.171019.011 4448085 release-keys',
        'build.abi': abi,
        'settings.androidId': '0123456789abcdef',
        'settings.screenBrightness': '128',
        'input.touchscreen': 'true',
        'sensors.available': 'false',
        'network.transport': 'wifi',
        'network.connected': 'true',
        'wifi.enabled': 'true',
        'telephony.simCountryIso': '',
        'telephony.simOperator': '',
        'telephony.networkCountryIso': '',
        'telephony.networkOperatorName': '',
        'telephony.phoneType': '0',
        'telephony.simState': '1',
        'telephony.networkType': '0',
    }
    if overrides:
        vals.update(overrides)
        vals['build.display'] = ' '.join(
            (
                vals['build.product'] + '-' + vals['build.type'],
                vals['build.release'],
                vals['build.id'],
                vals['build.incremental'],
                vals['build.tags'],
            )
        )
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(''.join(f'{k}={vals[k]}\n' for k in sorted(vals)), encoding='utf-8')
    return dest


def build_sandbox_plan(
    dest: Path,
    *,
    read_only_paths: Sequence[str],
    read_write_paths: Sequence[str],
    seccomp_deny_network: bool = False,
    rlimit_as_bytes: int = 2147483648,
    rlimit_nproc: int = 32,
) -> Path:
    """Write a Linux Landlock/seccomp sandbox plan.json file."""
    plan = {
        'backend': 'landlock-seccomp',
        'no_new_privs': True,
        'read_only_paths': list(read_only_paths),
        'read_write_paths': list(read_write_paths),
        'seccomp_deny_network': seccomp_deny_network,
        'rlimit_as_bytes': rlimit_as_bytes,
        'rlimit_nproc': rlimit_nproc,
    }
    dest.write_text(json.dumps(plan, indent=2) + '\n', encoding='utf-8')
    return dest


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def build_mock_art_tree(root: Path) -> Tuple[Path, Path]:
    """Create a minimal mock ART host/build directory tree for runtime_inputs/launch_command."""
    host = root / 'context' / 'art_standalone' / 'out' / 'host' / 'linux-x86'
    (host / 'bin').mkdir(parents=True, exist_ok=True)
    (host / 'lib64').mkdir(parents=True, exist_ok=True)
    (host / 'framework').mkdir(parents=True, exist_ok=True)
    (host / 'bin' / 'dalvikvm64').write_text('#!/bin/sh\nexit 0\n', encoding='utf-8')
    (host / 'bin' / 'dalvikvm64').chmod(0o755)
    (host / 'bin' / 'dex2oat').write_text('#!/bin/sh\nexit 0\n', encoding='utf-8')
    (host / 'bin' / 'dex2oat').chmod(0o755)
    for jar in (
        'core-oj.jar',
        'core-libart.jar',
        'okhttp.jar',
        'bouncycastle.jar',
        'apache-xml.jar',
    ):
        (host / 'framework' / jar).write_bytes(b'PK\x05\x06' + bytes(18))

    build = root / 'build'
    (build / 'framework-res').mkdir(parents=True, exist_ok=True)
    (build / 'shiraz-framework.jar').write_bytes(b'PK\x05\x06' + bytes(18))
    (build / 'shiraz-warm-pool.jar').write_bytes(b'PK\x05\x06' + bytes(18))
    (build / 'framework-res' / 'framework-res.apk').write_bytes(b'PK\x05\x06' + bytes(18))
    (build / 'libshiraz_runtime.so').write_bytes(build_elf_arch_stub(62))
    (build / 'libshiraz-warm-pool.so').write_bytes(build_elf_arch_stub(62))
    (root / 'VERSION').write_text('0.363.2\n', encoding='utf-8')
    return root, host
