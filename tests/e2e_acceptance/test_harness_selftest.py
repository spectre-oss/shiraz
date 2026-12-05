# SPDX-License-Identifier: GPL-3.0-only
"""Offline self-tests for tests/e2e_acceptance harness, device_probe, and runner."""

from __future__ import annotations

import contextlib
import io
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import time
import typing
from typing import Any, Dict, List, Optional
import unittest
from unittest import mock
import wave
import zlib

sys.dont_write_bytecode = True

ACCEPT_DIR = Path(__file__).resolve().parent
if str(ACCEPT_DIR) not in sys.path:
    sys.path.insert(0, str(ACCEPT_DIR))

import device_probe  # noqa: E402
import harness  # noqa: E402
import runner  # noqa: E402

_MOCK_AGENT_SCRIPT = """
import base64
import json
import pathlib
import struct
import sys
import zlib

marker_path = pathlib.Path(sys.argv[1])

def make_png_2x2():
    sig = b'\\x89PNG\\r\\n\\x1a\\n'
    def chunk(ctype, data):
        crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
        return struct.pack('>I4s', len(data), ctype) + data + struct.pack('>I', crc)
    ihdr = struct.pack('>IIBBBBB', 2, 2, 8, 6, 0, 0, 0)
    row = b'\\x00' + b'\\x10\\x20\\x30\\xff\\x40\\x50\\x60\\xff'
    idat = zlib.compress(row + row)
    return sig + chunk(b'IHDR', ihdr) + chunk(b'IDAT', idat) + chunk(b'IEND', b'')

state = {'keyboard_visible': False, 'screen_locked': False, 'wayland': 'wayland-1',
         'uinput_access': True}
try:
    for line in sys.stdin:
        req = json.loads(line)
        action = req.get('action')
        if action == 'status':
            resp = {'ok': True, 'result': dict(state)}
        elif action == 'wake':
            resp = {'ok': True, 'result': {'awake': True}}
        elif action == 'screenshot':
            b64 = base64.b64encode(make_png_2x2()).decode('ascii')
            resp = {'ok': True, 'result': {'width': 2, 'height': 2, 'png_base64': b64}}
        elif action == 'keyboard':
            vis = req.get('visible')
            if type(vis) is not bool:
                resp = {'ok': False, 'error': 'visible must be bool'}
            else:
                state['keyboard_visible'] = vis
                resp = {'ok': True, 'result': dict(state)}
        elif action == 'mouse':
            resp = {'ok': True, 'result': {'injected': True, 'dx': req.get('dx', 0)}}
        elif action == 'touch':
            frames = req.get('frames', [])
            if not frames:
                resp = {'ok': False, 'error': 'empty frames'}
            else:
                resp = {'ok': True, 'result': {'injected': True, 'frames': len(frames)}}
        else:
            resp = {'ok': False, 'error': f'Unknown action: {action}'}
        print(json.dumps(resp), flush=True)
finally:
    marker_path.write_text('CLEANUP_ON_EOF\\n', encoding='utf-8')
"""


def _build_custom_png(
    width: int,
    height: int,
    bit_depth: int,
    color_type: int,
    scanlines: bytes,
    *,
    plte: Optional[bytes] = None,
    trns: Optional[bytes] = None,
) -> bytes:
    def chunk(ctype: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
        return struct.pack('>I4s', len(data), ctype) + data + struct.pack('>I', crc)

    parts = [
        b'\x89PNG\r\n\x1a\n',
        chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, bit_depth, color_type, 0, 0, 0)),
    ]
    if plte is not None:
        parts.append(chunk(b'PLTE', plte))
    if trns is not None:
        parts.append(chunk(b'tRNS', trns))
    parts.append(chunk(b'IDAT', zlib.compress(scanlines)))
    parts.append(chunk(b'IEND', b''))
    return b''.join(parts)


