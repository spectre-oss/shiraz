# SPDX-License-Identifier: GPL-3.0-only
"""Tier 2 E2E acceptance tests for F1-F11: Boundary, Corner & Negative Inputs."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess
import sys
import time
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple
import unittest

sys.dont_write_bytecode = True

ACCEPT_DIR = Path(__file__).resolve().parent
if str(ACCEPT_DIR) not in sys.path:
    sys.path.insert(0, str(ACCEPT_DIR))

import device_probe  # noqa: E402
import harness  # noqa: E402
import runner as accept_runner  # noqa: E402

SHIRAZ_ROOT = harness.SHIRAZ_ROOT
ANDROID_JAR = SHIRAZ_ROOT / '.deps' / 'android-sdk' / 'android.jar'
DX_BIN = SHIRAZ_ROOT / 'context' / 'art_standalone' / 'out' / 'host' / 'linux-x86' / 'bin' / 'dx'


def _repo_version() -> str:
    return (SHIRAZ_ROOT / 'VERSION').read_text(encoding='utf-8').strip()


def _headless_env(
    ws: harness.TempWorkspace,
    extra: Optional[Mapping[str, str]] = None,
) -> Dict[str, str]:
    merged: Dict[str, str] = {
        'SDL_VIDEODRIVER': 'dummy',
        'SDL_RENDER_DRIVER': 'software',
        'SHIRAZ_HOST_SDL_VIDEODRIVER': 'dummy',
        'SHIRAZ_HOST_SDL_RENDER_DRIVER': 'software',
        'SHIRAZ_AUDIO_DEVICE': 'null',
    }
    if extra:
        merged.update(extra)
    return ws.env(merged)


def _build_plain_manifest(
    package: str,
    *,
    main_activity: str = '.MainActivity',
    extra_activities: Sequence[str] = (),
    config_changes: Optional[str] = None,
) -> bytes:
    cfg = f' android:configChanges="{config_changes}"' if config_changes else ''
    lines = [
        '<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
        f'package="{package}" android:versionCode="1" android:versionName="1.0">',
        '  <uses-sdk android:minSdkVersion="24" android:targetSdkVersion="34"/>',
        '  <application android:label="E2E Tier2 App">',
        f'    <activity android:name="{main_activity}" android:exported="true"{cfg}>',
        '      <intent-filter>',
        '        <action android:name="android.intent.action.MAIN"/>',
        '        <category android:name="android.intent.category.LAUNCHER"/>',
        '      </intent-filter>',
        '    </activity>',
    ]
    for act in extra_activities:
        lines.append(f'    <activity android:name="{act}" android:exported="false"{cfg}/>')
    lines.extend(['  </application>', '</manifest>'])
    return ('\n'.join(lines) + '\n').encode('utf-8')


def _compile_and_build_apk(
    test_case: unittest.TestCase,
    ws: harness.TempWorkspace,
    package: str,
    java_sources: Mapping[str, str],
    *,
    extra_activities: Sequence[str] = (),
    extra_files: Optional[Mapping[str, bytes]] = None,
    config_changes: Optional[str] = None,
) -> Tuple[Path, str]:
    src_dir = ws.root / f'src_{package.replace(".", "_")}'
    cls_dir = ws.root / f'cls_{package.replace(".", "_")}'
    src_dir.mkdir(parents=True, exist_ok=True)
    cls_dir.mkdir(parents=True, exist_ok=True)
    pkg_dir = src_dir.joinpath(*package.split('.'))
    pkg_dir.mkdir(parents=True, exist_ok=True)

    java_files: List[str] = []
    for filename, body in java_sources.items():
        path = pkg_dir / filename
        path.write_text(body, encoding='utf-8')
        java_files.append(str(path))

    subprocess.run(
        [
            'javac',
            '--release',
            '8',
            '-cp',
            str(ANDROID_JAR),
            '-d',
            str(cls_dir),
            *java_files,
        ],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        check=True,
    )
    dex_path = ws.root / f'{package.replace(".", "_")}.dex'
    subprocess.run(
        [str(DX_BIN), '--dex', '--min-sdk-version=27', f'--output={dex_path}', str(cls_dir)],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        check=True,
    )
    apk_path = ws.root / f'{package.replace(".", "_")}.apk'
    harness.build_apk(
        apk_path,
        manifest_bytes=_build_plain_manifest(
            package,
            extra_activities=extra_activities,
            config_changes=config_changes,
        ),
        dex_bytes=dex_path.read_bytes(),
        extra_files=extra_files,
    )
    sha = hashlib.sha256(apk_path.read_bytes()).hexdigest()
    run_dir = SHIRAZ_ROOT / 'build' / 'runs' / sha
    data_dir = SHIRAZ_ROOT / 'data' / 'apps' / package
    test_case.addCleanup(lambda d=run_dir: shutil.rmtree(d, ignore_errors=True))
    test_case.addCleanup(lambda d=data_dir: shutil.rmtree(d, ignore_errors=True))
    return apk_path, sha


def _read_run_logs(sha: str) -> Tuple[str, str]:
    run_dir = SHIRAZ_ROOT / 'build' / 'runs' / sha
    out_p = run_dir / 'stdout.log'
    err_p = run_dir / 'stderr.log'
    stdout = out_p.read_text(encoding='utf-8', errors='replace') if out_p.is_file() else ''
    stderr = err_p.read_text(encoding='utf-8', errors='replace') if err_p.is_file() else ''
    return stdout, stderr


def _run_synthetic_apk(
    test_case: unittest.TestCase,
    ws: harness.TempWorkspace,
    package: str,
    java_sources: Mapping[str, str],
    *,
    width: int = 360,
    height: int = 640,
    frames: int = 10,
    timeout: int = 30,
    extra_activities: Sequence[str] = (),
    extra_files: Optional[Mapping[str, bytes]] = None,
    config_changes: Optional[str] = None,
    extra_env: Optional[Mapping[str, str]] = None,
) -> Tuple[Any, str, str]:
    apk_path, sha = _compile_and_build_apk(
        test_case,
        ws,
        package,
        java_sources,
        extra_activities=extra_activities,
        extra_files=extra_files,
        config_changes=config_changes,
    )
    cmd = [
        'run',
        str(apk_path),
        '--no-sandbox',
        '--width',
        str(width),
        '--height',
        str(height),
        '--frames',
        str(frames),
        '--timeout',
        str(timeout),
    ]
    res = harness.run_cli(cmd, env=_headless_env(ws, extra_env), timeout=float(timeout + 15))
    stdout, stderr = _read_run_logs(sha)
    return res, stdout, stderr


_STD_DC_LUM_BITS = (0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0)
_STD_DC_LUM_VALS = (0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11)
_STD_DC_CHR_BITS = (0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0)
_STD_DC_CHR_VALS = (0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11)
_STD_AC_EOB_BITS = (0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0)


def _huff_dc_table(bits: Tuple[int, ...], vals: Tuple[int, ...]) -> Dict[int, Tuple[int, int]]:
    table: Dict[int, Tuple[int, int]] = {}
    code = 0
    idx = 0
    for length_minus_1, count in enumerate(bits):
        length = length_minus_1 + 1
        for _ in range(count):
            table[vals[idx]] = (code, length)
            code += 1
            idx += 1
        code <<= 1
    return table


def _rgb_to_ycbcr_dc(r: int, g: int, b: int) -> Tuple[int, int, int]:
    y = 0.299 * r + 0.587 * g + 0.114 * b
    cb = -0.168736 * r - 0.331264 * g + 0.5 * b + 128.0
    cr = 0.5 * r - 0.418688 * g - 0.081312 * b + 128.0
    return (
        int(round((y - 128.0) * 8.0 / 16.0)),
        int(round((cb - 128.0) * 8.0 / 16.0)),
        int(round((cr - 128.0) * 8.0 / 16.0)),
    )


def _encode_dc_diff(diff: int, huff: Dict[int, Tuple[int, int]]) -> List[Tuple[int, int]]:
    if diff == 0:
        return [huff[0]]
    abs_d = abs(diff)
    cat = abs_d.bit_length()
    bits_val = diff if diff > 0 else ((1 << cat) - 1 + diff)
    return [huff[cat], (bits_val, cat)]


def _build_baseline_jpeg(
    cols: int,
    rows: int,
    block_rgbs: Sequence[Tuple[int, int, int]],
    *,
    orientation: Optional[int] = None,
    corrupt_exif: bool = False,
) -> bytes:
    if len(block_rgbs) != cols * rows:
        raise ValueError('block_rgbs length must equal cols * rows')
    width = cols * 8
    height = rows * 8
    out = bytearray(b'\xff\xd8')
    if corrupt_exif:
        app1 = b'Exif\x00\x00MM\x00\x2a\x00\x00'
        out += b'\xff\xe1' + struct.pack('>H', len(app1) + 2) + app1
    elif orientation is not None:
        tiff = bytearray(b'MM\x00\x2a\x00\x00\x00\x08')
        tiff += struct.pack('>H', 1)
        tiff += struct.pack('>HHII', 0x0112, 3, 1, orientation << 16)
        tiff += struct.pack('>I', 0)
        app1 = b'Exif\x00\x00' + bytes(tiff)
        out += b'\xff\xe1' + struct.pack('>H', len(app1) + 2) + app1
    q_table = bytes([16] * 64)
    out += b'\xff\xdb' + struct.pack('>H', 67) + b'\x00' + q_table
    out += b'\xff\xc0' + struct.pack('>HBHHB', 17, 8, height, width, 3)
    out += bytes([1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0])

    def dht(cls_id: int, bits: Tuple[int, ...], vals: Tuple[int, ...]) -> bytes:
        payload = bytes([cls_id]) + bytes(bits) + bytes(vals)
        return b'\xff\xc4' + struct.pack('>H', len(payload) + 2) + payload

    out += dht(0x00, _STD_DC_LUM_BITS, _STD_DC_LUM_VALS)
    out += dht(0x01, _STD_DC_CHR_BITS, _STD_DC_CHR_VALS)
    out += dht(0x10, _STD_AC_EOB_BITS, (0,))
    out += dht(0x11, _STD_AC_EOB_BITS, (0,))
    out += b'\xff\xda' + struct.pack('>HB', 12, 3) + b'\x01\x00\x02\x11\x03\x11\x00\x3f\x00'

    lum_huff = _huff_dc_table(_STD_DC_LUM_BITS, _STD_DC_LUM_VALS)
    chr_huff = _huff_dc_table(_STD_DC_CHR_BITS, _STD_DC_CHR_VALS)
    bit_buf = 0
    bit_cnt = 0
    scan = bytearray()

    def write_bits(val: int, nbits: int) -> None:
        nonlocal bit_buf, bit_cnt
        bit_buf = (bit_buf << nbits) | (val & ((1 << nbits) - 1))
        bit_cnt += nbits
        while bit_cnt >= 8:
            bit_cnt -= 8
            byte_val = (bit_buf >> bit_cnt) & 0xFF
            scan.append(byte_val)
            if byte_val == 0xFF:
                scan.append(0x00)
        bit_buf &= (1 << bit_cnt) - 1

    prev = [0, 0, 0]
    for rgb in block_rgbs:
        ycc = _rgb_to_ycbcr_dc(*rgb)
        for comp, huff in ((0, lum_huff), (1, chr_huff), (2, chr_huff)):
            for code, nbits in _encode_dc_diff(ycc[comp] - prev[comp], huff):
                write_bits(code, nbits)
            prev[comp] = ycc[comp]
            write_bits(0, 2)
    if bit_cnt > 0:
        write_bits((1 << (8 - bit_cnt)) - 1, 8 - bit_cnt)
    out += bytes(scan) + b'\xff\xd9'
    return bytes(out)


def _load_commit_guard() -> Any:
    path = SHIRAZ_ROOT / 'scripts' / 'commit_guard.py'
    spec = importlib.util.spec_from_file_location('shiraz_commit_guard_t2', str(path))
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _device_launch_and_ready(pkg: str) -> None:
    cfg = device_probe.default_device_config()
    device_probe.ssh_run(f'~/.local/bin/shiraz-launch {pkg}', cfg=cfg, timeout=30.0)
    time.sleep(1.5)


def _wait_for_window_ready(sha: str, proc: Any, timeout: float = 10.0) -> None:
    err_log = SHIRAZ_ROOT / 'build' / 'runs' / sha / 'stderr.log'
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline and proc.poll() is None:
        if err_log.is_file() and 'SHIRAZ_WINDOW' in err_log.read_text(errors='ignore'):
            break
        time.sleep(0.02)
    time.sleep(0.1)


def _device_open_delta_create_profile(client: device_probe.PhoneDebugClient) -> None:
    nav_raw = os.environ.get('SHIRAZ_DELTA_PROFILE_NAV', '').strip()
    if nav_raw:
        for step in nav_raw.split(';'):
            parts = [p.strip() for p in step.split(',') if p.strip()]
            if len(parts) == 2:
                client.tap(float(parts[0]), float(parts[1]))
                time.sleep(0.4)
        return
    client.tap(0.09, 0.07)
    time.sleep(0.4)
    client.tap(0.50, 0.50)
    time.sleep(0.5)


def _delta_profile_card_bbox(
    img: harness.ImageRGBA,
    *,
    with_osk: bool = False,
) -> Tuple[int, int, int, int]:
    raw = os.environ.get('SHIRAZ_DELTA_PROFILE_CARD_BBOX', '').strip()
    if raw:
        parts = [float(p.strip()) for p in raw.split(',')]
        if len(parts) == 4:
            if all(0.0 <= v <= 1.0 for v in parts):
                return (
                    int(img.width * parts[0]),
                    int(img.height * parts[1]),
                    int(img.width * parts[2]),
                    int(img.height * parts[3]),
                )
            return (int(parts[0]), int(parts[1]), int(parts[2]), int(parts[3]))
    if with_osk:
        return (
            int(img.width * 0.15),
            int(img.height * 0.18),
            int(img.width * 0.70),
            int(img.height * 0.25),
        )
    return (
        int(img.width * 0.15),
        int(img.height * 0.25),
        int(img.width * 0.70),
        int(img.height * 0.35),
    )


class TestTier2F1MulticallNegativeAndBoundary(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F1')
    @harness.target('host')
    def test_f1_unknown_subcommand_exits_two(self) -> None:
        with harness.TempWorkspace(prefix='t2-f1-unk-') as ws:
            res = harness.run_cli(['nonexistent-subcommand'], env=ws.env())
            self.assertEqual(res.returncode, 2)
            self.assertIn('unrecognized subcommand', res.stderr)

    @harness.tier(2)
    @harness.feature('F1')
    @harness.target('host')
    def test_f1_unknown_argv0_falls_back_to_shiraz_cli(self) -> None:
        with harness.TempWorkspace(prefix='t2-f1-alias-') as ws:
            res = harness.run_cli(['--version'], argv0_name='shiraz-custom-alias', env=ws.env())
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertEqual(res.stdout.strip(), f'Shiraz {_repo_version()}')

    @harness.tier(2)
    @harness.feature('F1')
    @harness.target('host')
    def test_f1_ctl_missing_package_on_stop_fails(self) -> None:
        with harness.TempWorkspace(prefix='t2-f1-stp-') as ws:
            res = harness.run_cli(['stop'], argv0_name='shiraz-ctl', env=ws.env())
            self.assertNotEqual(res.returncode, 0)
            self.assertTrue(res.stderr.strip())

    @harness.tier(2)
    @harness.feature('F1')
    @harness.target('host')
    def test_f1_ctl_without_running_daemon_returns_nonzero(self) -> None:
        with harness.TempWorkspace(prefix='t2-f1-nodmn-') as ws:
            res = harness.run_cli(['status'], argv0_name='shiraz-ctl', env=ws.env())
            self.assertNotEqual(res.returncode, 0)
            self.assertTrue(res.stderr.strip())

    @harness.tier(2)
    @harness.feature('F1')
    @harness.target('device')
    def test_f1_device_ctl_invalid_subcommand_fails_cleanly(self) -> None:
        with self.assertRaises(device_probe.ShirazCtlError):
            device_probe.shiraz_ctl(['nonexistent-ctl-action'], check=True)


class TestTier2F2PathResolutionAndDaemonCorner(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F2')
    @harness.target('host')
    def test_f2_home_shiraz_without_build_dir_is_rejected(self) -> None:
        with harness.TempWorkspace(prefix='t2-f2-nobld-') as ws:
            ext_bin = ws.root / 'ext' / 'shiraz-cli'
            ext_bin.parent.mkdir(parents=True)
            shutil.copy2(harness.rust_binary_path('shiraz-cli'), ext_bin)
            ext_bin.chmod(0o755)
            (ws.home / 'shiraz').mkdir(parents=True)
            (ws.home / 'shiraz' / 'VERSION').write_text('7.7.7\n', encoding='utf-8')
            neutral = ws.root / 'neutral'
            neutral.mkdir()
            env = ws.env()
            env.pop('SHIRAZ_HOME', None)
            proc = subprocess.run(
                [str(ext_bin), '--version'],
                cwd=str(neutral),
                env=env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=15.0,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(proc.stdout.strip(), f'Shiraz {_repo_version()}')
            self.assertNotIn('7.7.7', proc.stdout)

    @harness.tier(2)
    @harness.feature('F2')
    @harness.target('host')
    def test_f2_invalid_shiraz_home_falls_back_cleanly(self) -> None:
        with harness.TempWorkspace(prefix='t2-f2-invh-') as ws:
            ext_bin = ws.root / 'ext' / 'shiraz-cli'
            ext_bin.parent.mkdir(parents=True)
            shutil.copy2(harness.rust_binary_path('shiraz-cli'), ext_bin)
            ext_bin.chmod(0o755)
            neutral = ws.root / 'neutral'
            neutral.mkdir()
            env = ws.env({'SHIRAZ_HOME': str(ws.root / 'does-not-exist')})
            proc = subprocess.run(
                [str(ext_bin), '--version'],
                cwd=str(neutral),
                env=env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=15.0,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(proc.stdout.strip(), f'Shiraz {_repo_version()}')

    @harness.tier(2)
    @harness.feature('F2')
    @harness.target('host')
    def test_f2_daemon_stale_control_sock_recovered_on_start(self) -> None:
        with harness.TempWorkspace(prefix='t2-f2-stale-') as ws:
            sock_dir = ws.runtime_dir / 'shiraz'
            sock_dir.mkdir(mode=0o700, parents=True)
            sock_path = sock_dir / 'control.sock'
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.bind(str(sock_path))
            s.close()
            self.assertTrue(sock_path.exists())
            with harness.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg') as d:
                self.assertTrue(d.request({'cmd': 'status'})['ok'])

    @harness.tier(2)
    @harness.feature('F2')
    @harness.target('host')
    def test_f2_daemon_pid_and_inode_guard_preserves_newer_owner(self) -> None:
        with harness.TempWorkspace(prefix='t2-f2-grd-') as ws:
            d = harness.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg')
            try:
                d.sock_path.unlink()
                replacement = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                replacement.bind(str(d.sock_path))
                replacement.listen(1)
                self.addCleanup(replacement.close)
                d.status_path.write_text(
                    json.dumps({'available': True, 'state': 'ready', 'pid': d.proc.pid + 99999}),
                    encoding='utf-8',
                )
                d.proc.terminate()
                d.proc.wait(timeout=5.0)
                self.assertTrue(d.sock_path.exists())
                self.assertEqual(d.read_status_json()['state'], 'ready')
            finally:
                if d.proc.poll() is None:
                    d.proc.kill()
                    d.proc.wait(timeout=2.0)

    @harness.tier(2)
    @harness.feature('F2')
    @harness.target('device')
    def test_f2_device_daemon_restart_rebinds_new_pid(self) -> None:
        st1 = device_probe.daemon_status()
        pid1 = st1.get('pid')
        device_probe.shiraz_ctl(['shutdown'], check=True)
        device_probe.ssh_run('nohup ~/.local/bin/shiraz-daemon --no-prewarm >/dev/null 2>&1 &')
        deadline = time.monotonic() + 15.0
        st2: Dict[str, Any] = {}
        while time.monotonic() < deadline:
            try:
                st2 = device_probe.daemon_status()
                if st2.get('available') and st2.get('state') == 'ready':
                    break
            except device_probe.ShirazCtlError:
                pass
            time.sleep(0.25)
        self.assertTrue(st2.get('available'))
        self.assertEqual(st2.get('state'), 'ready')
        self.assertNotEqual(st2.get('pid'), pid1)


class TestTier2F3CommitGuardAndVersionRejection(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F3')
    @harness.target('host')
    def test_f3_commit_guard_rejects_binary_suffix_elf_and_apk_magic(self) -> None:
        guard = _load_commit_guard()
        self.assertIsNotNone(guard.unsafe('bin/app.apk', b'dummy'))
        self.assertIsNotNone(guard.unsafe('lib/libfoo.so', b'dummy'))
        self.assertIsNotNone(guard.unsafe('src/bin_file', b'\x7fELF\x02\x01\x01\x00'))
        self.assertIsNotNone(guard.unsafe('src/archive', b'PK\x03\x04\x14\x00'))
        self.assertIsNotNone(guard.unsafe('src/nul.txt', b'abc\x00def'))

    @harness.tier(2)
    @harness.feature('F3')
    @harness.target('host')
    def test_f3_commit_guard_rejects_secrets_oversized_and_symlinks(self) -> None:
        guard = _load_commit_guard()
        pem_hdr = b'-----BEGIN ' + b'RSA PRIVATE KEY-----\n'
        self.assertIsNotNone(guard.unsafe('src/key.txt', pem_hdr))
        self.assertIsNotNone(guard.unsafe('src/tok.py', b'TOKEN = "ghp_' + b'a' * 36 + b'"\n'))
        self.assertIsNotNone(guard.unsafe('src/big.txt', b'x' * (1024 * 1024 + 1)))
        self.assertIsNotNone(guard.unsafe('src/link', b'../target', '120000'))

    @harness.tier(2)
    @harness.feature('F3')
    @harness.target('host')
    def test_f3_commit_guard_rejects_forbidden_dirs_and_case_collision(self) -> None:
        with harness.TempWorkspace(prefix='t2-f3-col-') as ws:
            repo = ws.root / 'repo'
            (repo / 'build').mkdir(parents=True)
            subprocess.run(
                ['git', 'init'],
                cwd=str(repo),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                check=True,
            )
            (repo / 'build' / 'out.txt').write_text('blocked\n', encoding='utf-8')
            spdx = '# SPDX-License-Identifier: GPL-3.0-only\n'
            (repo / 'Foo.py').write_text(spdx, encoding='utf-8')
            (repo / 'foo.py').write_text(spdx, encoding='utf-8')
            subprocess.run(
                ['git', 'add', 'build/out.txt', 'Foo.py', 'foo.py'],
                cwd=str(repo),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                check=True,
            )
            proc = subprocess.run(
                [sys.executable, str(SHIRAZ_ROOT / 'scripts' / 'commit_guard.py')],
                cwd=str(repo),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=15.0,
            )
            self.assertNotEqual(proc.returncode, 0)
            combined = proc.stdout + proc.stderr
            self.assertIn('build/out.txt', combined)
            self.assertIn('only by case', combined)

    @harness.tier(2)
    @harness.feature('F3')
    @harness.target('host')
    def test_f3_version_py_rejects_invalid_version_and_bad_commit_msg(self) -> None:
        with harness.TempWorkspace(prefix='t2-f3-ver-') as ws:
            (ws.root / 'VERSION').write_text('1.2\n', encoding='utf-8')
            bad_ver = subprocess.run(
                [sys.executable, str(SHIRAZ_ROOT / 'scripts' / 'version.py'), '--check'],
                cwd=str(ws.root),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=15.0,
            )
            self.assertEqual(bad_ver.returncode, 2)
            (ws.root / 'VERSION').write_text('0.363.2\n', encoding='utf-8')
            msg = ws.root / 'bad_msg.txt'
            msg.write_text('bad commit message without prefix\n', encoding='utf-8')
            bad_msg = subprocess.run(
                [
                    sys.executable,
                    str(SHIRAZ_ROOT / 'scripts' / 'version.py'),
                    '--message-file',
                    str(msg),
                    '--validate-message-only',
                ],
                cwd=str(ws.root),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=15.0,
            )
            self.assertEqual(bad_msg.returncode, 2)

    @harness.tier(2)
    @harness.feature('F3')
    @harness.target('host')
    def test_f3_runner_hygiene_rejects_long_lines_missing_spdx_and_init(self) -> None:
        with harness.TempWorkspace(prefix='t2-f3-hyg-') as ws:
            suite_dir = ws.root / 'suite'
            suite_dir.mkdir()
            (suite_dir / '__init__.py').write_text('', encoding='utf-8')
            (suite_dir / 'test_bad.py').write_text(
                'x = "' + ('a' * 105) + '"\n',
                encoding='utf-8',
            )
            violations = accept_runner.check_acceptance_hygiene(suite_dir)
            reasons = ' | '.join(reason for _, reason in violations)
            self.assertIn('__init__.py', reasons)
            self.assertIn('SPDX', reasons)
            self.assertIn('100 chars', reasons)


class TestTier2F4ZeroCopyNegativeAndBoundary(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F4')
    @harness.target('host')
    def test_f4_invalid_zero_copy_env_aborts_with_fatal_marker(self) -> None:
        binary = SHIRAZ_ROOT / 'build' / 'test-linux-zero-copy'
        if not binary.is_file():
            self.skipTest('build/test-linux-zero-copy not built')
        env = dict(os.environ, SHIRAZ_EGL_ZERO_COPY='invalid_mode')
        proc = subprocess.run(
            [str(binary)],
            cwd=str(SHIRAZ_ROOT),
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=15.0,
        )
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn('SHIRAZ_RUNTIME_FATAL zero-copy reason=bad-env', proc.stderr)

    @harness.tier(2)
    @harness.feature('F4')
    @harness.target('host')
    def test_f4_zero_copy_disabled_uses_readback_mode(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f4.a02;\n'
                'import android.app.Activity;\n'
                'import android.opengl.GLES20;\n'
                'import android.opengl.GLSurfaceView;\n'
                'import android.os.Bundle;\n'
                'import javax.microedition.khronos.egl.EGLConfig;\n'
                'import javax.microedition.khronos.opengles.GL10;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    GLSurfaceView v = new GLSurfaceView(this);\n'
                '    v.setEGLContextClientVersion(2);\n'
                '    v.setRenderer(new GLSurfaceView.Renderer() {\n'
                '      public void onSurfaceCreated(GL10 g, EGLConfig c) {}\n'
                '      public void onSurfaceChanged(GL10 g, int w, int h) {}\n'
                '      public void onDrawFrame(GL10 g) {\n'
                '        GLES20.glClearColor(0.2f, 0.3f, 0.7f, 1.0f);\n'
                '        GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT);\n'
                '      }\n'
                '    });\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f4-rb-') as ws:
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f4.a02',
                java_src,
                width=128,
                height=128,
                frames=5,
                extra_env={'SHIRAZ_EGL_ZERO_COPY': '0', 'SHIRAZ_TRACE_ZERO_COPY': '1'},
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertNotIn('mode=dmabuf', stderr)
            self.assertIn('SHIRAZ_EGL_ZERO_COPY', stderr)
            self.assertIn('mode=readback reason=env', stderr)

    @harness.tier(2)
    @harness.feature('F4')
    @harness.target('host')
    def test_f4_renderer_gpu_fails_under_dummy_software_driver(self) -> None:
        binary = SHIRAZ_ROOT / 'build' / 'test-presentation'
        if not binary.is_file():
            self.skipTest('build/test-presentation not built')
        env = dict(
            os.environ,
            SHIRAZ_RENDERER='gpu',
            SHIRAZ_HOST_SDL_VIDEODRIVER='dummy',
            SHIRAZ_HOST_SDL_RENDER_DRIVER='software',
        )
        proc = subprocess.run(
            [str(binary)],
            cwd=str(SHIRAZ_ROOT),
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=15.0,
        )
        self.assertNotEqual(proc.returncode, 0)
        self.assertTrue(
            'GPU presentation unavailable' in proc.stderr or 'selected software' in proc.stderr,
            proc.stderr,
        )

    @harness.tier(2)
    @harness.feature('F4')
    @harness.target('host')
    def test_f4_invalid_renderer_env_rejected(self) -> None:
        binary = SHIRAZ_ROOT / 'build' / 'test-presentation'
        if not binary.is_file():
            self.skipTest('build/test-presentation not built')
        env = dict(
            os.environ,
            SHIRAZ_RENDERER='bogus',
            SHIRAZ_HOST_SDL_VIDEODRIVER='dummy',
        )
        proc = subprocess.run(
            [str(binary)],
            cwd=str(SHIRAZ_ROOT),
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=15.0,
        )
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn('SHIRAZ_RENDERER must be auto, gpu, or software', proc.stderr)

    @harness.tier(2)
    @harness.feature('F4')
    @harness.target('device')
    def test_f4_device_osmand_no_readback_fallback_in_logs(self) -> None:
        logs = device_probe.find_latest_session_logs('net.osmand.plus')
        if logs is None:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
            _device_launch_and_ready('net.osmand.plus')
            logs = device_probe.find_latest_session_logs('net.osmand.plus')
        self.assertIsNotNone(logs)
        assert logs is not None
        tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=400)
        self.assertNotRegex(tail, r'SHIRAZ_EGL_ZERO_COPY.*mode=readback')
        self.assertNotIn('consumer-unavailable', tail)


class TestTier2F5FrameStatsAndCliBoundary(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F5')
    @harness.target('host')
    def test_f5_frame_stats_unwritable_path_fails_cleanly(self) -> None:
        binary = SHIRAZ_ROOT / 'build' / 'test-presentation'
        if not binary.is_file():
            self.skipTest('build/test-presentation not built')
        with harness.TempWorkspace(prefix='t2-f5-fs-') as ws:
            bad_path = ws.root / 'missing_dir' / 'fs.txt'
            env = ws.env(
                {
                    'SHIRAZ_HOST_SDL_VIDEODRIVER': 'dummy',
                    'SHIRAZ_HOST_SDL_RENDER_DRIVER': 'software',
                    'SHIRAZ_AUDIO_DEVICE': 'null',
                    'SHIRAZ_FRAME_STATS': str(bad_path),
                }
            )
            env.pop('SDL_VIDEODRIVER', None)
            env.pop('SDL_RENDER_DRIVER', None)
            proc = subprocess.run(
                [str(binary)],
                cwd=str(SHIRAZ_ROOT),
                env=env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=15.0,
            )
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn('Cannot write SHIRAZ_FRAME_STATS', proc.stderr)

    @harness.tier(2)
    @harness.feature('F5')
    @harness.target('host')
    def test_f5_parse_frame_stats_rejects_malformed_rows(self) -> None:
        with self.assertRaises(ValueError):
            harness.parse_frame_stats(file_source='0 1 2.0\n')

    @harness.tier(2)
    @harness.feature('F5')
    @harness.target('host')
    def test_f5_run_cli_rejects_non_positive_timeout_and_non_ppm_snapshot(self) -> None:
        with harness.TempWorkspace(prefix='t2-f5-cli-') as ws:
            apk = harness.build_apk(ws.root / 'min.apk')
            t_res = harness.run_cli(['run', str(apk), '--timeout', '0'], env=ws.env())
            self.assertNotEqual(t_res.returncode, 0)
            self.assertIn('timeout must be positive', t_res.stderr)

            s_res = harness.run_cli(
                ['run', str(apk), '--snapshot', str(SHIRAZ_ROOT / 'build' / 'bad_snap.png')],
                env=ws.env(),
            )
            self.assertNotEqual(s_res.returncode, 0)
            self.assertIn('.ppm', s_res.stderr)

    @harness.tier(2)
    @harness.feature('F5')
    @harness.target('host')
    def test_f5_daemon_configure_rejects_zero_and_negative_scale(self) -> None:
        with harness.TempWorkspace(prefix='t2-f5-cfg-') as ws:
            with harness.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg') as d:
                r0 = d.request({'cmd': 'configure', 'scale': 0.0})
                r1 = d.request({'cmd': 'configure', 'scale': -1.5})
                self.assertFalse(r0['ok'])
                self.assertFalse(r1['ok'])
                self.assertIn('Scale must be a positive finite number', r0['error'])
                self.assertIn('Scale must be a positive finite number', r1['error'])

    @harness.tier(2)
    @harness.feature('F5')
    @harness.target('device')
    def test_f5_device_osmand_vmrss_and_pid_boundary_checks(self) -> None:
        with self.assertRaises(ValueError):
            device_probe.get_process_vmrss_kb(0)
        with self.assertRaises(ValueError):
            device_probe.get_process_vmrss_kb(-42)
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
            _device_launch_and_ready('net.osmand.plus')
            pid_proc = device_probe.ssh_run('pgrep -f net.osmand.plus | head -n 1')
            pid = int(pid_proc.stdout.strip())
            rss1 = device_probe.get_process_vmrss_kb(pid)
            client.swipe(0.5, 0.6, 0.3, 0.4, steps=10)
            time.sleep(0.3)
            rss2 = device_probe.get_process_vmrss_kb(pid)
            self.assertLess(abs(rss2 - rss1), 200000)


class TestTier2F6NavigationBoundaryAndNegative(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F6')
    @harness.target('host')
    def test_f6_no_animation_flag_skips_transition_frames(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f6.a01;\n'
                'import android.app.Activity;\n'
                'import android.content.Intent;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFFCCCCCC);\n'
                '    v.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View view) {\n'
                '        Intent i = new Intent(MainActivity.this, ChatActivity.class);\n'
                '        i.addFlags(Intent.FLAG_ACTIVITY_NO_ANIMATION);\n'
                '        startActivity(i);\n'
                '        overridePendingTransition(0, 0);\n'
                '      }\n'
                '    });\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
            'ChatActivity.java': (
                'package test.e2e.t2.f6.a01;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class ChatActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFF20E040);\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
        }
        with harness.TempWorkspace(prefix='t2-f6-noanim-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text('2 down 180 320\n3 up 180 320\n', encoding='utf-8')
            snap = ws.root / 'noanim.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f6.a01',
                java_src,
                frames=20,
                extra_activities=('.ChatActivity',),
                extra_env={
                    'SHIRAZ_TRACE_FRAMES': '1',
                    'SHIRAZ_INPUT_SCRIPT': str(script),
                    'SHIRAZ_PRESENT_SNAPSHOT': str(snap),
                },
            )
            self.assertEqual(res.returncode, 0, stderr)
            traces = harness.parse_trace_frames(stderr)
            self.assertTrue(traces['SHIRAZ_NAVIGATION'], stderr)
            self.assertTrue(
                traces['SHIRAZ_NAVIGATION'][0].get('disabled') is True
                or traces['SHIRAZ_NAVIGATION'][0].get('custom') == '[0, 0]',
                stderr,
            )
            self.assertEqual(traces['SHIRAZ_NAVIGATION_FRAME'], [])
            img = harness.load_image_rgba(snap)
            off = (320 * img.width + 180) * 4
            self.assertGreater(img.data[off + 1], 180)

    @harness.tier(2)
    @harness.feature('F6')
    @harness.target('host')
    def test_f6_double_tap_mid_transition_no_crash(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f6.a02;\n'
                'import android.app.Activity;\n'
                'import android.content.Intent;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFFCCCCCC);\n'
                '    v.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View view) {\n'
                '        startActivity(new Intent(MainActivity.this, ChatActivity.class));\n'
                '      }\n'
                '    });\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
            'ChatActivity.java': (
                'package test.e2e.t2.f6.a02;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class ChatActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFF4060F0);\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
        }
        with harness.TempWorkspace(prefix='t2-f6-dbl-') as ws:
            script = ws.root / 'dbl.txt'
            script.write_text(
                '2 down 180 320\n3 up 180 320\n8 down 180 320\n9 up 180 320\n',
                encoding='utf-8',
            )
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f6.a02',
                java_src,
                frames=90,
                extra_activities=('.ChatActivity',),
                extra_env={'SHIRAZ_TRACE_FRAMES': '1', 'SHIRAZ_INPUT_SCRIPT': str(script)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('SHIRAZ_NAV_TIMING phase=transition_done', stderr)
            self.assertNotIn('FATAL EXCEPTION', stderr)
            self.assertNotIn('IllegalStateException', stderr)

    @harness.tier(2)
    @harness.feature('F6')
    @harness.target('host')
    def test_f6_resize_mid_transition_applies_cleanly(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f6.a03;\n'
                'import android.app.Activity;\n'
                'import android.content.Intent;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFFCCCCCC);\n'
                '    v.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View view) {\n'
                '        startActivity(new Intent(MainActivity.this, ChatActivity.class));\n'
                '      }\n'
                '    });\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
            'ChatActivity.java': (
                'package test.e2e.t2.f6.a03;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class ChatActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFF10B070);\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
        }
        with harness.TempWorkspace(prefix='t2-f6-rsz-') as ws:
            script = ws.root / 'rsz.txt'
            script.write_text('2 down 180 320\n3 up 180 320\n4 resize 480 800\n', encoding='utf-8')
            snap = ws.root / 'resized.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f6.a03',
                java_src,
                frames=35,
                extra_activities=('.ChatActivity',),
                extra_env={
                    'SHIRAZ_TRACE_FRAMES': '1',
                    'SHIRAZ_INPUT_SCRIPT': str(script),
                    'SHIRAZ_PRESENT_SNAPSHOT': str(snap),
                },
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('SHIRAZ_RESIZE applied=480x800', stderr)
            img = harness.load_image_rgba(snap)
            self.assertEqual((img.width, img.height), (480, 800))
            self.assertTrue(harness.is_region_non_black(img))

    @harness.tier(2)
    @harness.feature('F6')
    @harness.target('host')
    def test_f6_malformed_input_script_rejected_cleanly(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f6.a04;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    setContentView(new View(this));\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f6-bad-') as ws:
            bad = ws.root / 'bad_script.txt'
            bad.write_text('10 down 100 100\n5 up 100 100\n', encoding='utf-8')
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f6.a04',
                java_src,
                frames=10,
                extra_env={'SHIRAZ_INPUT_SCRIPT': str(bad)},
            )
            self.assertNotEqual(res.returncode, 0)
            self.assertIn('Invalid input replay', stderr + res.stderr)

    @harness.tier(2)
    @harness.feature('F6')
    @harness.target('device')
    def test_f6_device_delta_rapid_chat_open_back_open_healthy(self) -> None:
        with harness.TempWorkspace(prefix='t2-f6-dev-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                client.tap(0.5, 0.28)
                time.sleep(0.25)
                client.tap(0.08, 0.07)
                time.sleep(0.25)
                client.tap(0.5, 0.38)
                time.sleep(0.25)
                client.screenshot(ws.root / 'second.png')
                st = device_probe.daemon_status()
                self.assertIn('chat.delta', st.get('running_packages', []))
                logs = device_probe.find_latest_session_logs('chat.delta')
                if logs:
                    tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                    self.assertNotIn('FATAL EXCEPTION', tail)
                    self.assertNotIn('ANR', tail)


class TestTier2F7ImageCropExifNegativeAndBoundary(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F7')
    @harness.target('host')
    def test_f7_imagedecoder_out_of_bounds_and_inverted_crop_rejected(self) -> None:
        png = harness.build_png_rgba(50, 50, b'\xff\x00\x00\xff' * (50 * 50))
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f7.a01;\n'
                'import android.app.Activity;\n'
                'import android.graphics.*;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    int rejected = 0;\n'
                '    Rect[] badRects = { new Rect(10, 10, 200, 200), new Rect(20, 20, 10, 10) };\n'
                '    for (final Rect r : badRects) {\n'
                '      try {\n'
                '        ImageDecoder.Source s = '
                'ImageDecoder.createSource(getAssets(), "sq.png");\n'
                '        ImageDecoder.decodeBitmap(\n'
                '          s, new ImageDecoder.OnHeaderDecodedListener() {\n'
                '          public void onHeaderDecoded(ImageDecoder d, ImageDecoder.ImageInfo i, '
                'ImageDecoder.Source src) {\n'
                '            d.setTargetSize(50, 50);\n'
                '            d.setCrop(r);\n'
                '          }\n'
                '        });\n'
                '      } catch (IllegalStateException expected) { rejected++; }\n'
                '        catch (Exception e) { throw new RuntimeException(e); }\n'
                '    }\n'
                '    if (rejected == 2) System.out.println("CROP_BOUNDS_REJECTED_OK");\n'
                '    setContentView(new View(this));\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f7-crp-') as ws:
            res, stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f7.a01',
                java_src,
                frames=4,
                extra_files={'assets/sq.png': png},
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('CROP_BOUNDS_REJECTED_OK', stdout)

    @harness.tier(2)
    @harness.feature('F7')
    @harness.target('host')
    def test_f7_imagedecoder_unpremultiplied_alpha_boundary(self) -> None:
        # Unpremultiplied RGB (200, 100, 50) at alpha=128
        png = harness.build_png_rgba(16, 16, bytes((200, 100, 50, 128)) * (16 * 16))
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f7.a02;\n'
                'import android.app.Activity;\n'
                'import android.graphics.*;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    try {\n'
                '      ImageDecoder.Source s = '
                'ImageDecoder.createSource(getAssets(), "semi.png");\n'
                '      Bitmap bmp = ImageDecoder.decodeBitmap(\n'
                '        s, new ImageDecoder.OnHeaderDecodedListener() {\n'
                '        public void onHeaderDecoded(ImageDecoder d, ImageDecoder.ImageInfo i, '
                'ImageDecoder.Source src) {\n'
                '          d.setUnpremultipliedRequired(true);\n'
                '        }\n'
                '      });\n'
                '      int p = bmp.getPixel(4, 4);\n'
                '      System.out.println("UNPREMUL_OK pre=" + bmp.isPremultiplied() + '
                '" r=" + Color.red(p));\n'
                '    } catch (UnsupportedOperationException e) {\n'
                '      System.out.println("UNPREMUL_UNSUPPORTED");\n'
                '    } catch (Exception e) { throw new RuntimeException(e); }\n'
                '    setContentView(new View(this));\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f7-unp-') as ws:
            res, stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f7.a02',
                java_src,
                frames=4,
                extra_files={'assets/semi.png': png},
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('UNPREMUL_OK pre=false r=200', stdout)

    @harness.tier(2)
    @harness.feature('F7')
    @harness.target('host')
    def test_f7_imagedecoder_exif_orientations_3_8_2_and_corrupt_app1(self) -> None:
        # 32x16 (4x2 blocks): left half red, right half green
        blocks = [
            (240, 20, 20),
            (240, 20, 20),
            (20, 240, 20),
            (20, 240, 20),
            (240, 20, 20),
            (240, 20, 20),
            (20, 240, 20),
            (20, 240, 20),
        ]
        j3 = _build_baseline_jpeg(4, 2, blocks, orientation=3)  # 180 -> left green, right red
        j8 = _build_baseline_jpeg(4, 2, blocks, orientation=8)  # 270 CW -> 16x32
        j2 = _build_baseline_jpeg(4, 2, blocks, orientation=2)  # flip H -> left green, right red
        jbad = _build_baseline_jpeg(4, 2, blocks, corrupt_exif=True)
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f7.a03;\n'
                'import android.app.Activity;\n'
                'import android.graphics.*;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  private String check(String name) throws Exception {\n'
                '    ImageDecoder.Source s = ImageDecoder.createSource(getAssets(), name);\n'
                '    Bitmap b = ImageDecoder.decodeBitmap(s);\n'
                '    int tl = b.getPixel(4, 4);\n'
                '    int br = b.getPixel(b.getWidth() - 4, b.getHeight() - 4);\n'
                '    return b.getWidth() + "x" + b.getHeight() + ":" + '
                'Color.red(tl) + "," + Color.green(tl) + ":" + '
                'Color.red(br) + "," + Color.green(br);\n'
                '  }\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    try {\n'
                '      System.out.println("O3=" + check("o3.jpg"));\n'
                '      System.out.println("O8=" + check("o8.jpg"));\n'
                '      System.out.println("O2=" + check("o2.jpg"));\n'
                '      System.out.println("OBAD=" + check("obad.jpg"));\n'
                '    } catch (Exception e) { throw new RuntimeException(e); }\n'
                '    setContentView(new View(this));\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f7-exf-') as ws:
            res, stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f7.a03',
                java_src,
                frames=4,
                extra_files={
                    'assets/o3.jpg': j3,
                    'assets/o8.jpg': j8,
                    'assets/o2.jpg': j2,
                    'assets/obad.jpg': jbad,
                },
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('O8=16x32:', stdout)
            m3 = re.search(r'O3=32x16:(\d+),(\d+):(\d+),(\d+)', stdout)
            self.assertIsNotNone(m3, stdout)
            assert m3 is not None
            self.assertGreater(int(m3.group(2)), int(m3.group(1)))
            self.assertGreater(int(m3.group(3)), int(m3.group(4)))
            m2 = re.search(r'O2=32x16:(\d+),(\d+):(\d+),(\d+)', stdout)
            self.assertIsNotNone(m2, stdout)
            assert m2 is not None
            self.assertGreater(int(m2.group(2)), int(m2.group(1)))
            self.assertIn('OBAD=32x16:', stdout)

    @harness.tier(2)
    @harness.feature('F7')
    @harness.target('host')
    def test_f7_corrupt_png_truncated_jpeg_and_empty_bytes_no_crash(self) -> None:
        bad_png = bytearray(harness.build_png_rgba(8, 8, b'\x10\x20\x30\xff' * 64))
        bad_png[-1] ^= 0xFF
        trunc_jpg = b'\xff\xd8\xff\xe0\x00\x10JFIF'
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f7.a04;\n'
                'import android.app.Activity;\n'
                'import android.graphics.*;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import java.nio.ByteBuffer;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    int caught = 0;\n'
                '    String[] assets = {"bad.png", "trunc.jpg"};\n'
                '    for (String name : assets) {\n'
                '      try {\n'
                '        ImageDecoder.decodeBitmap(ImageDecoder.createSource(getAssets(), name));\n'
                '      } catch (ImageDecoder.DecodeException ok) { caught++; }\n'
                '        catch (Exception e) { throw new RuntimeException(e); }\n'
                '    }\n'
                '    try {\n'
                '      ImageDecoder.decodeBitmap(\n'
                '        ImageDecoder.createSource(ByteBuffer.wrap(new byte[0])));\n'
                '    } catch (ImageDecoder.DecodeException ok) { caught++; }\n'
                '      catch (Exception e) { throw new RuntimeException(e); }\n'
                '    Bitmap nullBmp = BitmapFactory.decodeByteArray(new byte[0], 0, 0);\n'
                '    if (caught == 3 && nullBmp == null) {\n'
                '      System.out.println("CORRUPT_DECODE_GUARD_OK");\n'
                '    }\n'
                '    setContentView(new View(this));\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f7-cor-') as ws:
            res, stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f7.a04',
                java_src,
                frames=4,
                extra_files={'assets/bad.png': bytes(bad_png), 'assets/trunc.jpg': trunc_jpg},
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('CORRUPT_DECODE_GUARD_OK', stdout)

    @harness.tier(2)
    @harness.feature('F7')
    @harness.target('device')
    def test_f7_device_delta_fullscreen_image_viewer_open_and_close(self) -> None:
        with harness.TempWorkspace(prefix='t2-f7-dev-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                _, _, chat_bytes = client.screenshot(ws.root / 'chat.png')
                client.tap(0.5, 0.55)
                time.sleep(0.4)
                _, _, viewer_bytes = client.screenshot(ws.root / 'viewer.png')
                viewer_img = harness.parse_png_rgba(viewer_bytes)
                self.assertTrue(harness.is_region_non_black(viewer_img))
                self.assertGreater(harness.image_variance(viewer_img), 10.0)
                diff = harness.compare_images(harness.parse_png_rgba(chat_bytes), viewer_img)
                self.assertGreater(diff['changed_ratio'], 0.10)
                client.tap(0.08, 0.07)
                time.sleep(0.3)
                logs = device_probe.find_latest_session_logs('chat.delta')
                if logs:
                    tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                    self.assertNotIn('DecodeException', tail)


class TestTier2F8PopupDialogBoundaryAndNegative(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F8')
    @harness.target('host')
    def test_f8_zero_duration_scale_opens_popup_and_dialog_without_hang(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f8.a01;\n'
                'import android.app.Activity;\n'
                'import android.app.Dialog;\n'
                'import android.graphics.Color;\n'
                'import android.graphics.drawable.ColorDrawable;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.FrameLayout;\n'
                'import android.widget.PopupWindow;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    final View anchor = new View(this);\n'
                '    anchor.setBackgroundColor(Color.WHITE);\n'
                '    anchor.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        Dialog d = new Dialog(MainActivity.this);\n'
                '        if (d.getWindow() != null) d.getWindow().setWindowAnimations(0);\n'
                '        View body = new View(MainActivity.this);\n'
                '        body.setBackgroundColor(0xFF1E88E5);\n'
                '        body.setLayoutParams(new FrameLayout.LayoutParams(200, 120));\n'
                '        d.setContentView(body);\n'
                '        d.show();\n'
                '        View pView = new View(MainActivity.this);\n'
                '        pView.setBackgroundColor(0xFFE53935);\n'
                '        PopupWindow pw = new PopupWindow(pView, 120, 80, false);\n'
                '        pw.setAnimationStyle(0);\n'
                '        pw.setBackgroundDrawable(new ColorDrawable(0xFFE53935));\n'
                '        pw.showAsDropDown(anchor, 20, 20);\n'
                '      }\n'
                '    });\n'
                '    setContentView(anchor);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f8-zero-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text('3 down 180 320\n4 up 180 320\n', encoding='utf-8')
            snap = ws.root / 'zero_anim.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f8.a01',
                java_src,
                frames=15,
                extra_env={
                    'SHIRAZ_TRACE_FRAMES': '1',
                    'SHIRAZ_INPUT_SCRIPT': str(script),
                    'SHIRAZ_PRESENT_SNAPSHOT': str(snap),
                },
            )
            self.assertEqual(res.returncode, 0, stderr)
            img = harness.load_image_rgba(snap)
            self.assertTrue(harness.is_region_non_black(img))

    @harness.tier(2)
    @harness.feature('F8')
    @harness.target('host')
    def test_f8_dismiss_dialog_mid_entrance_clears_dim_cleanly(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f8.a02;\n'
                'import android.app.Activity;\n'
                'import android.app.Dialog;\n'
                'import android.os.Bundle;\n'
                'import android.os.Handler;\n'
                'import android.os.Looper;\n'
                'import android.view.View;\n'
                'import android.widget.FrameLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View root = new View(this);\n'
                '    root.setBackgroundColor(0xFF10C850);\n'
                '    root.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        final Dialog d = new Dialog(MainActivity.this);\n'
                '        View body = new View(MainActivity.this);\n'
                '        body.setBackgroundColor(0xFF0000FF);\n'
                '        body.setLayoutParams(new FrameLayout.LayoutParams(200, 140));\n'
                '        d.setContentView(body);\n'
                '        d.show();\n'
                '        new Handler(Looper.getMainLooper()).postDelayed(new Runnable() {\n'
                '          public void run() { d.dismiss(); }\n'
                '        }, 50);\n'
                '      }\n'
                '    });\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f8-dis-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text('2 down 180 320\n3 up 180 320\n', encoding='utf-8')
            snap = ws.root / 'dismissed.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f8.a02',
                java_src,
                frames=25,
                extra_env={
                    'SHIRAZ_INPUT_SCRIPT': str(script),
                    'SHIRAZ_PRESENT_SNAPSHOT': str(snap),
                },
            )
            self.assertEqual(res.returncode, 0, stderr)
            img = harness.load_image_rgba(snap)
            off = (320 * img.width + 180) * 4
            r, g, b = img.data[off], img.data[off + 1], img.data[off + 2]
            self.assertGreater(g, 170)
            self.assertLess(r, 40)
            self.assertLess(b, 110)

    @harness.tier(2)
    @harness.feature('F8')
    @harness.target('host')
    def test_f8_oversized_popup_clipped_within_viewport(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f8.a03;\n'
                'import android.app.Activity;\n'
                'import android.graphics.Color;\n'
                'import android.graphics.drawable.ColorDrawable;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.FrameLayout;\n'
                'import android.widget.PopupWindow;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    FrameLayout root = new FrameLayout(this);\n'
                '    root.setBackgroundColor(Color.WHITE);\n'
                '    final View anchor = new View(this);\n'
                '    FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(20, 20);\n'
                '    lp.leftMargin = 340; lp.topMargin = 600;\n'
                '    root.addView(anchor, lp);\n'
                '    root.post(new Runnable() {\n'
                '      public void run() {\n'
                '        View content = new View(MainActivity.this);\n'
                '        content.setBackgroundColor(0xFF455A64);\n'
                '        PopupWindow pw = new PopupWindow(content, 400, 700, true);\n'
                '        pw.setClippingEnabled(true);\n'
                '        pw.setBackgroundDrawable(new ColorDrawable(0xFF455A64));\n'
                '        pw.showAsDropDown(anchor);\n'
                '      }\n'
                '    });\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f8-ovsz-') as ws:
            snap = ws.root / 'clipped.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f8.a03',
                java_src,
                frames=10,
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            img = harness.load_image_rgba(snap)
            self.assertEqual((img.width, img.height), (360, 640))

    @harness.tier(2)
    @harness.feature('F8')
    @harness.target('host')
    def test_f8_detached_anchor_and_negative_popup_width_rejected(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f8.a04;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.PopupWindow;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    int guarded = 0;\n'
                '    try {\n'
                '      PopupWindow p = new PopupWindow(new View(this), 100, 100);\n'
                '      p.showAsDropDown(new View(this));\n'
                '    } catch (IllegalStateException ok) { guarded++; }\n'
                '    try {\n'
                '      new PopupWindow(100, 100).setWidth(-5);\n'
                '    } catch (IllegalArgumentException ok) { guarded++; }\n'
                '    if (guarded == 2) System.out.println("POPUP_GUARD_OK");\n'
                '    setContentView(new View(this));\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f8-grd-') as ws:
            res, stdout, stderr = _run_synthetic_apk(
                self, ws, 'test.e2e.t2.f8.a04', java_src, frames=4
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('POPUP_GUARD_OK', stdout)

    @harness.tier(2)
    @harness.feature('F8')
    @harness.target('device')
    def test_f8_device_delta_menu_and_modal_dismiss_restores_baseline(self) -> None:
        with harness.TempWorkspace(prefix='t2-f8-dev-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                _, _, b_bytes = client.screenshot(ws.root / 'before.png')
                client.tap(0.93, 0.07)
                time.sleep(0.25)
                client.tap(0.2, 0.5)
                time.sleep(0.3)
                _, _, a_bytes = client.screenshot(ws.root / 'after.png')
                diff = harness.compare_images(
                    harness.parse_png_rgba(b_bytes),
                    harness.parse_png_rgba(a_bytes),
                    region=(0, 120, 1080, 2000),
                )
                self.assertLess(diff['changed_ratio'], 0.05)


class TestTier2F9ShadowBoundaryAndNegative(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F9')
    @harness.target('host')
    def test_f9_zero_elevation_produces_no_phantom_shadow(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f9.a01;\n'
                'import android.app.Activity;\n'
                'import android.graphics.Color;\n'
                'import android.graphics.drawable.GradientDrawable;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.FrameLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    FrameLayout root = new FrameLayout(this);\n'
                '    root.setBackgroundColor(0xFFF4F4F4);\n'
                '    View card = new View(this);\n'
                '    GradientDrawable gd = new GradientDrawable();\n'
                '    gd.setColor(Color.WHITE); gd.setCornerRadius(24f);\n'
                '    card.setBackground(gd);\n'
                '    card.setElevation(0f);\n'
                '    FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(200, 120);\n'
                '    lp.leftMargin = 80; lp.topMargin = 260;\n'
                '    root.addView(card, lp);\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f9-z0-') as ws:
            snap = ws.root / 'zero_elev.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f9.a01',
                java_src,
                frames=6,
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            halo = harness.check_shadow_halo(harness.load_image_rgba(snap), (80, 260, 200, 120))
            self.assertFalse(halo['has_halo'], halo)
            self.assertLessEqual(halo['darkening_delta'], 1.0)

    @harness.tier(2)
    @harness.feature('F9')
    @harness.target('host')
    def test_f9_transparent_view_with_elevation_no_black_fill(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f9.a02;\n'
                'import android.app.Activity;\n'
                'import android.graphics.Color;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.FrameLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    FrameLayout root = new FrameLayout(this);\n'
                '    root.setBackgroundColor(0xFFF4F4F4);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(Color.TRANSPARENT);\n'
                '    v.setElevation(24f);\n'
                '    FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(200, 120);\n'
                '    lp.leftMargin = 80; lp.topMargin = 260;\n'
                '    root.addView(v, lp);\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f9-trn-') as ws:
            snap = ws.root / 'trans.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f9.a02',
                java_src,
                frames=6,
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            img = harness.load_image_rgba(snap)
            center = harness.non_black_stats(img, region=(120, 290, 120, 60))
            self.assertGreater(center['mean_luma'], 220.0)

    @harness.tier(2)
    @harness.feature('F9')
    @harness.target('host')
    def test_f9_extreme_elevation_pill_no_gpu_or_skia_crash(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f9.a03;\n'
                'import android.app.Activity;\n'
                'import android.graphics.Color;\n'
                'import android.graphics.drawable.GradientDrawable;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.FrameLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    FrameLayout root = new FrameLayout(this);\n'
                '    root.setBackgroundColor(0xFFF4F4F4);\n'
                '    View pill = new View(this);\n'
                '    GradientDrawable gd = new GradientDrawable();\n'
                '    gd.setColor(Color.WHITE); gd.setCornerRadius(60f);\n'
                '    pill.setBackground(gd);\n'
                '    pill.setElevation(128f);\n'
                '    FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(120, 120);\n'
                '    lp.leftMargin = 120; lp.topMargin = 260;\n'
                '    root.addView(pill, lp);\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f9-ext-') as ws:
            snap = ws.root / 'pill.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f9.a03',
                java_src,
                frames=6,
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            halo = harness.check_shadow_halo(
                harness.load_image_rgba(snap), (120, 260, 120, 120), band_px=40
            )
            self.assertTrue(halo['has_halo'], halo)

    @harness.tier(2)
    @harness.feature('F9')
    @harness.target('host')
    def test_f9_negative_corner_radius_and_nan_elevation_rejected(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f9.a04;\n'
                'import android.app.Activity;\n'
                'import android.graphics.drawable.GradientDrawable;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    int guarded = 0;\n'
                '    try { new GradientDrawable().setCornerRadius(-5f); }\n'
                '    catch (IllegalArgumentException ok) { guarded++; }\n'
                '    try { new View(this).setElevation(Float.NaN); }\n'
                '    catch (IllegalArgumentException ok) { guarded++; }\n'
                '    View neg = new View(this);\n'
                '    neg.setElevation(-1f);\n'
                '    if (guarded == 2 && neg.getZ() <= 0f) {\n'
                '      System.out.println("SHADOW_BOUNDARY_OK");\n'
                '    }\n'
                '    setContentView(new View(this));\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f9-bnd-') as ws:
            res, stdout, stderr = _run_synthetic_apk(
                self, ws, 'test.e2e.t2.f9.a04', java_src, frames=4
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('SHADOW_BOUNDARY_OK', stdout)

    @harness.tier(2)
    @harness.feature('F9')
    @harness.target('device')
    def test_f9_device_delta_create_profile_shadow_stable_with_osk(self) -> None:
        with harness.TempWorkspace(prefix='t2-f9-dev-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                _device_open_delta_create_profile(client)
                client.tap(0.5, 0.34)
                time.sleep(0.3)
                _, _, png_bytes = client.screenshot(ws.root / 'shifted.png')
                img = harness.parse_png_rgba(png_bytes)
                bbox = _delta_profile_card_bbox(img, with_osk=True)
                halo = harness.check_shadow_halo(img, bbox)
                self.assertTrue(halo['has_halo'], halo)
                self.assertGreater(halo['darkening_delta'], 1.0, halo)
                self.assertLess(halo['lr_asymmetry'], 5.0, halo)


class TestTier2F10SearchKeyboardBoundaryAndNegative(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F10')
    @harness.target('host')
    def test_f10_transient_focus_bounce_preserves_searchview_input(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f10.a01;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.widget.LinearLayout;\n'
                'import android.widget.SearchView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    SearchView sv = new SearchView(this);\n'
                '    sv.setIconified(false);\n'
                '    sv.setOnQueryTextListener(new SearchView.OnQueryTextListener() {\n'
                '      public boolean onQueryTextSubmit(String q) { return true; }\n'
                '      public boolean onQueryTextChange(String q) {\n'
                '        System.out.println("BOUNCE_QUERY:" + q);\n'
                '        return true;\n'
                '      }\n'
                '    });\n'
                '    root.addView(sv, new LinearLayout.LayoutParams(-1, 120));\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f10-bnc-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('down 180 20\nup 180 20\n', encoding='utf-8')
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t2.f10.a01', java_src)
            proc = harness.popen_cli(
                [
                    'run',
                    str(apk),
                    '--no-sandbox',
                    '--width',
                    '360',
                    '--height',
                    '640',
                    '--frames',
                    '90',
                    '--timeout',
                    '30',
                ],
                env=_headless_env(ws, {'SHIRAZ_LIVE_INPUT': str(live), 'SHIRAZ_TRACE_INPUT': '1'}),
            )
            err_log = SHIRAZ_ROOT / 'build' / 'runs' / sha / 'stderr.log'
            w_dead = time.monotonic() + 10.0
            while time.monotonic() < w_dead and proc.poll() is None:
                if err_log.is_file() and 'SHIRAZ_WINDOW' in err_log.read_text(errors='ignore'):
                    break
                time.sleep(0.02)
            time.sleep(0.1)
            with live.open('a', encoding='utf-8') as fh:
                fh.write('focus 0\nfocus 1\ntext "ok"\n')
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('BOUNCE_QUERY:ok', stdout)

    @harness.tier(2)
    @harness.feature('F10')
    @harness.target('host')
    def test_f10_hide_soft_input_and_escape_dismiss_cleanly(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f10.a02;\n'
                'import android.app.Activity;\n'
                'import android.content.Context;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.view.inputmethod.InputMethodManager;\n'
                'import android.widget.Button;\n'
                'import android.widget.LinearLayout;\n'
                'import android.widget.SearchView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    root.setOrientation(LinearLayout.VERTICAL);\n'
                '    final SearchView sv = new SearchView(this);\n'
                '    sv.setIconified(false);\n'
                '    root.addView(sv, new LinearLayout.LayoutParams(-1, 120));\n'
                '    Button close = new Button(this);\n'
                '    close.setText("Close");\n'
                '    close.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        InputMethodManager imm = (InputMethodManager)\n'
                '          getSystemService(Context.INPUT_METHOD_SERVICE);\n'
                '        imm.hideSoftInputFromWindow(sv.getWindowToken(), 0);\n'
                '        System.out.println("HIDE_CALLED");\n'
                '      }\n'
                '    });\n'
                '    root.addView(close, new LinearLayout.LayoutParams(-1, 120));\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f10-hide-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text(
                '2 down 180 60\n3 up 180 60\n6 down 180 180\n7 up 180 180\n',
                encoding='utf-8',
            )
            res, stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f10.a02',
                java_src,
                frames=20,
                extra_env={'SHIRAZ_TRACE_INPUT': '1', 'SHIRAZ_INPUT_SCRIPT': str(script)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('HIDE_CALLED', stdout)
            self.assertIn('SHIRAZ_IME_REQUEST action=hide', stderr)

    @harness.tier(2)
    @harness.feature('F10')
    @harness.target('host')
    def test_f10_imm_show_soft_input_rejects_detached_and_unfocusable(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f10.a03;\n'
                'import android.app.Activity;\n'
                'import android.content.Context;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.view.inputmethod.InputMethodManager;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View attachedUnfocusable = new View(this);\n'
                '    attachedUnfocusable.setFocusable(false);\n'
                '    setContentView(attachedUnfocusable);\n'
                '    InputMethodManager imm = (InputMethodManager)\n'
                '      getSystemService(Context.INPUT_METHOD_SERVICE);\n'
                '    boolean r1 = imm.showSoftInput(new View(this), 0);\n'
                '    boolean r2 = imm.showSoftInput(attachedUnfocusable, 0);\n'
                '    if (!r1 && !r2) System.out.println("IMM_INVALID_VIEW_OK");\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f10-inv-') as ws:
            res, stdout, stderr = _run_synthetic_apk(
                self, ws, 'test.e2e.t2.f10.a03', java_src, frames=4
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('IMM_INVALID_VIEW_OK', stdout)

    @harness.tier(2)
    @harness.feature('F10')
    @harness.target('host')
    def test_f10_rapid_searchview_toggle_leaves_ime_active(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f10.a04;\n'
                'import android.app.Activity;\n'
                'import android.content.Context;\n'
                'import android.os.Bundle;\n'
                'import android.view.inputmethod.InputMethodManager;\n'
                'import android.widget.LinearLayout;\n'
                'import android.widget.SearchView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    final SearchView sv = new SearchView(this);\n'
                '    root.addView(sv, new LinearLayout.LayoutParams(-1, 120));\n'
                '    setContentView(root);\n'
                '    sv.postDelayed(new Runnable() {\n'
                '      public void run() {\n'
                '        sv.setIconified(false);\n'
                '        sv.setIconified(true);\n'
                '        sv.setIconified(false);\n'
                '        sv.requestFocus();\n'
                '        InputMethodManager imm = (InputMethodManager)\n'
                '          getSystemService(Context.INPUT_METHOD_SERVICE);\n'
                '        if (imm.isAcceptingText()) System.out.println("TOGGLE_ACTIVE_OK");\n'
                '      }\n'
                '    }, 60);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f10-tog-') as ws:
            res, stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t2.f10.a04',
                java_src,
                frames=20,
                extra_env={'SHIRAZ_TRACE_INPUT': '1'},
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('TOGGLE_ACTIVE_OK', stdout)
            self.assertIn('SHIRAZ_IME_REQUEST action=show attached=true focused=true', stderr)

    @harness.tier(2)
    @harness.feature('F10')
    @harness.target('device')
    def test_f10_device_delta_search_dismiss_and_reopen_persists(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
            _device_launch_and_ready('chat.delta')
            client.tap(0.84, 0.07)
            time.sleep(0.5)
            self.assertTrue(bool(client.status().get('keyboard_visible')))
            client.tap(0.08, 0.07)
            time.sleep(0.5)
            self.assertFalse(bool(client.status().get('keyboard_visible')))
            client.tap(0.84, 0.07)
            samples: List[bool] = []
            deadline = time.monotonic() + 2.5
            while time.monotonic() < deadline:
                samples.append(bool(client.status().get('keyboard_visible')))
                time.sleep(0.25)
            self.assertTrue(any(samples))
            first_true = samples.index(True)
            self.assertTrue(all(samples[first_true:]))


class TestTier2F11TextInputBoundaryAndNegative(unittest.TestCase):
    @harness.tier(2)
    @harness.feature('F11')
    @harness.target('host')
    def test_f11_edittext_multibyte_utf8_and_emoji_roundtrip(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f11.a01;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.widget.EditText;\n'
                'import android.widget.LinearLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    final EditText et = new EditText(this);\n'
                '    et.setSingleLine(true);\n'
                '    root.addView(et, new LinearLayout.LayoutParams(-1, 140));\n'
                '    setContentView(root);\n'
                '    et.postDelayed(new Runnable() {\n'
                '      public void run() {\n'
                '        System.out.println("UTF8=" + et.getText().toString());\n'
                '      }\n'
                '    }, 300);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f11-utf-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('down 180 70\nup 180 70\n', encoding='utf-8')
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t2.f11.a01', java_src)
            proc = harness.popen_cli(
                [
                    'run',
                    str(apk),
                    '--no-sandbox',
                    '--width',
                    '360',
                    '--height',
                    '640',
                    '--frames',
                    '35',
                    '--timeout',
                    '30',
                ],
                env=_headless_env(ws, {'SHIRAZ_LIVE_INPUT': str(live)}),
            )
            _wait_for_window_ready(sha, proc)
            with live.open('a', encoding='utf-8') as fh:
                fh.write('text "café ✓"\ntext " 🚀"\n')
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('UTF8=café ✓ 🚀', stdout)

    @harness.tier(2)
    @harness.feature('F11')
    @harness.target('host')
    def test_f11_empty_edittext_backspace_and_enter_no_crash(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f11.a02;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.widget.EditText;\n'
                'import android.widget.LinearLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    final EditText et = new EditText(this);\n'
                '    et.setSingleLine(true);\n'
                '    root.addView(et, new LinearLayout.LayoutParams(-1, 140));\n'
                '    setContentView(root);\n'
                '    et.postDelayed(new Runnable() {\n'
                '      public void run() {\n'
                '        System.out.println("EMPTY_LEN=" + et.getText().length());\n'
                '      }\n'
                '    }, 250);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f11-emp-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('down 180 70\nup 180 70\n', encoding='utf-8')
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t2.f11.a02', java_src)
            proc = harness.popen_cli(
                [
                    'run',
                    str(apk),
                    '--no-sandbox',
                    '--width',
                    '360',
                    '--height',
                    '640',
                    '--frames',
                    '30',
                    '--timeout',
                    '30',
                ],
                env=_headless_env(ws, {'SHIRAZ_LIVE_INPUT': str(live)}),
            )
            _wait_for_window_ready(sha, proc)
            with live.open('a', encoding='utf-8') as fh:
                fh.write(
                    'keydown "Backspace"\nkeyup "Backspace"\nkeydown "Return"\nkeyup "Return"\n'
                )
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('EMPTY_LEN=0', stdout)
            self.assertNotIn('IndexOutOfBoundsException', stderr)

    @harness.tier(2)
    @harness.feature('F11')
    @harness.target('host')
    def test_f11_disabled_and_type_null_edittext_ignore_text(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f11.a03;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.text.InputType;\n'
                'import android.view.inputmethod.EditorInfo;\n'
                'import android.widget.EditText;\n'
                'import android.widget.LinearLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    root.setOrientation(LinearLayout.VERTICAL);\n'
                '    final EditText dis = new EditText(this);\n'
                '    dis.setEnabled(false);\n'
                '    final EditText nil = new EditText(this);\n'
                '    nil.setInputType(InputType.TYPE_NULL);\n'
                '    root.addView(dis, new LinearLayout.LayoutParams(-1, 140));\n'
                '    root.addView(nil, new LinearLayout.LayoutParams(-1, 140));\n'
                '    setContentView(root);\n'
                '    final boolean nullIc =\n'
                '      nil.onCreateInputConnection(new EditorInfo()) == null;\n'
                '    nil.postDelayed(new Runnable() {\n'
                '      public void run() {\n'
                '        System.out.println("NULL_IC=" + nullIc + " D=" + dis.getText() + '
                '" N=" + nil.getText());\n'
                '      }\n'
                '    }, 250);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f11-dis-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('down 180 70\nup 180 70\ndown 180 210\nup 180 210\n', encoding='utf-8')
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t2.f11.a03', java_src)
            proc = harness.popen_cli(
                [
                    'run',
                    str(apk),
                    '--no-sandbox',
                    '--width',
                    '360',
                    '--height',
                    '640',
                    '--frames',
                    '30',
                    '--timeout',
                    '30',
                ],
                env=_headless_env(ws, {'SHIRAZ_LIVE_INPUT': str(live)}),
            )
            _wait_for_window_ready(sha, proc)
            with live.open('a', encoding='utf-8') as fh:
                fh.write('text "blocked"\n')
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('NULL_IC=true D= N=', stdout)

    @harness.tier(2)
    @harness.feature('F11')
    @harness.target('host')
    def test_f11_unfocused_text_ignored_until_edittext_tapped(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t2.f11.a04;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.EditText;\n'
                'import android.widget.LinearLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    root.setOrientation(LinearLayout.VERTICAL);\n'
                '    View blocker = new View(this);\n'
                '    blocker.setFocusableInTouchMode(true);\n'
                '    root.addView(blocker, new LinearLayout.LayoutParams(-1, 200));\n'
                '    final EditText et = new EditText(this);\n'
                '    et.setSingleLine(true);\n'
                '    root.addView(et, new LinearLayout.LayoutParams(-1, 140));\n'
                '    setContentView(root);\n'
                '    blocker.requestFocus();\n'
                '    et.postDelayed(new Runnable() {\n'
                '      public void run() {\n'
                '        System.out.println("FOCUSED_ONLY=" + et.getText().toString());\n'
                '      }\n'
                '    }, 350);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t2-f11-unf-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('', encoding='utf-8')
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t2.f11.a04', java_src)
            proc = harness.popen_cli(
                [
                    'run',
                    str(apk),
                    '--no-sandbox',
                    '--width',
                    '360',
                    '--height',
                    '640',
                    '--frames',
                    '40',
                    '--timeout',
                    '30',
                ],
                env=_headless_env(ws, {'SHIRAZ_LIVE_INPUT': str(live)}),
            )
            _wait_for_window_ready(sha, proc)
            with live.open('a', encoding='utf-8') as fh:
                fh.write('text "early"\ndown 180 270\nup 180 270\ntext "focused"\n')
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('FOCUSED_ONLY=focused', stdout)

    @harness.tier(2)
    @harness.feature('F11')
    @harness.target('device')
    def test_f11_device_delta_saved_messages_backspace_and_error_free(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
            _device_launch_and_ready('chat.delta')
            client.tap(0.5, 0.28)
            time.sleep(0.35)
            client.tap(0.45, 0.94)
            time.sleep(0.3)
            client.tap(0.5, 0.72)
            time.sleep(0.1)
            client.tap(0.92, 0.85)
            time.sleep(0.1)
            client.tap(0.5, 0.72)
            time.sleep(0.1)
            client.tap(0.92, 0.56)
            time.sleep(0.3)
            st = device_probe.daemon_status()
            self.assertIn('chat.delta', st.get('running_packages', []))
            logs = device_probe.find_latest_session_logs('chat.delta')
            if logs:
                tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=250)
                for bad_re in (
                    r'FATAL EXCEPTION',
                    r'NullPointerException',
                    r'IndexOutOfBoundsException',
                    r'InputConnection.*Exception',
                    r'shirazCommitText.*error',
                ):
                    self.assertNotRegex(tail, bad_re)
