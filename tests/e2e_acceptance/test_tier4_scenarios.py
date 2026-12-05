# SPDX-License-Identifier: GPL-3.0-only
"""Tier 4 E2E acceptance tests: 10 real-world application scenarios (TEST_INFRA.md 1-8)."""

from __future__ import annotations

import base64
import hashlib
import json
import math
import os
from pathlib import Path
import shlex
import socket
import struct
import subprocess
import sys
import time
from typing import Any, Dict, List, Mapping, Sequence, Tuple
import unittest

sys.dont_write_bytecode = True

_ACCEPT_DIR = Path(__file__).resolve().parent
if str(_ACCEPT_DIR) not in sys.path:
    sys.path.insert(0, str(_ACCEPT_DIR))

import device_probe  # noqa: E402
import harness  # noqa: E402

_SCHEME_V31 = 0x1B93AD61
_ALG_ECDSA_SHA256 = 0x0201


def _lp(data: bytes) -> bytes:
    return struct.pack('<I', len(data)) + data


def _build_elf_stub(*, bits: int = 64, machine: int = 183) -> bytes:
    blob = bytearray(64)
    blob[:7] = b'\x7fELF' + bytes([2 if bits == 64 else 1, 1, 1])
    struct.pack_into('<HHI', blob, 16, 3, machine, 1)
    struct.pack_into('<H', blob, 52 if bits == 64 else 40, 64 if bits == 64 else 52)
    return bytes(blob)


def _chunked_sha256(prefix: bytes, cd: bytes, eocd_patched: bytes) -> bytes:
    digests: List[bytes] = []
    for sec in (prefix, cd, eocd_patched):
        if not sec:
            h = hashlib.sha256()
            h.update(b'\xa5\x00\x00\x00\x00')
            digests.append(h.digest())
            continue
        for off in range(0, len(sec), 1024 * 1024):
            ch = sec[off : off + 1024 * 1024]
            h = hashlib.sha256()
            h.update(b'\xa5')
            h.update(struct.pack('<I', len(ch)))
            h.update(ch)
            digests.append(h.digest())
    top = hashlib.sha256()
    top.update(b'\x5a')
    top.update(struct.pack('<I', len(digests)))
    for d in digests:
        top.update(d)
    return top.digest()


def _sign_ecdsa_v31(raw_apk: Path, dest_apk: Path, work_dir: Path) -> Path:
    key = work_dir / 'ec.key'
    pem = work_dir / 'ec.pem'
    crt = work_dir / 'ec.der'
    subprocess.run(
        [
            'openssl',
            'genpkey',
            '-algorithm',
            'EC',
            '-pkeyopt',
            'ec_paramgen_curve:prime256v1',
            '-out',
            str(key),
        ],
        check=True,
        capture_output=True,
    )
    subprocess.run(
        [
            'openssl',
            'req',
            '-new',
            '-x509',
            '-key',
            str(key),
            '-out',
            str(pem),
            '-days',
            '365',
            '-subj',
            '/CN=FenixScenarioSigner',
        ],
        check=True,
        capture_output=True,
    )
    subprocess.run(
        ['openssl', 'x509', '-in', str(pem), '-outform', 'DER', '-out', str(crt)],
        check=True,
        capture_output=True,
    )
    pub_pem = subprocess.run(
        ['openssl', 'x509', '-in', str(pem), '-pubkey', '-noout'],
        check=True,
        capture_output=True,
    ).stdout
    spki = subprocess.run(
        ['openssl', 'pkey', '-pubin', '-outform', 'DER'],
        input=pub_pem,
        check=True,
        capture_output=True,
    ).stdout
    cert_der = crt.read_bytes()

    raw = raw_apk.read_bytes()
    eocd_pos = raw.rfind(b'PK\x05\x06')
    cd_off = struct.unpack_from('<I', raw, eocd_pos + 16)[0]
    prefix, cd = raw[:cd_off], raw[cd_off:eocd_pos]
    eocd_orig = bytearray(raw[eocd_pos:])
    struct.pack_into('<I', eocd_orig, 16, cd_off)
    digest = _chunked_sha256(prefix, cd, bytes(eocd_orig))

    sdk_min, sdk_max = 33, 0x7FFFFFFF
    signed_data = (
        _lp(_lp(struct.pack('<I', _ALG_ECDSA_SHA256) + _lp(digest)))
        + _lp(_lp(cert_der))
        + struct.pack('<II', sdk_min, sdk_max)
        + _lp(b'')
    )
    sig = subprocess.run(
        ['openssl', 'dgst', '-sha256', '-sign', str(key)],
        input=signed_data,
        check=True,
        capture_output=True,
    ).stdout
    signer = (
        _lp(signed_data)
        + struct.pack('<II', sdk_min, sdk_max)
        + _lp(_lp(struct.pack('<I', _ALG_ECDSA_SHA256) + _lp(sig)))
        + _lp(spki)
    )
    val = _lp(_lp(signer))
    pair = struct.pack('<QI', 4 + len(val), _SCHEME_V31) + val
    block_size = len(pair) + 24
    block = (
        struct.pack('<Q', block_size) + pair + struct.pack('<Q', block_size) + b'APK Sig Block 42'
    )
    new_eocd = bytearray(raw[eocd_pos:])
    struct.pack_into('<I', new_eocd, 16, cd_off + len(block))
    dest_apk.write_bytes(prefix + block + cd + bytes(new_eocd))
    return dest_apk