class ImageCodecAndChecksSelfTest(unittest.TestCase):
    def test_png_roundtrip_all_filters_0_to_4(self) -> None:
        width, height = 4, 3
        pixels = bytearray()
        for y in range(height):
            for x in range(width):
                r = (x * 53 + y * 19) & 0xFF
                g = (x * 17 + y * 71) & 0xFF
                b = (x * 91 + y * 7) & 0xFF
                pixels.extend((r, g, b, 255))
        raw_rgba = bytes(pixels)
        for ftype in (0, 1, 2, 3, 4):
            png = harness.build_png_rgba(width, height, raw_rgba, filter_type=ftype)
            decoded = harness.parse_png_rgba(png)
            self.assertEqual(decoded.width, width)
            self.assertEqual(decoded.height, height)
            self.assertEqual(decoded.data, raw_rgba, f'filter_type={ftype} mismatch')

    def test_png_color_types_0_2_3_4_6_and_trns(self) -> None:
        # Color type 0 (grayscale 8-bit with tRNS key=0)
        g8 = _build_custom_png(2, 1, 8, 0, b'\x00\x00\x80', trns=b'\x00\x00')
        img0 = harness.parse_png_rgba(g8)
        self.assertEqual(img0.data, b'\x00\x00\x00\x00\x80\x80\x80\xff')

        # Color type 0 (grayscale 16-bit)
        g16 = _build_custom_png(1, 1, 16, 0, b'\x00\xab\xcd')
        self.assertEqual(harness.parse_png_rgba(g16).data, b'\xab\xab\xab\xff')

        # Color type 2 (RGB 8-bit with tRNS key=(1, 2, 3))
        rgb = _build_custom_png(
            2,
            1,
            8,
            2,
            b'\x00\x01\x02\x03\x0a\x14\x1e',
            trns=struct.pack('>HHH', 1, 2, 3),
        )
        img2 = harness.parse_png_rgba(rgb)
        self.assertEqual(img2.data, b'\x01\x02\x03\x00\x0a\x14\x1e\xff')

        # Color type 3 (Indexed PLTE + tRNS, 2-bit packed)
        plte = bytes((255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30))
        trns = bytes((255, 128, 0, 255))
        packed = bytes(((0 << 6) | (1 << 4) | (2 << 2) | 3,))
        idx_png = _build_custom_png(4, 1, 2, 3, b'\x00' + packed, plte=plte, trns=trns)
        img3 = harness.parse_png_rgba(idx_png)
        self.assertEqual(
            img3.data,
            bytes((255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 0, 10, 20, 30, 255)),
        )

        # Color type 4 (Grayscale + Alpha 8-bit)
        ga = _build_custom_png(2, 1, 8, 4, b'\x00\x20\x40\xf0\x80')
        self.assertEqual(
            harness.parse_png_rgba(ga).data,
            b'\x20\x20\x20\x40\xf0\xf0\xf0\x80',
        )

        # Corrupted CRC rejected
        bad_crc = bytearray(g8)
        bad_crc[-1] ^= 0xFF
        with self.assertRaises(ValueError):
            harness.parse_png_rgba(bytes(bad_crc))

    def test_ppm_p6_and_p3_roundtrip(self) -> None:
        p6 = b'P6\n# comment\n2 1\n255\n\x10\x20\x30\x40\x50\x60'
        img6 = harness.load_image_rgba(p6)
        self.assertEqual((img6.width, img6.height), (2, 1))
        self.assertEqual(img6.data, b'\x10\x20\x30\xff\x40\x50\x60\xff')

        p3 = b'P3\n2 1\n# maxval\n100\n0 50 100 # px1\n100 0 50\n'
        img3 = harness.load_image_rgba(p3)
        self.assertEqual(img3.data, bytes((0, 128, 255, 255, 255, 0, 128, 255)))

    def test_region_compare_variance_and_shadow_halo(self) -> None:
        w, h = 120, 120
        # White background (245) with centered card (30,30,60,60) at luma ~60
        buf = bytearray([245, 245, 245, 255] * (w * h))

        def paint_rect(x0: int, y0: int, rw: int, rh: int, val: int) -> None:
            for py in range(y0, y0 + rh):
                for px in range(x0, x0 + rw):
                    off = (py * w + px) * 4
                    buf[off : off + 4] = bytes((val, val, val, 255))

        # Symmetric halo (190) around card, then dark card inside
        paint_rect(18, 18, 84, 84, 190)
        paint_rect(30, 30, 60, 60, 60)
        sym_img = harness.ImageRGBA(w, h, bytes(buf))
        halo = harness.check_shadow_halo(sym_img, (30, 30, 60, 60), band_px=12, margin_px=10)
        self.assertTrue(halo['has_halo'])
        self.assertGreater(halo['darkening_delta'], 20.0)
        self.assertLess(halo['lr_asymmetry'], 1.0)
        self.assertLess(halo['tb_asymmetry'], 1.0)

        # Asymmetric shifted shadow (heavy only on bottom+right, none on top+left)
        asym_buf = bytearray([245, 245, 245, 255] * (w * h))
        for py in range(30, 102):
            for px in range(30, 102):
                off = (py * w + px) * 4
                asym_buf[off : off + 4] = b'\x82\x82\x82\xff'
        for py in range(30, 90):
            for px in range(30, 90):
                off = (py * w + px) * 4
                asym_buf[off : off + 4] = b'\x3c\x3c\x3c\xff'
        asym_img = harness.ImageRGBA(w, h, bytes(asym_buf))
        asym = harness.check_shadow_halo(asym_img, (30, 30, 60, 60), band_px=12, margin_px=10)
        self.assertGreater(asym['lr_asymmetry'], 50.0)
        self.assertGreater(asym['tb_asymmetry'], 50.0)

        # Non-black & crop & compare & variance
        black = harness.ImageRGBA(10, 10, b'\x00\x00\x00\xff' * 100)
        self.assertFalse(harness.is_region_non_black(black))
        self.assertEqual(harness.image_variance(black), 0.0)
        self.assertTrue(harness.is_region_non_black(sym_img, (30, 30, 10, 10)))
        diff_same = harness.compare_images(sym_img, sym_img)
        self.assertEqual(diff_same['mae'], 0.0)
        self.assertEqual(diff_same['changed_ratio'], 0.0)
        diff_other = harness.compare_images(sym_img, asym_img)
        self.assertGreater(diff_other['changed_ratio'], 0.1)