class _GuestResourceClient:
    def __init__(self, sock_path: Path, package: str, pid: int) -> None:
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(10.0)
        self.sock.connect(str(sock_path))
        self.f = self.sock.makefile('rwb', buffering=0)
        self.ack = self.send_recv({'cmd': 'resource_attach', 'package': package, 'pid': pid})

    def send_recv(self, obj: Mapping[str, Any]) -> Dict[str, Any]:
        self.f.write((json.dumps(dict(obj), separators=(',', ':')) + '\n').encode('utf-8'))
        line = self.f.readline()
        if not line:
            raise EOFError('Daemon closed resource_attach stream')
        return json.loads(line.decode('utf-8'))

    def close(self) -> None:
        for obj in (self.f, self.sock):
            try:
                obj.close()
            except OSError:
                pass

    def __enter__(self) -> '_GuestResourceClient':
        return self

    def __exit__(self, *_: object) -> None:
        self.close()


def _create_sine_alsa_env(ws: harness.TempWorkspace) -> Dict[str, str]:
    pcm_path = ws.root / 'input.pcm'
    samples = bytearray()
    for i in range(44100):
        val = int(12000 * math.sin(i * 2.0 * math.pi * 440.0 / 44100.0))
        samples.extend(struct.pack('<h', val))
    pcm_path.write_bytes(bytes(samples))
    alsa_conf = ws.root / 'alsa.conf'
    alsa_conf.write_text(
        'pcm.null { type null }\n'
        'pcm.shiraz_test { type file slave.pcm "null" file "/dev/null" '
        f'infile "{pcm_path}" format "raw" }}\n',
        encoding='utf-8',
    )
    return ws.env(
        {
            'ALSA_CONFIG_PATH': str(alsa_conf),
            'SHIRAZ_CAPTURE_AUDIO_DEVICE': 'shiraz_test',
            'SHIRAZ_FORCE_ALSA_CAPTURE': '1',
        }
    )


def _popen_java_guest(
    ws: harness.TempWorkspace,
    class_name: str,
    java_src: str,
    *,
    env: Mapping[str, str],
    jvm_props: Sequence[str] = (),
) -> subprocess.Popen[str]:
    framework_classes = harness.SHIRAZ_ROOT / 'build' / 'framework' / 'classes'
    capture_so = harness.SHIRAZ_ROOT / 'build' / 'libshiraz-capture.so'
    if not framework_classes.is_dir() or not capture_so.is_file():
        raise unittest.SkipTest('build/framework/classes or libshiraz-capture.so not built')
    src_dir = ws.root / 'java_src'
    cls_dir = ws.root / 'java_classes'
    src_dir.mkdir(parents=True, exist_ok=True)
    cls_dir.mkdir(parents=True, exist_ok=True)
    src_path = src_dir / f'{class_name}.java'
    src_path.write_text(java_src, encoding='utf-8')
    subprocess.run(
        [
            'javac',
            '--release',
            '8',
            '-cp',
            str(framework_classes),
            '-d',
            str(cls_dir),
            str(src_path),
        ],
        check=True,
        capture_output=True,
        text=True,
        timeout=30.0,
    )
    run_env = dict(env)
    lib_dir = str(harness.SHIRAZ_ROOT / 'build')
    ld_prev = run_env.get('LD_LIBRARY_PATH', '')
    run_env['LD_LIBRARY_PATH'] = f'{lib_dir}:{ld_prev}'.rstrip(':')
    cmd = [
        'java',
        '-Xcheck:jni',
        f'-Djava.library.path={lib_dir}',
        *jvm_props,
        '-cp',
        f'{cls_dir}:{framework_classes}',
        class_name,
    ]
    return subprocess.Popen(
        cmd,
        env=run_env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )


def _resolve_device_enrolled_apk(test_case: unittest.TestCase, pkg: str) -> Tuple[str, str]:
    device_probe.shiraz_ctl(['stop', pkg], check=False)
    listed = device_probe.ssh_run('~/.local/bin/shiraz list-apps')
    apps = json.loads(listed.stdout)
    entry = next((a for a in apps if a.get('package') == pkg), None)
    test_case.assertIsNotNone(entry, f'{pkg} not enrolled in shiraz list-apps')
    assert entry is not None
    sha = str(entry.get('apk_sha256') or '').strip()
    test_case.assertTrue(sha, f'{pkg} entry missing apk_sha256: {entry}')
    reg_proc = device_probe.ssh_run(
        f'for d in ~/.local/share/shiraz/registry ~/shiraz/registry; do '
        f'if [ -f "$d/objects/{sha}.apk" ]; then echo "$d"; break; fi; done'
    )
    reg_dir = reg_proc.stdout.strip()
    test_case.assertTrue(reg_dir, f'Enrolled APK objects/{sha}.apk missing on Poco F1')
    return reg_dir, f'{reg_dir}/objects/{sha}.apk'


def _check_sw_bin_untouched(test_case: unittest.TestCase) -> None:
    proc = device_probe.ssh_run(
        'for s in /run/current-system/sw/bin/shiraz*; do '
        '[ -e "$s" ] && printf "%s -> %s\\n" "$s" "$(readlink -f "$s")"; done || true'
    )
    for raw_ln in proc.stdout.splitlines():
        ln = raw_ln.strip()
        if not ln or ' -> ' not in ln:
            continue
        _, target = ln.split(' -> ', 1)
        test_case.assertTrue(
            target.startswith('/nix/store/'),
            f'System sw/bin shiraz path modified: {ln}',
        )
        test_case.assertNotIn('/.local/bin', target, ln)
        test_case.assertNotIn('/home/spectre/shiraz', target, ln)