class TelemetryParsersSelfTest(unittest.TestCase):
    def test_frame_stats_and_trace_parsers(self) -> None:
        stats_rows = (
            '0 0 1.25 14.5 15.75 1 15.750000\n'
            '1 1 0.80 15.2 16.00 1 31.750000\n'
            '2 2 0.30 0.10 0.40 0 32.150000\n'
        )
        stderr = (
            'SHIRAZ_FRAME_TIMING dispatch_ms=2 traversal_ms=5\n'
            'SHIRAZ_NAVIGATION_FRAME compose_present_ms=11\n'
            'SHIRAZ_DRAW_TIMING draw_ms=4 setup_ms=1 layout_ms=1 '
            'predraw_ms=0 post_ms=1 snapshot_ms=0\n'
            'SHIRAZ_NAVIGATION back=false disabled=false scale=1.0 custom=[100, 200]\n'
            'SHIRAZ_IME_VIEWPORT 1080x1420\n'
            'SHIRAZ_FRAME_CAPTURE 1080x2248 uptime=12345\n'
            'SHIRAZ_MESSAGE_TIMING main=true duration_ms=3 late_ms=0 '
            'handler=android.os.Handler callback=none\n'
            'SHIRAZ_LIFECYCLE phase=onResume elapsed_us=840\n'
            'SHIRAZ_TEXTURE_UPLOAD uploads=12 unchanged=3\n'
            'SHIRAZ_WINDOW_PRESENT presents=10 unchanged=2\n'
            'SHIRAZ_FRAME_STATS frames=3 presented=2 present_fps=62.5 '
            'tick_p50_ms=0.8 tick_p95_ms=1.25 frame_p50_ms=15.75 frame_p95_ms=16.0 '
            'present_interval_p50_ms=16.0 present_interval_p95_ms=16.0\n'
        )
        parsed = harness.parse_frame_stats(file_source=stats_rows, stderr_text=stderr)
        self.assertEqual(len(parsed['samples']), 3)
        self.assertTrue(parsed['samples'][0]['presented'])
        self.assertFalse(parsed['samples'][2]['presented'])
        self.assertEqual(parsed['summary']['frames'], 3)
        self.assertEqual(parsed['summary']['presented'], 2)
        self.assertAlmostEqual(parsed['summary']['present_fps'], 62.5)

        traces = harness.parse_trace_frames(stderr)
        self.assertEqual(traces['SHIRAZ_FRAME_TIMING'][0]['traversal_ms'], 5)
        self.assertEqual(traces['SHIRAZ_NAVIGATION_FRAME'][0]['compose_present_ms'], 11)
        self.assertEqual(traces['SHIRAZ_DRAW_TIMING'][0]['draw_ms'], 4)
        self.assertFalse(traces['SHIRAZ_NAVIGATION'][0]['back'])
        self.assertEqual(traces['SHIRAZ_NAVIGATION'][0]['custom'], '[100, 200]')
        self.assertEqual(traces['SHIRAZ_IME_VIEWPORT'][0]['width'], 1080)
        self.assertEqual(traces['SHIRAZ_IME_VIEWPORT'][0]['height'], 1420)
        self.assertEqual(traces['SHIRAZ_FRAME_CAPTURE'][0]['uptime'], 12345)
        self.assertTrue(traces['SHIRAZ_MESSAGE_TIMING'][0]['main'])
        self.assertEqual(traces['SHIRAZ_LIFECYCLE'][0]['elapsed_us'], 840)
        self.assertEqual(traces['SHIRAZ_TEXTURE_UPLOAD'][0]['uploads'], 12)
        self.assertEqual(traces['SHIRAZ_WINDOW_PRESENT'][0]['presents'], 10)

    def test_parse_trace_frames_prefixed_lines_and_boundary_safety(self) -> None:
        log_text = (
            'I/Shiraz: SHIRAZ_FRAME_TIMING dispatch_ms=2 traversal_ms=5\n'
            '[2026-11-28T12:00:00Z] SHIRAZ_IME_VIEWPORT 1080x1420\n'
            'FOO_SHIRAZ_FRAME_TIMING dispatch_ms=99 traversal_ms=99\n'
            'SHIRAZ_FRAME_TIMING_EXTRA dispatch_ms=88 traversal_ms=88\n'
            'I/Shiraz: SHIRAZ_LIFECYCLE phase=onCreate elapsed_us=512\n'
        )
        traces = harness.parse_trace_frames(log_text)
        self.assertEqual(len(traces['SHIRAZ_FRAME_TIMING']), 1)
        self.assertEqual(traces['SHIRAZ_FRAME_TIMING'][0]['dispatch_ms'], 2)
        self.assertEqual(traces['SHIRAZ_FRAME_TIMING'][0]['traversal_ms'], 5)
        self.assertEqual(len(traces['SHIRAZ_IME_VIEWPORT']), 1)
        self.assertEqual(traces['SHIRAZ_IME_VIEWPORT'][0]['width'], 1080)
        self.assertEqual(traces['SHIRAZ_IME_VIEWPORT'][0]['height'], 1420)
        self.assertEqual(len(traces['SHIRAZ_LIFECYCLE']), 1)
        self.assertEqual(traces['SHIRAZ_LIFECYCLE'][0]['phase'], 'onCreate')