def _run_device_osmand_paced(
    test_case: unittest.TestCase,
    client: device_probe.PhoneDebugClient,
    wl: str,
    tag: str,
) -> None:
    cfg = device_probe.default_device_config()
    reg_dir, apk_path = _resolve_device_enrolled_apk(test_case, 'net.osmand.plus')
    remote_stats = f'/tmp/shiraz-{tag}-{os.getpid()}.txt'
    remote_cmd = (
        f'XDG_RUNTIME_DIR={shlex.quote(cfg.runtime_dir)} '
        f'WAYLAND_DISPLAY={shlex.quote(wl)} '
        f'DBUS_SESSION_BUS_ADDRESS=unix:path={shlex.quote(cfg.runtime_dir)}/bus '
        'SHIRAZ_FORM_FACTOR=mobile SDL_VIDEODRIVER=wayland '
        'SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR=0 SHIRAZ_TRACE_FRAMES=1 '
        f'SHIRAZ_FRAME_STATS={shlex.quote(remote_stats)} '
        f'~/.local/bin/shiraz run {shlex.quote(apk_path)} '
        f'--registry {shlex.quote(reg_dir)} '
        '--width 400 --height 777 --frames 150 --timeout 40 --no-sandbox'
    )
    proc = subprocess.Popen(
        [*device_probe.build_ssh_base_cmd(cfg, batch_mode=True), remote_cmd],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        time.sleep(2.5)
        client.swipe(0.65, 0.55, 0.30, 0.45, steps=10)
        stdout_s, stderr_s = proc.communicate(timeout=45.0)
        test_case.assertEqual(proc.returncode, 0, stderr_s + stdout_s)
        json_start = stdout_s.find('{')
        stderr = ''
        if json_start >= 0:
            session_res = json.loads(stdout_s[json_start:])
            apps = session_res.get('apps') or []
            if apps:
                stderr = str(apps[0].get('stderr') or '')
        if not stderr:
            logs = device_probe.find_latest_session_logs('net.osmand.plus')
            test_case.assertIsNotNone(logs, 'OsmAnd~ session logs missing')
            assert logs is not None
            stderr = device_probe.read_remote_log_tail(logs['stderr_log'], lines=400)
        stats_text = device_probe.ssh_run(f'cat {shlex.quote(remote_stats)}', cfg=cfg).stdout
        test_case.assertIn('SHIRAZ_GPU device=', stderr)
        test_case.assertNotIn('SHIRAZ_RUNTIME_FATAL zero-copy', stderr)
        test_case.assertNotIn('DMA-BUF import failed', stderr)
        test_case.assertNotIn('consumer-fallback', stderr)
        test_case.assertNotIn('SIGSEGV', stderr)
        test_case.assertNotRegex(stderr, r'SHIRAZ_EGL_ZERO_COPY.*mode=readback')
        stats = harness.parse_frame_stats(file_source=stats_text, stderr_text=stderr)
        test_case.assertIsNotNone(stats['summary'], f'Missing SHIRAZ_FRAME_STATS: {stderr[-300:]}')
        assert stats['summary'] is not None
        test_case.assertGreaterEqual(len(stats['samples']), 30)
        test_case.assertGreaterEqual(stats['summary']['presented'], 10)
        test_case.assertGreater(stats['summary']['present_fps'], 15.0)
        test_case.assertLess(stats['summary']['frame_p95_ms'], 50.0)
        test_case.assertLess(stats['summary']['present_interval_p95_ms'], 66.7)
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=3.0)
        device_probe.ssh_run(f'rm -f {shlex.quote(remote_stats)}', cfg=cfg, check=False)
        device_probe.shiraz_ctl(['stop', 'net.osmand.plus'], cfg=cfg, check=False)