class DeviceProbeSelfTest(unittest.TestCase):
    def test_phone_debug_client_mock_subprocess_lifecycle(self) -> None:
        with harness.TempWorkspace(prefix='shiraz-mock-agent-') as ws:
            marker = ws.root / 'eof.marker'
            cmd = [sys.executable, '-u', '-c', _MOCK_AGENT_SCRIPT, str(marker)]
            with device_probe.PhoneDebugClient(command=cmd, timeout=10.0) as client:
                st = device_probe.preflight_unlocked_screen(client, wake=True)
                self.assertFalse(st['screen_locked'])
                self.assertEqual(st['wayland'], 'wayland-1')

                width, height, png_bytes = client.screenshot(ws.root / 'shot.png')
                self.assertEqual((width, height), (2, 2))
                img = harness.parse_png_rgba(png_bytes)
                self.assertEqual((img.width, img.height), (2, 2))
                self.assertTrue((ws.root / 'shot.png').is_file())

                kb = client.keyboard(True)
                self.assertTrue(kb['keyboard_visible'])
                mouse_res = client.mouse(dx=12, dy=-4, click='left')
                self.assertTrue(mouse_res['injected'])
                tap_res = client.tap(0.5, 0.5)
                self.assertEqual(tap_res['frames'], 2)
                swipe_res = client.swipe(0.2, 0.7, 0.8, 0.3, steps=4)
                self.assertEqual(swipe_res['frames'], 5)

                with self.assertRaises(device_probe.PhoneDebugError):
                    client.request({'action': 'nonexistent'})
                # Persistent stream stays healthy after ok:false
                self.assertEqual(client.status()['wayland'], 'wayland-1')

            self.assertEqual(marker.read_text(encoding='utf-8').strip(), 'CLEANUP_ON_EOF')

    def test_preflight_locked_and_missing_wayland(self) -> None:
        class FakeClient(device_probe.PhoneDebugClient):
            def __init__(self, reply: Dict[str, Any]) -> None:
                super().__init__(command=['true'])
                self._reply = reply

            def status(self) -> Dict[str, Any]:
                return dict(self._reply)

            def wake(self) -> Dict[str, Any]:
                return {'awake': True}

        with self.assertRaises(device_probe.DeviceLockedError):
            device_probe.preflight_unlocked_screen(
                FakeClient({'screen_locked': True, 'wayland': 'wayland-1'})
            )
        with self.assertRaises(device_probe.PhoneDebugError):
            device_probe.preflight_unlocked_screen(
                FakeClient({'screen_locked': False, 'wayland': None})
            )

    def test_pipewire_dbus_vmrss_ctl_and_session_log_parsers(self) -> None:
        empty_dump = [
            {
                'id': 38,
                'type': 'PipeWire:Interface:Node',
                'info': {
                    'state': 'suspended',
                    'props': {'media.class': 'Audio/Sink', 'node.name': 'spectre_bottom_speaker'},
                },
            }
        ]
        self.assertFalse(device_probe.has_audio_source(empty_dump))
        self.assertEqual(device_probe.active_input_streams(empty_dump), [])

        active_dump = empty_dump + [
            {
                'id': 41,
                'type': 'PipeWire:Interface:Node',
                'info': {
                    'state': 'running',
                    'props': {
                        'media.class': 'Audio/Source',
                        'node.name': 'alsa_input.platform-sound.HiFi__Mic__source',
                    },
                },
            },
            {
                'id': 99,
                'type': 'PipeWire:Interface:Node',
                'info': {
                    'state': 'running',
                    'props': {
                        'media.class': 'Stream/Input/Audio',
                        'application.name': 'shiraz',
                    },
                },
            },
        ]
        self.assertTrue(device_probe.has_audio_source(active_dump, node_name_substr='HiFi__Mic'))
        self.assertEqual(len(device_probe.active_input_streams(active_dump)), 1)

        self.assertTrue(device_probe.parse_gdbus_bool('(<true>,)\n'))
        self.assertFalse(device_probe.parse_gdbus_bool('(<false>,)'))
        with self.assertRaises(ValueError):
            device_probe.parse_gdbus_bool('invalid')

        vmrss_txt = 'Name:\tshiraz\nVmRSS:\t   16260 kB\n'
        self.assertEqual(device_probe.parse_proc_vmrss_kb(vmrss_txt), 16260)
        with self.assertRaises(ValueError):
            device_probe.parse_proc_vmrss_kb('Name:\tshiraz\n')

        captured: List[Dict[str, Any]] = []

        def fake_subproc_runner(argv: List[str], **kwargs: Any) -> subprocess.CompletedProcess[str]:
            captured.append({'argv': argv, 'kwargs': kwargs})
            return subprocess.CompletedProcess(argv, 0, stdout='ok\n', stderr='')

        res = device_probe.ssh_run('echo ok', runner=fake_subproc_runner)
        self.assertEqual(res.stdout.strip(), 'ok')
        self.assertEqual(captured[0]['kwargs']['stdin'], subprocess.DEVNULL)
        self.assertIn('BatchMode=yes', captured[0]['argv'])
        self.assertIn('IdentitiesOnly=yes', captured[0]['argv'])

        ssh_calls: List[str] = []

        def fake_ssh_run(remote_cmd: str, **kwargs: Any) -> subprocess.CompletedProcess[str]:
            ssh_calls.append(remote_cmd)
            if 'shiraz-ctl' in remote_cmd:
                payload = json.dumps({'ok': True, 'status': {'state': 'ready'}})
                return subprocess.CompletedProcess([remote_cmd], 0, stdout=payload, stderr='')
            if 'ls -1td' in remote_cmd:
                return subprocess.CompletedProcess(
                    [remote_cmd],
                    0,
                    stdout='/s/sess/chat.delta-123\n/r/stdout.log\n/r/stderr.log\n',
                    stderr='',
                )
            return subprocess.CompletedProcess([remote_cmd], 0, stdout='', stderr='')

        st = device_probe.daemon_status(ssh_runner=fake_ssh_run)
        self.assertEqual(st['state'], 'ready')
        self.assertIn('.local/bin/shiraz-ctl', ssh_calls[0])
        self.assertIn('XDG_RUNTIME_DIR=', ssh_calls[0])

        logs = device_probe.find_latest_session_logs('chat.delta', ssh_runner=fake_ssh_run)
        self.assertIsNotNone(logs)
        assert logs is not None
        self.assertEqual(logs['stdout_log'], '/r/stdout.log')

        def failing_ctl(remote_cmd: str, **kwargs: Any) -> subprocess.CompletedProcess[str]:
            return subprocess.CompletedProcess(
                [remote_cmd], 1, stdout=json.dumps({'ok': False, 'error': 'daemon down'}), stderr=''
            )

        with self.assertRaises(device_probe.ShirazCtlError):
            device_probe.shiraz_ctl(['status'], ssh_runner=failing_ctl)

        # Custom runtime_dir and empty fallback in shiraz_ctl
        ctl_cmds: List[str] = []

        def capture_ctl(remote_cmd: str, **kwargs: Any) -> subprocess.CompletedProcess[str]:
            ctl_cmds.append(remote_cmd)
            return subprocess.CompletedProcess(
                [remote_cmd], 0, stdout=json.dumps({'ok': True}), stderr=''
            )

        custom_cfg = device_probe.DeviceConfig(
            host='h', ssh_key=Path('/tmp/k'), runtime_dir='/run/user/2000'
        )
        device_probe.shiraz_ctl(['status'], cfg=custom_cfg, ssh_runner=capture_ctl)
        self.assertIn('XDG_RUNTIME_DIR=/run/user/2000', ctl_cmds[0])

        empty_rt_cfg = device_probe.DeviceConfig(host='h', ssh_key=Path('/tmp/k'), runtime_dir='')
        device_probe.shiraz_ctl(['status'], cfg=empty_rt_cfg, ssh_runner=capture_ctl)
        self.assertIn('XDG_RUNTIME_DIR="/run/user/$(id -u)"', ctl_cmds[1])

        # find_latest_session_logs default search roots vs explicit base_dir
        self.assertTrue(any('.local/share/shiraz/host-sessions' in c for c in ssh_calls))
        self.assertTrue(any('shiraz/build/host-sessions' in c for c in ssh_calls))

        explicit_calls: List[str] = []

        def capture_explicit_logs(
            remote_cmd: str, **kwargs: Any
        ) -> subprocess.CompletedProcess[str]:
            explicit_calls.append(remote_cmd)
            return subprocess.CompletedProcess([remote_cmd], 0, stdout='', stderr='')

        self.assertIsNone(
            device_probe.find_latest_session_logs(
                'chat.delta', base_dir='/custom/sessions', ssh_runner=capture_explicit_logs
            )
        )
        self.assertIn('/custom/sessions/*/chat.delta-*', explicit_calls[0])
        self.assertNotIn('host-sessions', explicit_calls[0])

    def test_phone_debug_client_partial_line_timeout_and_coalesced_reads(self) -> None:
        # 1. Partial JSON line without trailing '\n' must time out within deadline (never hang)
        partial_script = "import os, sys\nos.write(1, b'{\"ok\":true')\nsys.stdin.read()\n"
        t0 = time.monotonic()
        with device_probe.PhoneDebugClient(
            command=[sys.executable, '-u', '-c', partial_script],
            timeout=0.2,
        ) as client:
            with self.assertRaises(device_probe.PhoneDebugError) as ctx:
                client.request({'action': 'status'})
        elapsed = time.monotonic() - t0
        self.assertLessEqual(elapsed, 0.8)
        self.assertIn('Timed out', str(ctx.exception))

        # 2. Two JSON lines coalesced in a single os.write must both succeed cleanly
        coalesced_script = (
            "import os, sys\n"
            "os.write(1, b'{\"ok\":true,\"result\":{\"n\":1}}\\n"
            "{\"ok\":true,\"result\":{\"n\":2}}\\n')\n"
            "sys.stdin.read()\n"
        )
        with device_probe.PhoneDebugClient(
            command=[sys.executable, '-u', '-c', coalesced_script],
            timeout=0.5,
        ) as client:
            r1 = client.request({'action': 'one'})
            r2 = client.request({'action': 'two'})
            self.assertEqual(r1['n'], 1)
            self.assertEqual(r2['n'], 2)

        # 3. Malformed base64 in screenshot reply raises PhoneDebugError
        bad_b64_script = (
            "import json, sys\n"
            "sys.stdin.readline()\n"
            "print(json.dumps({'ok': True, 'result': "
            "{'width': 1, 'height': 1, 'png_base64': '!!!not-b64!!!'}}), flush=True)\n"
        )
        with device_probe.PhoneDebugClient(
            command=[sys.executable, '-u', '-c', bad_b64_script],
            timeout=1.0,
        ) as client:
            with self.assertRaises(device_probe.PhoneDebugError):
                client.screenshot()