@harness.tier(4)
class Tier4RealWorldScenariosTests(unittest.TestCase):
    """Canonical real-world scenarios 1-8 across Poco F1 and host."""

    @harness.feature('F1', 'F2', 'F3')
    @harness.target('device')
    def test_t4_s01_poco_rust_switch_version_sync_and_daemon_restart(self) -> None:
        cfg = device_probe.default_device_config()
        with device_probe.PhoneDebugClient(cfg=cfg) as client:
            st_screen = device_probe.preflight_unlocked_screen(client, wake=True)
            wl = str(st_screen['wayland'])
        local_ver = (harness.SHIRAZ_ROOT / 'VERSION').read_text(encoding='utf-8').strip()
        remote = device_probe.ssh_run(
            'cat ~/shiraz/VERSION; echo "---"; '
            'for b in shiraz shiraz-daemon shiraz-ctl shiraz-launch shiraz-install-apk; do '
            'printf "FILE:%s\\nLINK:%s\\n" '
            '"$(file -L ~/.local/bin/$b)" "$(readlink -f ~/.local/bin/$b)"; '
            'done'
        )
        lines = [ln.strip() for ln in remote.stdout.splitlines() if ln.strip()]
        self.assertEqual(lines[0], local_ver)
        file_lines = [ln for ln in lines if ln.startswith('FILE:')]
        link_lines = [ln for ln in lines if ln.startswith('LINK:')]
        self.assertEqual(len(file_lines), 5)
        self.assertEqual(len(link_lines), 5)
        for ln in file_lines:
            self.assertIn('ELF', ln)
            self.assertNotIn('Python', ln)
        for ln in link_lines:
            self.assertNotIn('/home/spectre/shiraz/bin/', ln)
        _check_sw_bin_untouched(self)

        st1 = device_probe.daemon_status()
        self.assertTrue(st1.get('available'))
        self.assertEqual(st1.get('state'), 'ready')
        pid1 = int(st1['pid'])
        proc_info = device_probe.ssh_run(
            f'file -L /proc/{pid1}/exe; tr "\\0" " " < /proc/{pid1}/cmdline; echo; '
            'readlink -f ~/.local/bin/shiraz-daemon'
        )
        info_lines = [ln.strip() for ln in proc_info.stdout.splitlines() if ln.strip()]
        self.assertIn('ELF', info_lines[0])
        self.assertNotIn('Python', info_lines[0])
        raw_args = info_lines[1].split()[1:] if len(info_lines) > 1 else []
        dmn_target = info_lines[-1]
        relaunch_flags = ' '.join(shlex.quote(a) for a in raw_args) if raw_args else '--no-prewarm'

        device_probe.shiraz_ctl(['shutdown'], check=True)
        exit_deadline = time.monotonic() + 5.0
        while time.monotonic() < exit_deadline:
            chk_dead = device_probe.ssh_run(f'kill -0 {pid1} 2>/dev/null', check=False)
            if chk_dead.returncode != 0:
                break
            time.sleep(0.1)

        device_probe.ssh_run(
            f'XDG_RUNTIME_DIR={shlex.quote(cfg.runtime_dir)} '
            f'WAYLAND_DISPLAY={shlex.quote(wl)} '
            f'DBUS_SESSION_BUS_ADDRESS=unix:path={shlex.quote(cfg.runtime_dir)}/bus '
            'SHIRAZ_FORM_FACTOR=mobile '
            f'nohup ~/.local/bin/shiraz-daemon {relaunch_flags} >/dev/null 2>&1 &'
        )
        st2: Dict[str, Any] = {}
        ready_deadline = time.monotonic() + 15.0
        while time.monotonic() < ready_deadline:
            try:
                cand = device_probe.daemon_status()
                if cand.get('available') and cand.get('state') == 'ready':
                    st2 = cand
                    break
            except Exception:
                pass
            time.sleep(0.25)
        self.assertTrue(st2.get('available'), f'Daemon failed to restart: {st2}')
        self.assertEqual(st2.get('state'), 'ready')
        pid2 = int(st2['pid'])
        self.assertNotEqual(pid2, pid1)
        exe2 = device_probe.ssh_run(
            f'readlink -f /proc/{pid2}/exe; file -L /proc/{pid2}/exe'
        ).stdout.splitlines()
        self.assertEqual(exe2[0].strip(), dmn_target)
        self.assertIn('ELF', exe2[1])
        self.assertNotIn('Python', exe2[1])
        self.assertEqual(harness.run_commit_guard(timeout=90.0).returncode, 0)

    @harness.feature('F2', 'F4', 'F5')
    @harness.target('device')
    def test_t4_s02_osmand_pan_zoom_pacing_and_rss_check(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            st_screen = device_probe.preflight_unlocked_screen(client, wake=True)
            wl = str(st_screen['wayland'])
            try:
                device_probe.ssh_run(
                    'XDG_RUNTIME_DIR=/run/user/1000 ~/.local/bin/shiraz-launch net.osmand.plus',
                    timeout=35.0,
                )
                time.sleep(2.5)
                st = device_probe.daemon_status()
                self.assertIn('net.osmand.plus', st.get('running_packages', []))
                launch_ms = st.get('last_launch_ms')
                self.assertIsInstance(launch_ms, int)
                assert isinstance(launch_ms, int)
                self.assertLess(launch_ms, 15000)

                pid_out = device_probe.ssh_run('pgrep -f net.osmand.plus | head -n1')
                pid = int(pid_out.stdout.strip())
                rss_before = device_probe.get_process_vmrss_kb(pid)
                self.assertGreater(rss_before, 0)
                self.assertLess(rss_before, 1_500_000)

                w, h, png0 = client.screenshot()
                img0 = harness.load_image_rgba(png0)
                client.swipe(0.65, 0.5, 0.35, 0.5, steps=12)
                client.touch(
                    [
                        {
                            'delay_ms': 40,
                            'points': [
                                {'id': 0, 'x': 0.4, 'y': 0.5},
                                {'id': 1, 'x': 0.6, 'y': 0.5},
                            ],
                        },
                        {
                            'delay_ms': 40,
                            'points': [
                                {'id': 0, 'x': 0.3, 'y': 0.5},
                                {'id': 1, 'x': 0.7, 'y': 0.5},
                            ],
                        },
                        {'delay_ms': 16, 'points': []},
                    ]
                )
                time.sleep(0.5)
                _, _, png1 = client.screenshot()
                img1 = harness.load_image_rgba(png1)
                self.assertTrue(harness.is_region_non_black(img1, region=(0, 0, w, h)))
                diff = harness.compare_images(img0, img1)
                self.assertGreater(diff['changed_ratio'], 0.03)
                rss_after = device_probe.get_process_vmrss_kb(pid)
                self.assertLess(rss_after - rss_before, 512_000)

                logs = device_probe.find_latest_session_logs('net.osmand.plus')
                self.assertIsNotNone(logs, 'OsmAnd~ session logs missing')
                assert logs is not None
                tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                self.assertIn('SHIRAZ_GPU device=', tail)
                self.assertNotIn('SIGSEGV', tail)
                self.assertNotIn('consumer-fallback', tail)
            finally:
                device_probe.shiraz_ctl(['stop', 'net.osmand.plus'], check=False)

            _run_device_osmand_paced(self, client, wl, 's02')

    @harness.feature('F6', 'F7', 'F8', 'F9')
    @harness.target('device')
    def test_t4_s03_deltachat_walkthrough_tap_image_menu_shadow(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
            try:
                device_probe.ssh_run(
                    'XDG_RUNTIME_DIR=/run/user/1000 ~/.local/bin/shiraz-launch chat.delta',
                    timeout=35.0,
                )
                time.sleep(2.5)
                w, h, png_home = client.screenshot()
                home_img = harness.load_image_rgba(png_home)
                self.assertTrue(
                    harness.is_region_non_black(home_img, region=(0, 0, w, h), min_ratio=0.05)
                )
                self.assertGreater(harness.image_variance(home_img), 10.0)
                avatar_crop = harness.crop_rgba(
                    home_img,
                    0,
                    int(h * 0.12),
                    int(w * 0.25),
                    int(h * 0.60),
                )
                self.assertGreater(harness.image_variance(avatar_crop), 5.0)
                self.assertTrue(harness.is_region_non_black(avatar_crop, min_ratio=0.05))

                t0 = time.monotonic()
                client.tap(0.5, 0.28)
                time.sleep(0.35)
                _, _, png_chat = client.screenshot()
                elapsed = time.monotonic() - t0
                chat_img = harness.load_image_rgba(png_chat)
                self.assertLess(elapsed, 2.0)
                self.assertGreater(
                    harness.compare_images(home_img, chat_img)['changed_ratio'],
                    0.05,
                )
                self.assertTrue(
                    harness.is_region_non_black(chat_img, region=(0, 0, w, h), min_ratio=0.05)
                )
                self.assertGreater(harness.image_variance(chat_img), 10.0)

                client.tap(0.08, 0.07)
                time.sleep(0.35)
                _, _, png_base = client.screenshot()
                menu_base = harness.load_image_rgba(png_base)
                client.tap(0.93, 0.07)
                burst = [harness.parse_png_rgba(client.screenshot()[2]) for _ in range(6)]
                time.sleep(0.30)
                _, _, png_settled = client.screenshot()
                menu_settled = harness.load_image_rgba(png_settled)
                self.assertGreater(
                    harness.compare_images(menu_base, menu_settled)['changed_ratio'],
                    0.01,
                )
                self.assertTrue(
                    any(
                        harness.compare_images(menu_base, frame)['changed_ratio'] > 0.002
                        and harness.compare_images(frame, menu_settled)['changed_ratio'] > 0.002
                        for frame in burst
                    ),
                    'Overflow menu snapped without intermediate animation frame',
                )
                halo = harness.check_shadow_halo(
                    menu_settled,
                    (int(w * 0.35), int(h * 0.08), int(w * 0.58), int(h * 0.32)),
                )
                self.assertLess(halo['lr_asymmetry'], 5.0, f'Asymmetric shadow: {halo}')
                client.tap(0.2, 0.5)

                logs = device_probe.find_latest_session_logs('chat.delta')
                self.assertIsNotNone(logs, 'chat.delta session logs missing')
                assert logs is not None
                tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                for bad in ('SIGSEGV', 'FATAL EXCEPTION', 'DecodeException', 'NativeGpu', 'ANR'):
                    self.assertNotIn(bad, tail)
            finally:
                device_probe.shiraz_ctl(['stop', 'chat.delta'], check=False)

    @harness.feature('F10', 'F11')
    @harness.target('device')
    def test_t4_s04_deltachat_search_osk_persistence_and_text_flow(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
            try:
                device_probe.ssh_run(
                    'XDG_RUNTIME_DIR=/run/user/1000 ~/.local/bin/shiraz-launch chat.delta',
                    timeout=35.0,
                )
                time.sleep(2.0)
                client.tap(0.84, 0.07)
                opened = False
                samples: List[bool] = []
                deadline = time.monotonic() + 2.25
                while time.monotonic() < deadline:
                    vis = bool(client.status().get('keyboard_visible'))
                    if vis:
                        opened = True
                    if opened:
                        samples.append(vis)
                    time.sleep(0.25)
                self.assertTrue(opened, 'spectre-keyboard did not open on search tap')
                post_open = samples[samples.index(True) :]
                self.assertGreaterEqual(len(post_open), 6, f'OSK dwell too short: {samples}')
                self.assertTrue(all(post_open), f'OSK dismissed during dwell: {samples}')
                self.assertTrue(device_probe.get_osk_visible())
                w, h, search_png = client.screenshot()
                self.assertTrue(
                    harness.is_region_non_black(
                        harness.load_image_rgba(search_png),
                        region=(0, 0, w, h),
                    )
                )

                client.tap(0.08, 0.07)
                time.sleep(0.35)
                self.assertFalse(bool(client.status().get('keyboard_visible')))

                client.tap(0.5, 0.28)
                time.sleep(0.4)
                client.tap(0.45, 0.94)
                time.sleep(0.35)
                self.assertTrue(bool(client.status().get('keyboard_visible')))
                self.assertTrue(device_probe.get_osk_visible())
                _, _, pre_png = client.screenshot()
                client.tap(0.5, 0.72)
                time.sleep(0.15)
                client.tap(0.35, 0.72)
                time.sleep(0.15)
                client.tap(0.92, 0.56)
                time.sleep(0.4)
                _, _, post_png = client.screenshot()
                diff = harness.compare_images(
                    harness.parse_png_rgba(pre_png),
                    harness.parse_png_rgba(post_png),
                    region=(0, int(h * 0.12), w, int(h * 0.45)),
                )
                self.assertGreater(diff['changed_ratio'], 0.005)
                self.assertIn(
                    'chat.delta',
                    device_probe.daemon_status().get('running_packages', []),
                )

                logs = device_probe.find_latest_session_logs('chat.delta')
                self.assertIsNotNone(logs, 'chat.delta session logs missing')
                assert logs is not None
                tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                for bad in (
                    'FATAL EXCEPTION',
                    'NullPointerException',
                    'IndexOutOfBoundsException',
                    'InputConnection',
                    'shirazCommitText',
                ):
                    self.assertNotIn(bad, tail)
            finally:
                try:
                    client.keyboard(False)
                except Exception:
                    pass
                device_probe.shiraz_ctl(['stop', 'chat.delta'], check=False)

    @harness.feature('F12', 'F13', 'F14')
    @harness.target('device')
    def test_t4_s05_deltachat_voice_mic_pipewire_and_playable_audio(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        self.assertTrue(device_probe.device_has_audio_source(node_name_substr='HiFi__Mic'))
        self.assertIn('Sources:', device_probe.wpctl_status())
        res = device_probe.shiraz_ctl(['resources', '--kind', 'microphone'])
        self.assertTrue(res.get('ok'))
        remote_ogg = f'/tmp/shiraz-s05-mic-{os.getpid()}.wav'
        with harness.TempWorkspace() as ws:
            local_wav = ws.root / 'voice.wav'
            try:
                proc = device_probe.ssh_run(
                    'XDG_RUNTIME_DIR=/run/user/1000 '
                    'pw-record --target alsa_input.platform-sound.HiFi__Mic__source '
                    f'--rate 48000 --channels 1 {remote_ogg} & '
                    f'PID=$!; sleep 1.4; kill -INT $PID 2>/dev/null || true; wait $PID || true; '
                    f'base64 -w0 {remote_ogg}',
                    timeout=25.0,
                )
                local_wav.write_bytes(base64.b64decode(proc.stdout.strip()))
            finally:
                device_probe.ssh_run(f'rm -f {remote_ogg}', check=False)
            info = harness.inspect_audio_file(local_wav, silence_threshold_db=-90.0)
            self.assertGreater(info.n_samples, 0)
            self.assertTrue(info.is_non_silent)

    @harness.feature('F2', 'F12', 'F13', 'F14')
    @harness.target('host')
    def test_t4_s06a_host_resource_backend_lifecycle_and_stop(self) -> None:
        src = (
            'import android.media.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class Scenario6HostAudio {\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  File d = new File(System.getProperty("shiraz.tdir"));\n'
            '  Properties p = new Properties();\n'
            '  p.setProperty("permission.count", "1");\n'
            '  p.setProperty("permission.0", CapturePermissions.MICROPHONE);\n'
            '  CapturePermissions pol = new CapturePermissions(d, "DeltaChat", p);\n'
            '  CapturePermissions.install(pol);\n'
            '  try {\n'
            '   java.lang.reflect.Method dec = CapturePermissions.class.getDeclaredMethod(\n'
            '       "decide", String.class, String.class);\n'
            '   dec.setAccessible(true);\n'
            '   dec.invoke(pol, CapturePermissions.MICROPHONE, "foreground");\n'
            '   AudioRecord ar = new AudioRecord(1, 44100, 16, 2, 8192);\n'
            '   ar.startRecording();\n'
            '   byte[] buf = new byte[2048];\n'
            '   if (ar.read(buf, 0, buf.length) <= 0) throw new AssertionError("no audio");\n'
            '   System.out.println("STREAM_ACTIVE"); System.out.flush();\n'
            '   int rc = 0;\n'
            '   for (int i = 0; i < 60; i++) {\n'
            '    rc = ar.read(buf, 0, buf.length);\n'
            '    if (rc < 0) break;\n'
            '    Thread.sleep(50);\n'
            '   }\n'
            '   ar.release();\n'
            '   if (rc != AudioRecord.ERROR_INVALID_OPERATION) {\n'
            '    throw new AssertionError("expected -3 got " + rc);\n'
            '   }\n'
            '   System.out.println("STREAM_STOPPED");\n'
            '  } finally { CapturePermissions.install(null); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = _create_sine_alsa_env(ws)
            with harness.start_daemon(env=env) as daemon:
                self.assertEqual(daemon.read_status_json().get('state'), 'ready')
                env['SHIRAZ_PACKAGE'] = 'chat.delta'
                env['SHIRAZ_CONTROL_SOCKET'] = str(daemon.sock_path)
                proc = _popen_java_guest(
                    ws,
                    'Scenario6HostAudio',
                    src,
                    env=env,
                    jvm_props=[f'-Dshiraz.tdir={ws.root}'],
                )
                try:
                    assert proc.stdout is not None
                    self.assertEqual(proc.stdout.readline().strip(), 'STREAM_ACTIVE')
                    active = json.loads(
                        harness.run_cli(['resources'], argv0_name='shiraz-ctl', env=env).stdout
                    )
                    self.assertEqual(len(active['connections']), 1)
                    self.assertEqual(active['connections'][0]['state'], 'in_use')

                    stop_res = harness.run_cli(
                        ['stop-resource', '--package', 'chat.delta', '--kind', 'microphone'],
                        argv0_name='shiraz-ctl',
                        env=env,
                    )
                    self.assertEqual(stop_res.returncode, 0, stop_res.stderr)
                    out, err = proc.communicate(timeout=10.0)
                    self.assertEqual(proc.returncode, 0, err + out)
                    self.assertIn('STREAM_STOPPED', out.splitlines())
                finally:
                    if proc.poll() is None:
                        proc.kill()
                        proc.wait(timeout=3.0)

                with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as g2:
                    cam = g2.send_recv(
                        {
                            'op': 'register',
                            'kind': 'camera',
                            'package': 'chat.delta',
                            'backend': 'linux_mobile',
                            'device': 'v4l2:/dev/video0',
                            'state': 'in_use',
                        }
                    )
                    g2.send_recv(
                        {'op': 'state', 'connection_id': cam['connection_id'], 'state': 'idle'}
                    )
                    g2.send_recv({'op': 'unregister', 'connection_id': cam['connection_id']})
                st_after = daemon.request({'cmd': 'status'})['status']
                self.assertEqual(st_after.get('active_resources', []), [])
                deadline = time.monotonic() + 2.0
                while time.monotonic() < deadline:
                    if not daemon.read_status_json().get('active_resources', []):
                        break
                    daemon.request({'cmd': 'status'})
                    time.sleep(0.05)
                self.assertEqual(daemon.read_status_json().get('active_resources', []), [])

    @harness.feature('F2', 'F12', 'F13', 'F14')
    @harness.target('device')
    def test_t4_s06b_device_resource_tracking_and_stop_control(self) -> None:
        cfg = device_probe.default_device_config()
        with device_probe.PhoneDebugClient(cfg=cfg) as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        self.assertTrue(device_probe.device_has_audio_source(node_name_substr='HiFi__Mic'))
        remote_wav = f'/tmp/shiraz-s06b-{os.getpid()}.wav'
        helper_py = (
            'import json, os, socket, subprocess, sys\n'
            f'rt = {cfg.runtime_dir!r}\n'
            f'wav = {remote_wav!r}\n'
            'env = dict(os.environ, XDG_RUNTIME_DIR=rt)\n'
            'pw = subprocess.Popen([\n'
            '    "pw-record",\n'
            '    "--target", "alsa_input.platform-sound.HiFi__Mic__source",\n'
            '    "--rate", "48000", "--channels", "1", wav,\n'
            '], env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, '
            'stderr=subprocess.DEVNULL)\n'
            'sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)\n'
            'sock.settimeout(15.0)\n'
            'sock.connect(f"{rt}/shiraz/control.sock")\n'
            'f = sock.makefile("rwb", buffering=0)\n'
            'f.write((json.dumps({\n'
            '    "cmd": "resource_attach",\n'
            '    "package": "org.shiraz.e2e.micprobe",\n'
            '    "pid": os.getpid(),\n'
            '}) + "\\n").encode())\n'
            'ack = json.loads(f.readline().decode())\n'
            'assert ack.get("ok"), ack\n'
            'f.write((json.dumps({\n'
            '    "op": "register",\n'
            '    "kind": "microphone",\n'
            '    "package": "org.shiraz.e2e.micprobe",\n'
            '    "backend": "linux_mobile",\n'
            '    "device": "alsa_input.platform-sound.HiFi__Mic__source",\n'
            '    "state": "in_use",\n'
            '}) + "\\n").encode())\n'
            'reg = json.loads(f.readline().decode())\n'
            'assert reg.get("ok"), reg\n'
            'cid = reg["connection_id"]\n'
            'print(f"ACTIVE {cid}", flush=True)\n'
            'try:\n'
            '    while True:\n'
            '        ln = f.readline()\n'
            '        if not ln:\n'
            '            break\n'
            '        msg = json.loads(ln.decode())\n'
            '        if msg.get("op") == "stop":\n'
            '            pw.terminate()\n'
            '            pw.wait(timeout=5)\n'
            '            f.write((json.dumps({"op": "stopped", "connection_id": cid}) '
            '+ "\\n").encode())\n'
            '            break\n'
            '    sys.stdin.read()\n'
            'finally:\n'
            '    if pw.poll() is None:\n'
            '        pw.kill()\n'
            '        pw.wait(timeout=3)\n'
            '    f.close()\n'
            '    sock.close()\n'
        )
        proc = subprocess.Popen(
            [
                *device_probe.build_ssh_base_cmd(cfg, batch_mode=True),
                f'python3 -B -c {shlex.quote(helper_py)}',
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        try:
            assert proc.stdout is not None
            ready = proc.stdout.readline().strip()
            self.assertTrue(ready.startswith('ACTIVE '), f'Helper failed: {ready}')
            cid = ready.split(' ', 1)[1].strip()
            time.sleep(0.4)
            running_streams = device_probe.device_active_input_streams(states=('running',), cfg=cfg)
            self.assertTrue(running_streams, 'Expected running PipeWire capture stream')
            res = device_probe.shiraz_ctl(
                ['resources', '--package', 'org.shiraz.e2e.micprobe', '--kind', 'microphone'],
                cfg=cfg,
            )
            self.assertTrue(res.get('ok'))
            self.assertEqual(len(res.get('connections', [])), 1)
            self.assertEqual(res['connections'][0]['state'], 'in_use')
            self.assertEqual(res['connections'][0]['backend'], 'linux_mobile')
            active_ids = [
                r.get('id') for r in device_probe.daemon_status(cfg=cfg).get('active_resources', [])
            ]
            self.assertIn(cid, active_ids)

            stop = device_probe.shiraz_ctl(['stop-resource', '--id', cid], cfg=cfg)
            self.assertTrue(stop.get('ok'))
            self.assertIn(cid, stop.get('stopped_ids', []))
            after = device_probe.shiraz_ctl(
                ['resources', '--package', 'org.shiraz.e2e.micprobe'],
                cfg=cfg,
            )
            self.assertEqual(after['connections'][0]['state'], 'idle')
            time.sleep(0.3)
            after_streams = [
                s
                for s in device_probe.device_active_input_streams(states=('running',), cfg=cfg)
                if 'pw-record' in str(s.get('application_name', ''))
                or 'pw-record' in str(s.get('node_name', ''))
            ]
            self.assertEqual(after_streams, [], f'PipeWire stream still active: {after_streams}')
        finally:
            for pipe in (proc.stdin, proc.stdout, proc.stderr):
                if pipe is not None:
                    try:
                        pipe.close()
                    except OSError:
                        pass
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5.0)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=3.0)
            device_probe.ssh_run(f'rm -f {shlex.quote(remote_wav)}', cfg=cfg, check=False)
        self.assertEqual(device_probe.daemon_status(cfg=cfg).get('state'), 'ready')

    @harness.feature('F1', 'F2', 'F15', 'F16')
    @harness.target('host')
    def test_t4_s07a_host_firefox_like_apk_sign_install_list_uninstall(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            raw = harness.build_apk(
                ws.root / 'raw.apk',
                manifest_bytes=harness.build_axml_manifest(
                    package='org.mozilla.fenix',
                    icon_res_id=None,
                    label_literal='Firefox Nightly',
                ),
                extra_files={'lib/arm64-v8a/libxul.so': _build_elf_stub(bits=64, machine=183)},
            )
            apk = _sign_ecdsa_v31(raw, ws.root / 'fenix_v31.apk', ws.root)
            ver = harness.run_cli(['verify-signature', str(apk)], env=env)
            self.assertEqual(ver.returncode, 0, ver.stderr or ver.stdout)
            inst = harness.run_cli(
                [str(apk), '--no-aot'],
                argv0_name='shiraz-install-apk',
                env=env,
            )
            self.assertEqual(inst.returncode, 0, inst.stderr or inst.stdout)
            listed = json.loads(harness.run_cli(['list-apps'], env=env).stdout)
            self.assertEqual([a['package'] for a in listed], ['org.mozilla.fenix'])
            with harness.start_daemon(env=env) as daemon:
                apps = [a['package'] for a in daemon.read_status_json().get('installed_apps', [])]
                self.assertIn('org.mozilla.fenix', apps)
            self.assertEqual(
                harness.run_cli(['uninstall-app', 'org.mozilla.fenix'], env=env).returncode,
                0,
            )
            self.assertEqual(json.loads(harness.run_cli(['list-apps'], env=env).stdout), [])

    @harness.feature('F1', 'F2', 'F15', 'F16')
    @harness.target('device')
    def test_t4_s07b_device_firefox_installed_launch_and_render(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
            listed = device_probe.ssh_run('~/.local/bin/shiraz list-apps')
            apps = [a.get('package') for a in json.loads(listed.stdout)]
            pkg = next(
                (p for p in ('org.mozilla.fenix', 'org.mozilla.firefox_beta') if p in apps),
                None,
            )
            self.assertIsNotNone(pkg, f'Firefox Nightly/Beta missing in {apps}')
            assert pkg is not None
            try:
                device_probe.ssh_run(
                    f'XDG_RUNTIME_DIR=/run/user/1000 ~/.local/bin/shiraz-launch {pkg}',
                    timeout=35.0,
                )
                time.sleep(3.0)
                w, h, png = client.screenshot()
                img = harness.load_image_rgba(png)
                self.assertTrue(
                    harness.is_region_non_black(img, region=(0, 0, w, h), min_ratio=0.05)
                )
                self.assertGreater(harness.image_variance(img), 10.0)
                logs = device_probe.find_latest_session_logs(pkg)
                self.assertIsNotNone(logs, f'{pkg} session logs missing')
                assert logs is not None
                tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                self.assertNotIn('SIGSEGV', tail)
                self.assertNotIn('FATAL EXCEPTION', tail)
            finally:
                device_probe.shiraz_ctl(['stop', pkg], check=False)

    @harness.feature('F1', 'F2', 'F3', 'F12', 'F15')
    @harness.target('host')
    def test_t4_s08_workspace_hygiene_isolation_and_commit_guard(self) -> None:
        self.assertFalse((harness.ACCEPT_DIR / '__init__.py').exists())
        self.assertTrue(harness.rust_binaries_available())
        guard = harness.run_commit_guard(timeout=90.0)
        self.assertEqual(guard.returncode, 0, guard.stderr or guard.stdout)

        env = dict(os.environ, PYTHONDONTWRITEBYTECODE='1')
        disc = subprocess.run(
            [
                sys.executable,
                '-c',
                'import unittest; s=unittest.defaultTestLoader.discover("tests"); '
                'print(s.countTestCases())',
            ],
            cwd=str(harness.SHIRAZ_ROOT),
            env=env,
            capture_output=True,
            text=True,
            timeout=30.0,
        )
        self.assertEqual(disc.returncode, 0, disc.stderr)
        self.assertGreater(int(disc.stdout.strip().splitlines()[-1]), 1000)

        rust_dry = subprocess.run(
            [sys.executable, 'rust/tests/e2e/runner.py', '--dry-run', '--check-thresholds'],
            cwd=str(harness.SHIRAZ_ROOT),
            env=env,
            capture_output=True,
            text=True,
            timeout=30.0,
        )
        self.assertEqual(rust_dry.returncode, 0, rust_dry.stderr or rust_dry.stdout)

        c_res = harness.run_cargo_test('shiraz-resources')
        self.assertEqual(c_res.returncode, 0, c_res.stderr or c_res.stdout)
        c_reg = harness.run_cargo_test('shiraz-registry')
        self.assertEqual(c_reg.returncode, 0, c_reg.stderr or c_reg.stdout)