class TargetGatingAndRunnerSelfTest(unittest.TestCase):
    def test_decorators_and_target_gating(self) -> None:
        @harness.tier(3)
        @harness.feature('F1', 'F2')
        @harness.target('device')
        class SampleDeviceCase(unittest.TestCase):
            def test_gated(self) -> None:
                pass

            @harness.target('host')
            def test_host_override(self) -> None:
                pass

        gated = SampleDeviceCase('test_gated')
        override = SampleDeviceCase('test_host_override')
        self.assertEqual(harness.get_test_metadata(gated), (3, ('F1', 'F2'), 'device'))
        self.assertEqual(harness.get_test_metadata(override), (3, ('F1', 'F2'), 'host'))

        saved_target = os.environ.get('SHIRAZ_E2E_TARGET')
        saved_live = os.environ.get('SHIRAZ_LIVE_POCO')
        try:
            os.environ.pop('SHIRAZ_E2E_TARGET', None)
            os.environ.pop('SHIRAZ_LIVE_POCO', None)
            self.assertFalse(device_probe.device_target_enabled())
            res_host = unittest.TextTestRunner(stream=io.StringIO(), verbosity=0).run(
                unittest.TestSuite([SampleDeviceCase('test_gated')])
            )
            self.assertEqual(len(res_host.skipped), 1)

            os.environ['SHIRAZ_LIVE_POCO'] = '1'
            self.assertTrue(device_probe.device_target_enabled())
            res_live = unittest.TextTestRunner(stream=io.StringIO(), verbosity=0).run(
                unittest.TestSuite([SampleDeviceCase('test_gated')])
            )
            self.assertEqual(len(res_live.skipped), 0)
            self.assertTrue(res_live.wasSuccessful())

            # Explicit host overrides SHIRAZ_LIVE_POCO=1
            os.environ['SHIRAZ_E2E_TARGET'] = 'host'
            self.assertFalse(device_probe.device_target_enabled())
        finally:
            if saved_target is None:
                os.environ.pop('SHIRAZ_E2E_TARGET', None)
            else:
                os.environ['SHIRAZ_E2E_TARGET'] = saved_target
            if saved_live is None:
                os.environ.pop('SHIRAZ_LIVE_POCO', None)
            else:
                os.environ['SHIRAZ_LIVE_POCO'] = saved_live

    def test_target_device_gates_setup_class(self) -> None:
        setup_cls_calls: List[str] = []

        @harness.tier(1)
        @harness.feature('F1')
        @harness.target('device')
        class ClassSetupDeviceCase(unittest.TestCase):
            @classmethod
            def setUpClass(cls) -> None:
                setup_cls_calls.append('ran')

            def test_skipped(self) -> None:
                setup_cls_calls.append('test')

        saved_target = os.environ.get('SHIRAZ_E2E_TARGET')
        saved_live = os.environ.get('SHIRAZ_LIVE_POCO')
        try:
            os.environ['SHIRAZ_E2E_TARGET'] = 'host'
            os.environ.pop('SHIRAZ_LIVE_POCO', None)
            res = unittest.TextTestRunner(stream=io.StringIO(), verbosity=0).run(
                unittest.TestSuite([ClassSetupDeviceCase('test_skipped')])
            )
            self.assertEqual(len(res.skipped), 1)
            self.assertEqual(setup_cls_calls, [])

            os.environ['SHIRAZ_E2E_TARGET'] = 'device'
            res_dev = unittest.TextTestRunner(stream=io.StringIO(), verbosity=0).run(
                unittest.TestSuite([ClassSetupDeviceCase('test_skipped')])
            )
            self.assertTrue(res_dev.wasSuccessful())
            self.assertEqual(setup_cls_calls, ['ran', 'test'])
        finally:
            if saved_target is None:
                os.environ.pop('SHIRAZ_E2E_TARGET', None)
            else:
                os.environ['SHIRAZ_E2E_TARGET'] = saved_target
            if saved_live is None:
                os.environ.pop('SHIRAZ_LIVE_POCO', None)
            else:
                os.environ['SHIRAZ_LIVE_POCO'] = saved_live

    def test_runner_type_hints_and_import_error_surfacing(self) -> None:
        typing.get_type_hints(runner.check_thresholds)
        typing.get_type_hints(runner._write_json_report)
        typing.get_type_hints(runner.discover_tests)
        typing.get_type_hints(harness.parse_trace_frames)
        typing.get_type_hints(device_probe.shiraz_ctl)

        with harness.TempWorkspace(prefix='shiraz-import-err-') as ws:
            broken_dir = ws.root / 'broken_suite'
            broken_dir.mkdir()
            (broken_dir / 'test_tier1_broken.py').write_text(
                '# SPDX-License-Identifier: GPL-3.0-only\nimport nonexistent_shiraz_module_xyz\n',
                encoding='utf-8',
            )
            try:
                with self.assertRaises(ImportError) as ctx:
                    runner.discover_tests(broken_dir)
                self.assertIn('nonexistent_shiraz_module_xyz', str(ctx.exception))
            finally:
                sys.modules.pop('test_tier1_broken', None)

    def test_runner_cli_dry_run_thresholds_and_hygiene(self) -> None:
        with harness.TempWorkspace(prefix='shiraz-runner-cli-') as ws:
            report_path = ws.root / 'dryrun.json'
            dry = subprocess.run(
                [
                    sys.executable,
                    '-B',
                    str(ACCEPT_DIR / 'runner.py'),
                    '--dry-run',
                    '--json-report',
                    str(report_path),
                ],
                cwd=str(harness.SHIRAZ_ROOT),
                env={**os.environ, 'PYTHONDONTWRITEBYTECODE': '1'},
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=30.0,
            )
            self.assertEqual(dry.returncode, 0, dry.stderr)
            report = json.loads(report_path.read_text(encoding='utf-8'))
            self.assertTrue(report['hygiene_clean'])
            self.assertEqual(report['mode'], 'dry-run')

            strict_report_path = ws.root / 'strict_dryrun.json'
            strict = subprocess.run(
                [
                    sys.executable,
                    '-B',
                    str(ACCEPT_DIR / 'runner.py'),
                    '--dry-run',
                    '--check-thresholds',
                    '--json-report',
                    str(strict_report_path),
                ],
                cwd=str(harness.SHIRAZ_ROOT),
                env={**os.environ, 'PYTHONDONTWRITEBYTECODE': '1'},
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=30.0,
            )
            self.assertEqual(strict.returncode, 0, strict.stderr)
            self.assertIn('DRY-RUN OK:', strict.stdout)
            strict_report = json.loads(strict_report_path.read_text(encoding='utf-8'))
            self.assertTrue(strict_report['hygiene_clean'])
            self.assertGreaterEqual(strict_report['selected_count'], runner.MIN_TOTAL_TESTS)
            self.assertEqual(strict_report['features_covered_count'], 16)
            self.assertGreaterEqual(strict_report['tier_counts']['3'], runner.MIN_TIER3_TOTAL)
            self.assertGreaterEqual(strict_report['tier_counts']['4'], runner.MIN_TIER4_TOTAL)

            saved_target = os.environ.get('SHIRAZ_E2E_TARGET')
            try:
                out_buf = io.StringIO()
                with contextlib.redirect_stdout(out_buf):
                    rc_populated = runner.main(['--dry-run', '--check-thresholds'])
                self.assertEqual(rc_populated, 0)
                self.assertIn('DRY-RUN OK:', out_buf.getvalue())
                self.assertIn('features_covered=16/16', out_buf.getvalue())

                # Empty suite discovery and threshold failure checks
                empty_dir = ws.root / 'empty_suite'
                empty_dir.mkdir()
                empty_suite, empty_tc, empty_ftc, empty_untagged = runner.discover_tests(empty_dir)
                self.assertEqual(empty_suite.countTestCases(), 0)
                self.assertEqual(empty_tc, {})
                self.assertEqual(empty_ftc, {})
                self.assertEqual(empty_untagged, [])
                empty_errs = runner.check_thresholds(empty_tc, empty_ftc, strict=True)
                self.assertGreaterEqual(len(empty_errs), 35)
                self.assertTrue(any('Total test count 0' in err for err in empty_errs))

                err_buf = io.StringIO()
                with mock.patch.object(runner, 'ACCEPT_DIR', empty_dir):
                    with contextlib.redirect_stderr(err_buf):
                        rc_empty_thresh = runner.main(['--dry-run', '--check-thresholds'])
                        rc_empty_run = runner.main([])
                self.assertEqual(rc_empty_thresh, 2)
                self.assertIn('THRESHOLD ERROR:', err_buf.getvalue())
                self.assertEqual(rc_empty_run, 2)
                self.assertIn('No acceptance tests selected', err_buf.getvalue())
            finally:
                if saved_target is None:
                    os.environ.pop('SHIRAZ_E2E_TARGET', None)
                else:
                    os.environ['SHIRAZ_E2E_TARGET'] = saved_target

            # Threshold math: valid >=184 vs incomplete
            full_ft: Dict[str, Dict[int, int]] = {f'F{i}': {1: 5, 2: 5} for i in range(1, 17)}
            full_tc = {1: 80, 2: 80, 3: 16, 4: 8}
            self.assertEqual(runner.check_thresholds(full_tc, full_ft, strict=True), [])
            bad_tc = {1: 80, 2: 80, 3: 15, 4: 8}
            self.assertTrue(runner.check_thresholds(bad_tc, full_ft, strict=True))
            bad_ft = {f'F{i}': {1: 5, 2: 5} for i in range(1, 17)}
            bad_ft['F16'] = {1: 4, 2: 5}
            bad_ft_errs = runner.check_thresholds(full_tc, bad_ft, strict=True)
            self.assertTrue(any('Feature F16 Tier 1 count 4 < 5' in err for err in bad_ft_errs))

            # Hygiene & discovery checks in temporary directory
            suite_dir = ws.root / 'suite'
            suite_dir.mkdir()
            (suite_dir / 'test_tier1_ok.py').write_text(
                '# SPDX-License-Identifier: GPL-3.0-only\n'
                'import sys\n'
                'import unittest\n'
                'import harness\n\n'
                '@harness.tier(3)\n'
                '@harness.feature("F1", "F2")\n'
                '@harness.target("host")\n'
                'class PairCase(unittest.TestCase):\n'
                '    def test_pair(self):\n'
                '        pass\n\n'
                'class UntaggedCase(unittest.TestCase):\n'
                '    def test_untagged(self):\n'
                '        pass\n',
                encoding='utf-8',
            )
            self.assertEqual(runner.check_acceptance_hygiene(suite_dir), [])
            sel, tc, ftc, untagged = runner.discover_tests(
                suite_dir, tier_filter=3, feature_filter=('F2',)
            )
            self.assertEqual(sel.countTestCases(), 1)
            self.assertEqual(tc[3], 1)
            self.assertEqual(ftc['F1'][3], 1)
            self.assertEqual(ftc['F2'][3], 1)
            self.assertEqual(len(untagged), 1)
            sys.modules.pop('test_tier1_ok', None)

            (suite_dir / '__init__.py').write_text(
                '# SPDX-License-Identifier: GPL-3.0-only\n', encoding='utf-8'
            )
            violations = runner.check_acceptance_hygiene(suite_dir)
            self.assertTrue(any('__init__.py' in reason for _, reason in violations))

    def test_ffprobe_ffmpeg_sine_vs_silence_and_reexports(self) -> None:
        with harness.TempWorkspace(prefix='shiraz-audio-') as ws:
            sample_rate = 48000
            n_frames = 24000
            sine_path = ws.root / 'sine.wav'
            silent_path = ws.root / 'silent.wav'

            with wave.open(str(sine_path), 'wb') as wf:
                wf.setnchannels(1)
                wf.setsampwidth(2)
                wf.setframerate(sample_rate)
                frames = bytearray()
                for i in range(n_frames):
                    val = int(16000 * math.sin(2.0 * math.pi * 440.0 * i / sample_rate))
                    frames.extend(struct.pack('<h', val))
                wf.writeframes(bytes(frames))

            with wave.open(str(silent_path), 'wb') as wf:
                wf.setnchannels(1)
                wf.setsampwidth(2)
                wf.setframerate(sample_rate)
                wf.writeframes(b'\x00\x00' * n_frames)

            sine_info = harness.inspect_audio_file(sine_path)
            self.assertEqual(sine_info.codec, 'pcm_s16le')
            self.assertEqual(sine_info.sample_rate, 48000)
            self.assertEqual(sine_info.channels, 1)
            self.assertAlmostEqual(sine_info.duration_sec, 0.5, places=2)
            self.assertTrue(sine_info.is_non_silent)

            silent_info = harness.inspect_audio_file(silent_path)
            self.assertFalse(silent_info.is_non_silent)

            # Verify read-only re-exports and rust_binaries_available
            apk = harness.build_apk(ws.root / 'reexport.apk')
            self.assertTrue(apk.is_file())
            png = harness.build_png(2, 2)
            self.assertTrue(png.startswith(b'\x89PNG\r\n\x1a\n'))
            self.assertIsInstance(harness.rust_binaries_available(), bool)
            if harness.rust_binaries_available():
                cli_res = harness.run_cli(['--help'], env=ws.env())
                self.assertEqual(cli_res.mode, 'rust')
                self.assertEqual(cli_res.returncode, 0)
            with self.assertRaises(ValueError):
                harness.crop_rgba(harness.parse_png_rgba(png), 1, 1, 5, 5)


if __name__ == '__main__':
    unittest.main()
