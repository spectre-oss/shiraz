# SPDX-License-Identifier: GPL-3.0-only
"""Tier 1 E2E acceptance tests for F1-F11: Deployment, OsmAnd~ & Delta Chat."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import stat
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

SHIRAZ_ROOT = harness.SHIRAZ_ROOT
ANDROID_JAR = SHIRAZ_ROOT / '.deps' / 'android-sdk' / 'android.jar'
APKSIG_JAR = SHIRAZ_ROOT / '.deps' / 'android-sdk' / 'apksig-8.9.3.jar'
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


def _temp_build_snapshot(test_case: unittest.TestCase, stem: str) -> Path:
    snap = SHIRAZ_ROOT / 'build' / f'e2e-t1-{stem}-{os.getpid()}.ppm'
    snap.parent.mkdir(parents=True, exist_ok=True)
    snap.unlink(missing_ok=True)
    test_case.addCleanup(lambda p=snap: p.unlink(missing_ok=True))
    return snap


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
        '  <application android:label="E2E App">',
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


def _sign_apk(ws: harness.TempWorkspace, unsigned_apk: Path, signed_apk: Path) -> Path:
    ks = ws.root / 'debug.p12'
    if not ks.is_file():
        subprocess.run(
            [
                'keytool',
                '-genkeypair',
                '-keystore',
                str(ks),
                '-storetype',
                'PKCS12',
                '-storepass',
                'android',
                '-alias',
                'e2e',
                '-keyalg',
                'RSA',
                '-keysize',
                '2048',
                '-validity',
                '365',
                '-dname',
                'CN=ShirazE2E',
            ],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            check=True,
        )
    signer_dir = ws.root / 'signer'
    signer_cls = signer_dir / 'SignApk.class'
    if not signer_cls.is_file():
        signer_dir.mkdir(parents=True, exist_ok=True)
        src = signer_dir / 'SignApk.java'
        src.write_text(
            'import com.android.apksig.ApkSigner;\n'
            'import java.io.File;\n'
            'import java.io.FileInputStream;\n'
            'import java.security.KeyStore;\n'
            'import java.security.PrivateKey;\n'
            'import java.security.cert.X509Certificate;\n'
            'import java.util.Collections;\n'
            'public class SignApk {\n'
            '  public static void main(String[] a) throws Exception {\n'
            '    KeyStore ks = KeyStore.getInstance("PKCS12");\n'
            '    try (FileInputStream in = new FileInputStream(a[0])) {\n'
            '      ks.load(in, "android".toCharArray());\n'
            '    }\n'
            '    PrivateKey k = (PrivateKey) ks.getKey("e2e", "android".toCharArray());\n'
            '    X509Certificate c = (X509Certificate) ks.getCertificate("e2e");\n'
            '    ApkSigner.SignerConfig cfg = new ApkSigner.SignerConfig.Builder(\n'
            '      "e2e", k, Collections.singletonList(c)).build();\n'
            '    new ApkSigner.Builder(Collections.singletonList(cfg))\n'
            '      .setMinSdkVersion(24)\n'
            '      .setInputApk(new File(a[1])).setOutputApk(new File(a[2]))\n'
            '      .setV1SigningEnabled(true).setV2SigningEnabled(true)\n'
            '      .setV3SigningEnabled(true).build().sign();\n'
            '  }\n'
            '}\n',
            encoding='utf-8',
        )
        subprocess.run(
            ['javac', '--release', '8', '-cp', str(APKSIG_JAR), '-d', str(signer_dir), str(src)],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            check=True,
        )
    subprocess.run(
        [
            'java',
            '-cp',
            f'{signer_dir}:{APKSIG_JAR}',
            'SignApk',
            str(ks),
            str(unsigned_apk),
            str(signed_apk),
        ],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        check=True,
    )
    return signed_apk


def _compile_and_build_apk(
    test_case: unittest.TestCase,
    ws: harness.TempWorkspace,
    package: str,
    java_sources: Mapping[str, str],
    *,
    extra_activities: Sequence[str] = (),
    extra_files: Optional[Mapping[str, bytes]] = None,
    config_changes: Optional[str] = None,
    sign: bool = False,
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
    manifest = _build_plain_manifest(
        package,
        extra_activities=extra_activities,
        config_changes=config_changes,
    )
    raw_apk = ws.root / f'{package.replace(".", "_")}_unsigned.apk'
    harness.build_apk(
        raw_apk,
        manifest_bytes=manifest,
        dex_bytes=dex_path.read_bytes(),
        extra_files=extra_files,
    )
    apk_path = raw_apk
    if sign:
        apk_path = _sign_apk(ws, raw_apk, ws.root / f'{package.replace(".", "_")}_signed.apk')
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
    snapshot_in_build: Optional[Path] = None,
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
    if snapshot_in_build is not None:
        cmd.extend(['--snapshot', str(snapshot_in_build)])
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
) -> bytes:
    """Encode a valid baseline JPEG of (cols*8)x(rows*8) pixels with optional EXIF orientation."""
    if len(block_rgbs) != cols * rows:
        raise ValueError('block_rgbs length must equal cols * rows')
    width = cols * 8
    height = rows * 8
    out = bytearray(b'\xff\xd8')
    if orientation is not None:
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
            write_bits(0, 2)  # AC EOB
    if bit_cnt > 0:
        write_bits((1 << (8 - bit_cnt)) - 1, 8 - bit_cnt)
    out += bytes(scan) + b'\xff\xd9'
    return bytes(out)


def _build_four_quadrant_png(size: int) -> bytes:
    """Build size x size PNG: TL=red, TR=green, BL=blue, BR=yellow."""
    half = size // 2
    buf = bytearray(size * size * 4)
    for y in range(size):
        for x in range(size):
            if y < half and x < half:
                px = b'\xf0\x14\x14\xff'
            elif y < half:
                px = b'\x14\xf0\x14\xff'
            elif x < half:
                px = b'\x14\x14\xf0\xff'
            else:
                px = b'\xf0\xf0\x14\xff'
            off = (y * size + x) * 4
            buf[off : off + 4] = px
    return harness.build_png_rgba(size, size, bytes(buf))


def _load_commit_guard() -> Any:
    path = SHIRAZ_ROOT / 'scripts' / 'commit_guard.py'
    spec = importlib.util.spec_from_file_location('shiraz_commit_guard_t1', str(path))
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


class TestTier1F1MulticallAndLocalBin(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F1')
    @harness.target('host')
    def test_f1_cli_version_and_help_exit_zero(self) -> None:
        with harness.TempWorkspace(prefix='t1-f1-ver-') as ws:
            ver = harness.run_cli(['--version'], env=ws.env())
            self.assertEqual(ver.returncode, 0, ver.stderr)
            self.assertEqual(ver.stdout.strip(), f'Shiraz {_repo_version()}')
            hlp = harness.run_cli(['--help'], env=ws.env())
            self.assertEqual(hlp.returncode, 0, hlp.stderr)
            for sub in ('ctl', 'daemon', 'install-app', 'launch-app'):
                self.assertIn(sub, hlp.stdout)

    @harness.tier(1)
    @harness.feature('F1')
    @harness.target('host')
    def test_f1_multicall_ctl_and_resources_dispatch(self) -> None:
        with harness.TempWorkspace(prefix='t1-f1-ctl-') as ws:
            env = ws.env()
            with harness.start_daemon(env=env, registry_dir=ws.root / 'reg'):
                st = harness.run_cli(['status'], argv0_name='shiraz-ctl', env=env)
                self.assertEqual(st.returncode, 0, st.stderr)
                st_json = json.loads(st.stdout)
                self.assertTrue(st_json['ok'])
                self.assertTrue(st_json['status']['available'])

                res = harness.run_cli(['resources'], argv0_name='shiraz-ctl', env=env)
                self.assertEqual(res.returncode, 0, res.stderr)
                res_json = json.loads(res.stdout)
                self.assertTrue(res_json['ok'])
                self.assertIsInstance(res_json['connections'], list)

    @harness.tier(1)
    @harness.feature('F1')
    @harness.target('host')
    def test_f1_multicall_launch_and_install_help_dispatch(self) -> None:
        with harness.TempWorkspace(prefix='t1-f1-hlp-') as ws:
            env = ws.env()
            launch = harness.run_cli(['--help'], argv0_name='shiraz-launch', env=env)
            self.assertEqual(launch.returncode, 0, launch.stderr)
            self.assertIn('PACKAGE', launch.stdout)
            install = harness.run_cli(['--help'], argv0_name='shiraz-install-apk', env=env)
            self.assertEqual(install.returncode, 0, install.stderr)
            self.assertIn('APK', install.stdout)

    @harness.tier(1)
    @harness.feature('F1')
    @harness.target('host')
    def test_f1_multicall_daemon_dispatch_via_argv0_and_subcmd(self) -> None:
        with harness.TempWorkspace(prefix='t1-f1-dmn-') as ws:
            env = ws.env()
            d1 = harness.run_cli(['--help'], argv0_name='shiraz-daemon', env=env)
            d2 = harness.run_cli(['daemon', '--help'], argv0_name='shiraz', env=env)
            self.assertEqual(d1.returncode, 0, d1.stderr)
            self.assertEqual(d2.returncode, 0, d2.stderr)
            self.assertIn('--no-prewarm', d1.stdout)
            self.assertIn('--no-aot', d2.stdout)

    @harness.tier(1)
    @harness.feature('F1')
    @harness.target('device')
    def test_f1_device_local_bin_elf_and_nix_sw_untouched(self) -> None:
        script = (
            'for b in shiraz shiraz-daemon shiraz-ctl shiraz-launch shiraz-install-apk; do '
            'p=$(readlink -f ~/.local/bin/$b); '
            '[ -f "$p" ] || { echo "MISSING:$b"; exit 1; }; '
            'magic=$(head -c4 "$p" | od -An -tx1 | tr -d " \\n"); '
            'sw="/run/current-system/sw/bin/$b"; '
            'if [ -L "$sw" ]; then sys=$(readlink "$sw"); '
            'elif [ -e "$sw" ]; then sys="NON_SYMLINK:$sw"; '
            'else sys=ABSENT; fi; '
            'echo "$b|$p|$magic|$sys"; '
            'done'
        )
        proc = device_probe.ssh_run(script)
        lines = [ln.strip() for ln in proc.stdout.splitlines() if ln.strip()]
        self.assertEqual(len(lines), 5)
        for line in lines:
            name, resolved, magic, sys_link = line.split('|', 3)
            self.assertEqual(magic, '7f454c46', f'{name} -> {resolved} is not ELF')
            if sys_link != 'ABSENT':
                self.assertTrue(
                    sys_link.startswith('/nix/store/'),
                    f'/run/current-system/sw/bin/{name} altered: {sys_link}',
                )


class TestTier1F2PathsSyncAndDaemonLifecycle(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F2')
    @harness.target('host')
    def test_f2_home_shiraz_fallback_with_unset_shiraz_home(self) -> None:
        with harness.TempWorkspace(prefix='t1-f2-fb-') as ws:
            ext_bin = ws.root / 'ext' / 'shiraz-cli'
            ext_bin.parent.mkdir(parents=True)
            shutil.copy2(harness.rust_binary_path('shiraz-cli'), ext_bin)
            ext_bin.chmod(0o755)

            home_shiraz = ws.home / 'shiraz'
            (home_shiraz / 'build').mkdir(parents=True)
            (home_shiraz / 'VERSION').write_text('9.4.1\n', encoding='utf-8')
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
            self.assertEqual(proc.stdout.strip(), 'Shiraz 9.4.1')

    @harness.tier(1)
    @harness.feature('F2')
    @harness.target('host')
    def test_f2_shiraz_home_overrides_home_shiraz(self) -> None:
        with harness.TempWorkspace(prefix='t1-f2-ov-') as ws:
            ext_bin = ws.root / 'ext' / 'shiraz-cli'
            ext_bin.parent.mkdir(parents=True)
            shutil.copy2(harness.rust_binary_path('shiraz-cli'), ext_bin)
            ext_bin.chmod(0o755)

            (ws.home / 'shiraz' / 'build').mkdir(parents=True)
            (ws.home / 'shiraz' / 'VERSION').write_text('1.0.0\n', encoding='utf-8')
            explicit = ws.root / 'explicit'
            (explicit / 'build').mkdir(parents=True)
            (explicit / 'VERSION').write_text('2.5.0\n', encoding='utf-8')
            neutral = ws.root / 'neutral'
            neutral.mkdir()
            env = ws.env({'SHIRAZ_HOME': str(explicit)})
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
            self.assertEqual(proc.stdout.strip(), 'Shiraz 2.5.0')

    @harness.tier(1)
    @harness.feature('F2')
    @harness.target('host')
    def test_f2_daemon_control_sock_and_status_json_lifecycle(self) -> None:
        with harness.TempWorkspace(prefix='t1-f2-dmn-') as ws:
            with harness.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg') as d:
                self.assertEqual(stat.S_IMODE(d.sock_path.stat().st_mode), 0o600)
                reply = d.request({'cmd': 'status'})
                self.assertTrue(reply['ok'])
                st = d.read_status_json()
                self.assertTrue(st['available'])
                self.assertEqual(st['state'], 'ready')
                self.assertEqual(st['pid'], d.proc.pid)
                rc = d.stop()
                self.assertEqual(rc, 0)
                self.assertFalse(d.sock_path.exists())
                after = d.read_status_json()
                self.assertEqual(after['state'], 'disabled')

    @harness.tier(1)
    @harness.feature('F2')
    @harness.target('host')
    def test_f2_daemon_restart_replaces_socket_cleanly(self) -> None:
        with harness.TempWorkspace(prefix='t1-f2-rst-') as ws:
            env = ws.env()
            reg = ws.root / 'reg'
            d1 = harness.start_daemon(env=env, registry_dir=reg)
            pid1 = d1.proc.pid
            self.assertTrue(d1.request({'cmd': 'shutdown'})['ok'])
            d1.proc.wait(timeout=5.0)
            with harness.start_daemon(env=env, registry_dir=reg) as d2:
                self.assertNotEqual(d2.proc.pid, pid1)
                self.assertEqual(d2.read_status_json()['pid'], d2.proc.pid)
                self.assertTrue(d2.request({'cmd': 'status'})['ok'])

    @harness.tier(1)
    @harness.feature('F2')
    @harness.target('device')
    def test_f2_device_shiraz_version_and_live_daemon_ready(self) -> None:
        expected_ver = tuple(int(p) for p in _repo_version().split('.'))
        proc = device_probe.ssh_run(
            'cat ~/shiraz/VERSION && ls -L -s ~/shiraz/build/libandroid.so '
            '~/shiraz/build/shiraz-framework.jar'
        )
        lines = [ln.strip() for ln in proc.stdout.splitlines() if ln.strip()]
        remote_ver = tuple(int(p) for p in lines[0].split('.'))
        self.assertGreaterEqual(remote_ver, expected_ver)
        self.assertEqual(len(lines), 3)
        st = device_probe.daemon_status()
        self.assertTrue(st.get('available'))
        self.assertEqual(st.get('state'), 'ready')


class TestTier1F3CommitGuardAndVersion(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F3')
    @harness.target('host')
    def test_f3_repo_commit_guard_passes(self) -> None:
        proc = harness.run_commit_guard(timeout=90.0)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

    @harness.tier(1)
    @harness.feature('F3')
    @harness.target('host')
    def test_f3_version_py_check_passes_on_repo(self) -> None:
        proc = subprocess.run(
            [sys.executable, str(SHIRAZ_ROOT / 'scripts' / 'version.py'), '--check'],
            cwd=str(SHIRAZ_ROOT),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=15.0,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)

    @harness.tier(1)
    @harness.feature('F3')
    @harness.target('host')
    def test_f3_isolated_git_repo_accepts_clean_spdx_source(self) -> None:
        with harness.TempWorkspace(prefix='t1-f3-git-') as ws:
            repo = ws.root / 'repo'
            (repo / 'src').mkdir(parents=True)
            subprocess.run(
                ['git', 'init'],
                cwd=str(repo),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                check=True,
            )
            (repo / 'src' / 'clean.py').write_text(
                '# SPDX-License-Identifier: GPL-3.0-only\nVALUE = 1\n',
                encoding='utf-8',
            )
            subprocess.run(
                ['git', 'add', 'src/clean.py'],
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
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

    @harness.tier(1)
    @harness.feature('F3')
    @harness.target('host')
    def test_f3_commit_guard_allows_public_docs_and_java_data_pkg(self) -> None:
        guard = _load_commit_guard()
        self.assertIsNone(guard.unsafe('docs/README.md', b'# Public docs\n'))
        self.assertIsNone(guard.unsafe('java/android/telephony/data/Foo.java', b'class Foo {}\n'))

    @harness.tier(1)
    @harness.feature('F3')
    @harness.target('host')
    def test_f3_version_py_validate_conventional_commit_messages(self) -> None:
        with harness.TempWorkspace(prefix='t1-f3-msg-') as ws:
            (ws.root / 'VERSION').write_text('0.363.2\n', encoding='utf-8')
            msg = ws.root / 'commit_msg.txt'
            msg.write_text('fix(e2e): verify conventional commit prefix\n', encoding='utf-8')
            proc = subprocess.run(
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
            self.assertEqual(proc.returncode, 0, proc.stderr)


class TestTier1F4OsmandZeroCopyDmaBuf(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F4')
    @harness.target('host')
    def test_f4_linux_zero_copy_dmabuf_smoke(self) -> None:
        binary = SHIRAZ_ROOT / 'build' / 'test-linux-zero-copy'
        if not binary.is_file():
            self.skipTest('build/test-linux-zero-copy not built')
        env = dict(os.environ, SHIRAZ_EGL_ZERO_COPY='require')
        proc = subprocess.run(
            [str(binary)],
            cwd=str(SHIRAZ_ROOT),
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=30.0,
        )
        combined = proc.stdout + '\n' + proc.stderr
        self.assertEqual(proc.returncode, 0, combined)
        self.assertIn('mode=dmabuf reason=ok fence=1', combined)
        self.assertIn('LINUX_ZERO_COPY_OK', combined)

    @harness.tier(1)
    @harness.feature('F4')
    @harness.target('host')
    def test_f4_m2a_zero_copy_host_gate_on_linux(self) -> None:
        if not (SHIRAZ_ROOT / 'build' / 'framework' / 'classes').is_dir():
            self.skipTest('build/framework/classes not built')
        proc = subprocess.run(
            [sys.executable, str(SHIRAZ_ROOT / 'tests' / 'test_m2a_pacing.py')],
            cwd=str(SHIRAZ_ROOT),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=120.0,
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

    @harness.tier(1)
    @harness.feature('F4')
    @harness.target('host')
    def test_f4_synthetic_gles_apk_runs_with_zero_copy_env(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f4.a03;\n'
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
                '      public void onSurfaceChanged(GL10 g, int w, int h) {\n'
                '        GLES20.glViewport(0, 0, w, h);\n'
                '      }\n'
                '      public void onDrawFrame(GL10 g) {\n'
                '        GLES20.glClearColor(0.1f, 0.8f, 0.2f, 1.0f);\n'
                '        GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT);\n'
                '      }\n'
                '    });\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f4-gles-') as ws:
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f4.a03',
                java_src,
                width=128,
                height=128,
                frames=5,
                extra_env={'SHIRAZ_EGL_ZERO_COPY': '1', 'SHIRAZ_TRACE_ZERO_COPY': '1'},
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertNotIn('SHIRAZ_RUNTIME_FATAL zero-copy', stderr)

    @harness.tier(1)
    @harness.feature('F4')
    @harness.target('host')
    def test_f4_presentation_emits_renderer_telemetry(self) -> None:
        binary = SHIRAZ_ROOT / 'build' / 'test-presentation'
        if not binary.is_file():
            self.skipTest('build/test-presentation not built')
        env = dict(
            os.environ,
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
            timeout=30.0,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn('SHIRAZ_PRESENTATION renderer=', proc.stderr)
        self.assertIn('vsync=', proc.stderr)

    @harness.tier(1)
    @harness.feature('F4')
    @harness.target('device')
    def test_f4_device_osmand_session_zero_copy_markers(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        _device_launch_and_ready('net.osmand.plus')
        logs = device_probe.find_latest_session_logs('net.osmand.plus')
        self.assertIsNotNone(logs)
        assert logs is not None
        tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=300)
        self.assertIn('SHIRAZ_GPU device=', tail)
        self.assertNotIn('SHIRAZ_RUNTIME_FATAL zero-copy', tail)
        self.assertNotIn('consumer-fallback', tail)
        if 'SHIRAZ_EGL_ZERO_COPY' in tail:
            self.assertIn('mode=dmabuf', tail)


class TestTier1F5FramePacingAndMetrics(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F5')
    @harness.target('host')
    def test_f5_frame_stats_file_and_stderr_summary_produced(self) -> None:
        binary = SHIRAZ_ROOT / 'build' / 'test-presentation'
        if not binary.is_file():
            self.skipTest('build/test-presentation not built')
        with harness.TempWorkspace(prefix='t1-f5-fs-') as ws:
            stats = ws.root / 'fs.txt'
            env = ws.env(
                {
                    'SHIRAZ_HOST_SDL_VIDEODRIVER': 'dummy',
                    'SHIRAZ_HOST_SDL_RENDER_DRIVER': 'software',
                    'SHIRAZ_AUDIO_DEVICE': 'null',
                    'SHIRAZ_FRAME_STATS': str(stats),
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
                timeout=30.0,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            parsed = harness.parse_frame_stats(file_source=stats, stderr_text=proc.stderr)
            self.assertGreaterEqual(len(parsed['samples']), 1)
            self.assertIsNotNone(parsed['summary'])
            self.assertGreaterEqual(parsed['summary']['frames'], 1)

    @harness.tier(1)
    @harness.feature('F5')
    @harness.target('host')
    def test_f5_surfaceview_and_glsurfaceview_deadline_pacing(self) -> None:
        if not (SHIRAZ_ROOT / 'build' / 'framework' / 'classes').is_dir():
            self.skipTest('build/framework/classes not built')
        proc = subprocess.run(
            [sys.executable, str(SHIRAZ_ROOT / 'tests' / 'test_m2a_pacing.py')],
            cwd=str(SHIRAZ_ROOT),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=120.0,
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertRegex(proc.stderr, r'Ran \d+ tests?')
        self.assertIn('OK', proc.stderr)

    @harness.tier(1)
    @harness.feature('F5')
    @harness.target('host')
    def test_f5_synthetic_surfaceview_apk_frame_stats_host(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f5.a03;\n'
                'import android.app.Activity;\n'
                'import android.graphics.Canvas;\n'
                'import android.os.Bundle;\n'
                'import android.view.SurfaceHolder;\n'
                'import android.view.SurfaceView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    final SurfaceView sv = new SurfaceView(this);\n'
                '    sv.getHolder().addCallback(new SurfaceHolder.Callback() {\n'
                '      public void surfaceCreated(SurfaceHolder h) {\n'
                '        Canvas c = h.lockCanvas();\n'
                '        if (c != null) { c.drawColor(0xFF2060B0); h.unlockCanvasAndPost(c); }\n'
                '      }\n'
                '      public void surfaceChanged(SurfaceHolder h, int f, int w, int hh) {}\n'
                '      public void surfaceDestroyed(SurfaceHolder h) {}\n'
                '    });\n'
                '    setContentView(sv);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f5-sv-') as ws:
            stats = ws.root / 'sv_stats.txt'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f5.a03',
                java_src,
                width=128,
                height=128,
                frames=15,
                extra_env={'SHIRAZ_FRAME_STATS': str(stats)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            parsed = harness.parse_frame_stats(file_source=stats, stderr_text=stderr)
            self.assertGreaterEqual(len(parsed['samples']), 1)
            self.assertIsNotNone(parsed['summary'])
            self.assertGreaterEqual(parsed['summary']['presented'], 1)

    @harness.tier(1)
    @harness.feature('F5')
    @harness.target('host')
    def test_f5_daemon_launch_records_last_launch_ms(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f5.a04;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFF103050);\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f5-dmn-') as ws:
            apk, _sha = _compile_and_build_apk(self, ws, 'test.e2e.t1.f5.a04', java_src, sign=True)
            reg = ws.root / 'reg'
            env = _headless_env(ws)
            ins = harness.run_cli(
                ['install-app', str(apk), '--registry', str(reg), '--no-aot'],
                env=env,
                timeout=30.0,
            )
            self.assertEqual(ins.returncode, 0, ins.stderr)
            with harness.start_daemon(env=env, registry_dir=reg, no_sandbox=True) as d:
                reply = d.request(
                    {
                        'cmd': 'launch',
                        'package': 'test.e2e.t1.f5.a04',
                        'frames': 3,
                        'timeout': 15,
                    }
                )
                self.assertTrue(reply['ok'], reply)
                self.assertGreaterEqual(int(reply['launch_ms']), 0)
                st = d.request({'cmd': 'status'})
                self.assertIsInstance(st['status']['last_launch_ms'], int)

    @harness.tier(1)
    @harness.feature('F5')
    @harness.target('device')
    def test_f5_device_osmand_pan_zoom_pacing_rss_and_launch_ms(self) -> None:
        with harness.TempWorkspace(prefix='t1-f5-dev-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('net.osmand.plus')
                st = device_probe.daemon_status()
                launch_ms = st.get('last_launch_ms')
                if isinstance(launch_ms, int):
                    self.assertLess(launch_ms, 15000)
                pid_proc = device_probe.ssh_run('pgrep -f net.osmand.plus | head -n 1')
                pid = int(pid_proc.stdout.strip())
                rss_kb = device_probe.get_process_vmrss_kb(pid)
                self.assertGreater(rss_kb, 0)
                self.assertLess(rss_kb, 1500000)
                _, _, b_bytes = client.screenshot(ws.root / 'before.png')
                client.swipe(0.5, 0.6, 0.2, 0.4, steps=12)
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
                time.sleep(0.3)
                _, _, a_bytes = client.screenshot(ws.root / 'after.png')
                diff = harness.compare_images(
                    harness.parse_png_rgba(b_bytes),
                    harness.parse_png_rgba(a_bytes),
                )
                self.assertGreater(diff['changed_ratio'], 0.05)


class TestTier1F6ChatClickDelayAndRipple(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F6')
    @harness.target('host')
    def test_f6_chat_item_tap_navigation_timing_host(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f6.a01;\n'
                'import android.app.Activity;\n'
                'import android.content.Intent;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.Button;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    Button row = new Button(this);\n'
                '    row.setText("Open Chat");\n'
                '    row.setBackgroundColor(0xFFD0D0D0);\n'
                '    row.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        startActivity(new Intent(MainActivity.this, ChatActivity.class));\n'
                '      }\n'
                '    });\n'
                '    setContentView(row);\n'
                '  }\n'
                '}\n'
            ),
            'ChatActivity.java': (
                'package test.e2e.t1.f6.a01;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class ChatActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFF10C850);\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
        }
        with harness.TempWorkspace(prefix='t1-f6-nav-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text('3 down 180 320\n4 up 180 320\n', encoding='utf-8')
            snap = ws.root / 'chat.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f6.a01',
                java_src,
                frames=45,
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
            m_first = re.search(
                r'SHIRAZ_NAV_TIMING phase=first_frame\b.*up_to_first_ms=(\d+)', stderr
            )
            self.assertIsNotNone(m_first, stderr)
            assert m_first is not None
            self.assertLess(int(m_first.group(1)), 250)
            m_done = re.search(r'SHIRAZ_NAV_TIMING phase=transition_done\b.*total_ms=(\d+)', stderr)
            self.assertIsNotNone(m_done, stderr)
            assert m_done is not None
            self.assertLess(int(m_done.group(1)), 350)
            img = harness.load_image_rgba(snap)
            stats = harness.non_black_stats(img, region=(100, 200, 100, 100))
            self.assertGreater(stats['mean_luma'], 100.0)

    @harness.tier(1)
    @harness.feature('F6')
    @harness.target('host')
    def test_f6_ripple_drawable_click_preserves_feedback_and_navigates(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f6.a02;\n'
                'import android.app.Activity;\n'
                'import android.content.Intent;\n'
                'import android.content.res.ColorStateList;\n'
                'import android.graphics.drawable.ColorDrawable;\n'
                'import android.graphics.drawable.RippleDrawable;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View row = new View(this);\n'
                '    RippleDrawable rd = new RippleDrawable(\n'
                '      ColorStateList.valueOf(0x400000FF), new ColorDrawable(0xFFEAEAEA), null);\n'
                '    row.setBackground(rd);\n'
                '    row.setClickable(true);\n'
                '    row.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        System.out.println("RIPPLE_CLICK_OK");\n'
                '        startActivity(new Intent(MainActivity.this, ChatActivity.class));\n'
                '      }\n'
                '    });\n'
                '    setContentView(row);\n'
                '  }\n'
                '}\n'
            ),
            'ChatActivity.java': (
                'package test.e2e.t1.f6.a02;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class ChatActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFF2050D0);\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
        }
        with harness.TempWorkspace(prefix='t1-f6-rip-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text('2 down 180 320\n4 up 180 320\n', encoding='utf-8')
            build_snap = _temp_build_snapshot(self, 'f6-ripple')
            res, stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f6.a02',
                java_src,
                frames=40,
                extra_activities=('.ChatActivity',),
                extra_env={
                    'SHIRAZ_TRACE_FRAMES': '1',
                    'SHIRAZ_INPUT_SCRIPT': str(script),
                },
                snapshot_in_build=build_snap,
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('RIPPLE_CLICK_OK', stdout)
            traces = harness.parse_trace_frames(stderr)
            self.assertTrue(traces['SHIRAZ_NAVIGATION_FRAME'], stderr)
            for row in traces['SHIRAZ_NAVIGATION_FRAME']:
                self.assertLess(int(row['compose_present_ms']), 50)

    @harness.tier(1)
    @harness.feature('F6')
    @harness.target('host')
    def test_f6_override_pending_transition_custom_anim_completes(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f6.a03;\n'
                'import android.app.Activity;\n'
                'import android.content.Intent;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFFD0D0D0);\n'
                '    v.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View view) {\n'
                '        startActivity(new Intent(MainActivity.this, ChatActivity.class));\n'
                '        overridePendingTransition('
                'android.R.anim.fade_in, android.R.anim.fade_out);\n'
                '      }\n'
                '    });\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
            'ChatActivity.java': (
                'package test.e2e.t1.f6.a03;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class ChatActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFF30A0F0);\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
        }
        with harness.TempWorkspace(prefix='t1-f6-cust-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text('3 down 180 320\n4 up 180 320\n', encoding='utf-8')
            snap = ws.root / 'done.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f6.a03',
                java_src,
                frames=100,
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
            custom_anim = traces['SHIRAZ_NAVIGATION'][0].get('custom')
            self.assertIsNotNone(custom_anim, stderr)
            self.assertNotEqual(custom_anim, 'default')
            m_done = re.search(
                r'SHIRAZ_NAV_TIMING phase=transition_done cancelled=0 total_ms=(\d+)',
                stderr,
            )
            self.assertIsNotNone(m_done, stderr)
            assert m_done is not None
            self.assertLess(int(m_done.group(1)), 1000)

    @harness.tier(1)
    @harness.feature('F6')
    @harness.target('host')
    def test_f6_back_navigation_returns_to_main_activity(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f6.a04;\n'
                'import android.app.Activity;\n'
                'import android.content.Intent;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  private boolean launched;\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFF14C828);\n'
                '    v.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View view) {\n'
                '        if (!launched) {\n'
                '          launched = true;\n'
                '          startActivity(new Intent(MainActivity.this, ChatActivity.class));\n'
                '        }\n'
                '      }\n'
                '    });\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
            'ChatActivity.java': (
                'package test.e2e.t1.f6.a04;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class ChatActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View v = new View(this);\n'
                '    v.setBackgroundColor(0xFFD02020);\n'
                '    v.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View view) { finish(); }\n'
                '    });\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
        }
        with harness.TempWorkspace(prefix='t1-f6-back-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text(
                '2 down 180 320\n3 up 180 320\n20 down 180 320\n21 up 180 320\n',
                encoding='utf-8',
            )
            snap = ws.root / 'back.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f6.a04',
                java_src,
                frames=55,
                extra_activities=('.ChatActivity',),
                extra_env={
                    'SHIRAZ_TRACE_FRAMES': '1',
                    'SHIRAZ_INPUT_SCRIPT': str(script),
                    'SHIRAZ_PRESENT_SNAPSHOT': str(snap),
                },
            )
            self.assertEqual(res.returncode, 0, stderr)
            traces = harness.parse_trace_frames(stderr)
            self.assertTrue(
                any(ev.get('back') is True for ev in traces['SHIRAZ_NAVIGATION']),
                stderr,
            )
            img = harness.load_image_rgba(snap)
            off = (320 * img.width + 180) * 4
            r, g, b = img.data[off], img.data[off + 1], img.data[off + 2]
            self.assertGreater(g, 160)
            self.assertLess(r, 60)
            self.assertLess(b, 60)

    @harness.tier(1)
    @harness.feature('F6')
    @harness.target('device')
    def test_f6_device_delta_chat_item_tap_latency(self) -> None:
        with harness.TempWorkspace(prefix='t1-f6-dev-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                _, _, b_bytes = client.screenshot(ws.root / 'before.png')
                client.tap(0.5, 0.28)
                time.sleep(0.3)
                _, _, a_bytes = client.screenshot(ws.root / 'after.png')
                diff = harness.compare_images(
                    harness.parse_png_rgba(b_bytes),
                    harness.parse_png_rgba(a_bytes),
                )
                self.assertGreater(diff['changed_ratio'], 0.05)
                logs = device_probe.find_latest_session_logs('chat.delta')
                if logs:
                    tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                    self.assertNotIn('FATAL EXCEPTION', tail)
                    m_first = re.findall(
                        r'SHIRAZ_NAV_TIMING phase=first_frame\b.*up_to_first_ms=(\d+)', tail
                    )
                    if m_first:
                        self.assertLess(int(m_first[-1]), 250)


class TestTier1F7ImageRenderingExifAndCrop(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F7')
    @harness.target('host')
    def test_f7_opaque_bitmap_retained_across_frames(self) -> None:
        green_png = harness.build_png_rgba(40, 40, b'\x10\xe6\x18\xff' * (40 * 40))
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f7.a01;\n'
                'import android.app.Activity;\n'
                'import android.graphics.*;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import java.io.ByteArrayOutputStream;\n'
                'import java.io.InputStream;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    final Bitmap bmp;\n'
                '    try (InputStream in = getAssets().open("green.png")) {\n'
                '      ByteArrayOutputStream out = new ByteArrayOutputStream();\n'
                '      byte[] buf = new byte[1024]; int n;\n'
                '      while ((n = in.read(buf)) > 0) out.write(buf, 0, n);\n'
                '      byte[] raw = out.toByteArray();\n'
                '      bmp = BitmapFactory.decodeByteArray(raw, 0, raw.length);\n'
                '    } catch (Exception e) { throw new RuntimeException(e); }\n'
                '    setContentView(new View(this) {\n'
                '      protected void onDraw(Canvas c) {\n'
                '        c.drawColor(Color.WHITE);\n'
                '        c.drawBitmap(bmp, 40f, 40f, new Paint());\n'
                '        invalidate();\n'
                '      }\n'
                '    });\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f7-opq-') as ws:
            snap = ws.root / 'opaque.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f7.a01',
                java_src,
                width=128,
                height=128,
                frames=10,
                extra_files={'assets/green.png': green_png},
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            img = harness.load_image_rgba(snap)
            off = (60 * img.width + 60) * 4
            r, g, b = img.data[off], img.data[off + 1], img.data[off + 2]
            self.assertGreater(g, 200)
            self.assertLess(r, 40)
            self.assertLess(b, 40)

    @harness.tier(1)
    @harness.feature('F7')
    @harness.target('host')
    def test_f7_canvas_draw_bitmap_preserves_scale_and_translate(self) -> None:
        blue_png = harness.build_png_rgba(20, 20, b'\x10\x20\xf0\xff' * (20 * 20))
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f7.a02;\n'
                'import android.app.Activity;\n'
                'import android.graphics.*;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import java.io.ByteArrayOutputStream;\n'
                'import java.io.InputStream;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    final Bitmap bmp;\n'
                '    try (InputStream in = getAssets().open("blue.png")) {\n'
                '      ByteArrayOutputStream out = new ByteArrayOutputStream();\n'
                '      byte[] buf = new byte[1024]; int n;\n'
                '      while ((n = in.read(buf)) > 0) out.write(buf, 0, n);\n'
                '      byte[] raw = out.toByteArray();\n'
                '      bmp = BitmapFactory.decodeByteArray(raw, 0, raw.length);\n'
                '    } catch (Exception e) { throw new RuntimeException(e); }\n'
                '    setContentView(new View(this) {\n'
                '      protected void onDraw(Canvas c) {\n'
                '        c.drawColor(Color.WHITE);\n'
                '        c.save();\n'
                '        c.scale(2f, 2f);\n'
                '        c.translate(20f, 30f);\n'
                '        c.drawBitmap(bmp, 0f, 0f, null);\n'
                '        c.restore();\n'
                '      }\n'
                '    });\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f7-mtx-') as ws:
            snap = ws.root / 'matrix.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f7.a02',
                java_src,
                width=160,
                height=160,
                frames=6,
                extra_files={'assets/blue.png': blue_png},
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            img = harness.load_image_rgba(snap)
            # Expected blue rect at (40, 60) -> (80, 100); (60, 80) must be blue, (10, 10) white.
            in_off = (80 * img.width + 60) * 4
            out_off = (10 * img.width + 10) * 4
            self.assertGreater(img.data[in_off + 2], 200)
            self.assertLess(img.data[in_off], 40)
            self.assertGreater(img.data[out_off], 220)
            self.assertGreater(img.data[out_off + 1], 220)

    @harness.tier(1)
    @harness.feature('F7')
    @harness.target('host')
    def test_f7_imagedecoder_target_size_and_crop_rect(self) -> None:
        quad_png = _build_four_quadrant_png(100)
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f7.a03;\n'
                'import android.app.Activity;\n'
                'import android.graphics.*;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    final Bitmap bmp;\n'
                '    try {\n'
                '      ImageDecoder.Source s = '
                'ImageDecoder.createSource(getAssets(), "quad.png");\n'
                '      bmp = ImageDecoder.decodeBitmap(\n'
                '        s, new ImageDecoder.OnHeaderDecodedListener() {\n'
                '        public void onHeaderDecoded(ImageDecoder d, ImageDecoder.ImageInfo i, '
                'ImageDecoder.Source src) {\n'
                '          d.setTargetSize(80, 80);\n'
                '          d.setCrop(new Rect(40, 40, 80, 80));\n'
                '        }\n'
                '      });\n'
                '      System.out.println("CROP_SIZE=" + bmp.getWidth() + "x" + bmp.getHeight());\n'
                '    } catch (Exception e) { throw new RuntimeException(e); }\n'
                '    setContentView(new View(this) {\n'
                '      protected void onDraw(Canvas c) {\n'
                '        c.drawColor(Color.BLACK);\n'
                '        c.drawBitmap(bmp, 10f, 10f, new Paint());\n'
                '      }\n'
                '    });\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f7-crp-') as ws:
            snap = ws.root / 'crop.ppm'
            res, stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f7.a03',
                java_src,
                width=128,
                height=128,
                frames=6,
                extra_files={'assets/quad.png': quad_png},
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('CROP_SIZE=40x40', stdout)
            img = harness.load_image_rgba(snap)
            off = (30 * img.width + 30) * 4
            r, g, b = img.data[off], img.data[off + 1], img.data[off + 2]
            self.assertGreater(r, 200)
            self.assertGreater(g, 200)
            self.assertLess(b, 50)

    @harness.tier(1)
    @harness.feature('F7')
    @harness.target('host')
    def test_f7_imagedecoder_jpeg_exif_orientation_6_rotated(self) -> None:
        # Raw 64x32 (8 cols x 4 rows): top 2 rows red, bottom 2 rows blue.
        # EXIF orientation=6 (90 CW) -> 32x64: left half blue, right half red.
        blocks = [(240, 20, 20)] * 16 + [(20, 20, 240)] * 16
        jpeg = _build_baseline_jpeg(8, 4, blocks, orientation=6)
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f7.a04;\n'
                'import android.app.Activity;\n'
                'import android.graphics.*;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    final Bitmap bmp;\n'
                '    try {\n'
                '      ImageDecoder.Source s = '
                'ImageDecoder.createSource(getAssets(), "rot6.jpg");\n'
                '      bmp = ImageDecoder.decodeBitmap(s);\n'
                '      System.out.println("EXIF_SIZE=" + bmp.getWidth() + "x" + bmp.getHeight());\n'
                '    } catch (Exception e) { throw new RuntimeException(e); }\n'
                '    setContentView(new View(this) {\n'
                '      protected void onDraw(Canvas c) {\n'
                '        c.drawColor(Color.WHITE);\n'
                '        c.drawBitmap(bmp, 10f, 10f, new Paint());\n'
                '      }\n'
                '    });\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f7-ex6-') as ws:
            snap = ws.root / 'exif6.ppm'
            res, stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f7.a04',
                java_src,
                width=128,
                height=128,
                frames=6,
                extra_files={'assets/rot6.jpg': jpeg},
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('EXIF_SIZE=32x64', stdout)
            img = harness.load_image_rgba(snap)
            left_off = (42 * img.width + 18) * 4
            right_off = (42 * img.width + 34) * 4
            self.assertGreater(img.data[left_off + 2], 180)
            self.assertLess(img.data[left_off], 60)
            self.assertGreater(img.data[right_off], 180)
            self.assertLess(img.data[right_off + 2], 60)

    @harness.tier(1)
    @harness.feature('F7')
    @harness.target('device')
    def test_f7_device_delta_chat_images_non_black_and_clean_logs(self) -> None:
        with harness.TempWorkspace(prefix='t1-f7-dev-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                _, _, png_bytes = client.screenshot(ws.root / 'delta.png')
                img = harness.parse_png_rgba(png_bytes)
                self.assertTrue(harness.is_region_non_black(img))
                self.assertGreater(harness.image_variance(img), 10.0)
                logs = device_probe.find_latest_session_logs('chat.delta')
                if logs:
                    tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                    self.assertNotIn('DecodeException', tail)


class TestTier1F8MenuAndModalAnimations(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F8')
    @harness.target('host')
    def test_f8_popup_window_opening_multi_frame_animation_host(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f8.a01;\n'
                'import android.app.Activity;\n'
                'import android.graphics.Color;\n'
                'import android.graphics.drawable.ColorDrawable;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.Button;\n'
                'import android.widget.FrameLayout;\n'
                'import android.widget.PopupWindow;\n'
                'import android.widget.TextView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    FrameLayout root = new FrameLayout(this);\n'
                '    root.setBackgroundColor(Color.WHITE);\n'
                '    final Button anchor = new Button(this);\n'
                '    anchor.setText("Menu");\n'
                '    FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(120, 60);\n'
                '    lp.leftMargin = 220; lp.topMargin = 20;\n'
                '    root.addView(anchor, lp);\n'
                '    anchor.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        TextView item = new TextView(MainActivity.this);\n'
                '        item.setText("Overflow Item");\n'
                '        item.setBackgroundColor(0xFF334455);\n'
                '        PopupWindow pw = new PopupWindow(item, 180, 140, true);\n'
                '        pw.setBackgroundDrawable(new ColorDrawable(0xFF334455));\n'
                '        pw.showAsDropDown(anchor);\n'
                '      }\n'
                '    });\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f8-pop-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text('3 down 280 50\n4 up 280 50\n', encoding='utf-8')
            stats = ws.root / 'stats.txt'
            snap = _temp_build_snapshot(self, 'f8-popup')
            env = _headless_env(
                ws,
                {
                    'SHIRAZ_TRACE_FRAMES': '1',
                    'SHIRAZ_LIVE_SNAPSHOT': '1',
                    'SHIRAZ_FRAME_STATS': str(stats),
                    'SHIRAZ_INPUT_SCRIPT': str(script),
                },
            )
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t1.f8.a01', java_src)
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
                    '120',
                    '--snapshot',
                    str(snap),
                    '--timeout',
                    '30',
                ],
                env=env,
            )
            distinct: List[harness.ImageRGBA] = []
            last_digest: Optional[bytes] = None
            deadline = time.monotonic() + 35.0
            while proc.poll() is None and time.monotonic() < deadline:
                if snap.is_file():
                    blob = snap.read_bytes()
                    if len(blob) > 20:
                        try:
                            img = harness.parse_ppm_rgba(blob)
                        except ValueError:
                            continue
                        d = hashlib.sha256(img.data).digest()
                        if d != last_digest:
                            last_digest = d
                            distinct.append(img)
                time.sleep(0.005)
            rc = proc.wait(timeout=10.0)
            _stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            parsed = harness.parse_frame_stats(file_source=stats, stderr_text=stderr)
            self.assertGreaterEqual(parsed['summary']['presented'], 4)
            # Popup opening animation must produce >= 2 intermediate states before final settled.
            self.assertGreaterEqual(len(distinct), 3, f'Distinct frames={len(distinct)}')

    @harness.tier(1)
    @harness.feature('F8')
    @harness.target('host')
    def test_f8_dialog_modal_opening_multi_frame_animation_host(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f8.a02;\n'
                'import android.app.Activity;\n'
                'import android.app.Dialog;\n'
                'import android.graphics.Color;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.FrameLayout;\n'
                'import android.widget.TextView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    View root = new View(this);\n'
                '    root.setBackgroundColor(Color.WHITE);\n'
                '    root.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        Dialog d = new Dialog(MainActivity.this);\n'
                '        TextView body = new TextView(MainActivity.this);\n'
                '        body.setText("Modal Body");\n'
                '        body.setBackgroundColor(0xFF1E88E5);\n'
                '        body.setLayoutParams(new FrameLayout.LayoutParams(220, 140));\n'
                '        d.setContentView(body);\n'
                '        d.show();\n'
                '      }\n'
                '    });\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f8-dlg-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text('3 down 180 320\n4 up 180 320\n', encoding='utf-8')
            stats = ws.root / 'stats.txt'
            snap = _temp_build_snapshot(self, 'f8-dialog')
            env = _headless_env(
                ws,
                {
                    'SHIRAZ_TRACE_FRAMES': '1',
                    'SHIRAZ_LIVE_SNAPSHOT': '1',
                    'SHIRAZ_FRAME_STATS': str(stats),
                    'SHIRAZ_INPUT_SCRIPT': str(script),
                },
            )
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t1.f8.a02', java_src)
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
                    '120',
                    '--snapshot',
                    str(snap),
                    '--timeout',
                    '30',
                ],
                env=env,
            )
            frames_seen: List[harness.ImageRGBA] = []
            last_digest: Optional[bytes] = None
            deadline = time.monotonic() + 35.0
            while proc.poll() is None and time.monotonic() < deadline:
                if snap.is_file():
                    blob = snap.read_bytes()
                    if len(blob) > 20:
                        d = hashlib.sha256(blob).digest()
                        if d != last_digest:
                            try:
                                img = harness.parse_ppm_rgba(blob)
                            except ValueError:
                                continue
                            last_digest = d
                            frames_seen.append(img)
                time.sleep(0.005)
            rc = proc.wait(timeout=10.0)
            _stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertGreaterEqual(len(frames_seen), 3, f'Distinct frames={len(frames_seen)}')
            diff = harness.compare_images(frames_seen[0], frames_seen[-1])
            self.assertGreater(diff['changed_ratio'], 0.01)

    @harness.tier(1)
    @harness.feature('F8')
    @harness.target('host')
    def test_f8_popup_menu_dropdown_renders_within_anchored_bounds(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f8.a03;\n'
                'import android.app.Activity;\n'
                'import android.graphics.Color;\n'
                'import android.graphics.drawable.ColorDrawable;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.Button;\n'
                'import android.widget.FrameLayout;\n'
                'import android.widget.PopupWindow;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    FrameLayout root = new FrameLayout(this);\n'
                '    root.setBackgroundColor(Color.WHITE);\n'
                '    final Button anchor = new Button(this);\n'
                '    FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(80, 40);\n'
                '    lp.leftMargin = 260; lp.topMargin = 20;\n'
                '    root.addView(anchor, lp);\n'
                '    anchor.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        View panel = new View(MainActivity.this);\n'
                '        panel.setBackgroundColor(0xFF1565C0);\n'
                '        PopupWindow pw = new PopupWindow(panel, 160, 160, true);\n'
                '        pw.setBackgroundDrawable(new ColorDrawable(0xFF1565C0));\n'
                '        pw.showAsDropDown(anchor);\n'
                '      }\n'
                '    });\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f8-dd-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text('3 down 300 40\n4 up 300 40\n', encoding='utf-8')
            stats = ws.root / 'stats.txt'
            snap = ws.root / 'popup.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f8.a03',
                java_src,
                frames=25,
                extra_env={
                    'SHIRAZ_TRACE_FRAMES': '1',
                    'SHIRAZ_FRAME_STATS': str(stats),
                    'SHIRAZ_INPUT_SCRIPT': str(script),
                    'SHIRAZ_PRESENT_SNAPSHOT': str(snap),
                },
            )
            self.assertEqual(res.returncode, 0, stderr)
            parsed = harness.parse_frame_stats(file_source=stats, stderr_text=stderr)
            self.assertGreaterEqual(parsed['summary']['presented'], 3)
            self.assertGreater(parsed['summary']['present_fps'], 0.0)
            img = harness.load_image_rgba(snap)
            right_band = harness.non_black_stats(img, region=(200, 60, 140, 120))
            left_bg = harness.non_black_stats(img, region=(10, 300, 80, 80))
            self.assertGreater(left_bg['mean_luma'], 200.0)
            self.assertLess(right_band['mean_luma'], 160.0)

    @harness.tier(1)
    @harness.feature('F8')
    @harness.target('device')
    def test_f8_device_delta_overflow_menu_animation_burst(self) -> None:
        with harness.TempWorkspace(prefix='t1-f8-d1-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                _, _, base_bytes = client.screenshot(ws.root / 'base.png')
                base_img = harness.parse_png_rgba(base_bytes)
                client.tap(0.93, 0.07)
                burst: List[harness.ImageRGBA] = []
                for idx in range(6):
                    _, _, raw = client.screenshot(ws.root / f'burst_{idx}.png')
                    burst.append(harness.parse_png_rgba(raw))
                    time.sleep(0.03)
                frames = [base_img, *burst]
                distinct = 1
                for prev, cur in zip(frames, frames[1:]):
                    if harness.compare_images(prev, cur)['changed_ratio'] > 0.005:
                        distinct += 1
                self.assertGreaterEqual(distinct, 3)
                self.assertGreater(
                    harness.compare_images(base_img, burst[-1])['changed_ratio'],
                    0.01,
                )

    @harness.tier(1)
    @harness.feature('F8')
    @harness.target('device')
    def test_f8_device_delta_modal_opening_animation_burst(self) -> None:
        with harness.TempWorkspace(prefix='t1-f8-d2-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                _, _, base_bytes = client.screenshot(ws.root / 'base.png')
                base_img = harness.parse_png_rgba(base_bytes)
                # Tap overflow then first menu item / FAB modal trigger.
                client.tap(0.89, 0.90)
                burst: List[harness.ImageRGBA] = []
                for idx in range(6):
                    _, _, raw = client.screenshot(ws.root / f'modal_{idx}.png')
                    burst.append(harness.parse_png_rgba(raw))
                    time.sleep(0.03)
                frames = [base_img, *burst]
                distinct = 1
                for prev, cur in zip(frames, frames[1:]):
                    if harness.compare_images(prev, cur)['changed_ratio'] > 0.005:
                        distinct += 1
                self.assertGreaterEqual(distinct, 3)
                self.assertGreater(
                    harness.compare_images(base_img, burst[-1])['changed_ratio'],
                    0.01,
                )


class TestTier1F9ProfileCreationShadow(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F9')
    @harness.target('host')
    def test_f9_elevated_card_renders_symmetric_shadow_halo(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f9.a01;\n'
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
                '    gd.setColor(Color.WHITE);\n'
                '    gd.setCornerRadius(24f);\n'
                '    card.setBackground(gd);\n'
                '    card.setElevation(24f);\n'
                '    FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(200, 120);\n'
                '    lp.leftMargin = 80; lp.topMargin = 260;\n'
                '    root.addView(card, lp);\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f9-card-') as ws:
            snap = ws.root / 'card.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f9.a01',
                java_src,
                frames=6,
                extra_env={'SHIRAZ_CANVAS': 'auto', 'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            img = harness.load_image_rgba(snap)
            halo = harness.check_shadow_halo(img, (80, 260, 200, 120))
            self.assertTrue(halo['has_halo'], halo)
            self.assertGreater(halo['darkening_delta'], 1.0)
            self.assertLess(halo['lr_asymmetry'], 3.0)
            self.assertGreaterEqual(halo['bottom_darkening'], halo['top_darkening'] - 1.0)

    @harness.tier(1)
    @harness.feature('F9')
    @harness.target('host')
    def test_f9_tinted_rounded_gradient_drawable_preserves_shadow(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f9.a02;\n'
                'import android.app.Activity;\n'
                'import android.content.res.ColorStateList;\n'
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
                '    gd.setColor(Color.WHITE);\n'
                '    gd.setCornerRadius(24f);\n'
                '    gd.setTintList(ColorStateList.valueOf(0xFFE8F0FE));\n'
                '    card.setBackground(gd);\n'
                '    card.setElevation(20f);\n'
                '    FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(200, 120);\n'
                '    lp.leftMargin = 80; lp.topMargin = 260;\n'
                '    root.addView(card, lp);\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f9-tint-') as ws:
            snap = ws.root / 'tinted.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f9.a02',
                java_src,
                frames=6,
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            halo = harness.check_shadow_halo(harness.load_image_rgba(snap), (80, 260, 200, 120))
            self.assertTrue(halo['has_halo'], halo)
            self.assertGreater(halo['darkening_delta'], 1.0)

    @harness.tier(1)
    @harness.feature('F9')
    @harness.target('host')
    def test_f9_elevated_button_in_padded_container_unclipped_halo(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f9.a03;\n'
                'import android.app.Activity;\n'
                'import android.graphics.Color;\n'
                'import android.graphics.drawable.GradientDrawable;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.FrameLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    FrameLayout outer = new FrameLayout(this);\n'
                '    outer.setBackgroundColor(0xFFF4F4F4);\n'
                '    FrameLayout box = new FrameLayout(this);\n'
                '    box.setPadding(40, 40, 40, 40);\n'
                '    View btn = new View(this);\n'
                '    GradientDrawable gd = new GradientDrawable();\n'
                '    gd.setColor(Color.WHITE);\n'
                '    gd.setCornerRadius(16f);\n'
                '    btn.setBackground(gd);\n'
                '    btn.setElevation(18f);\n'
                '    box.addView(btn, new FrameLayout.LayoutParams(180, 64));\n'
                '    FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(260, 144);\n'
                '    lp.leftMargin = 50; lp.topMargin = 200;\n'
                '    outer.addView(box, lp);\n'
                '    setContentView(outer);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f9-pad-') as ws:
            snap = ws.root / 'pad.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f9.a03',
                java_src,
                frames=6,
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            halo = harness.check_shadow_halo(harness.load_image_rgba(snap), (90, 240, 180, 64))
            self.assertGreater(halo['left_darkening'], 0.25)
            self.assertGreater(halo['right_darkening'], 0.25)
            self.assertGreater(halo['top_darkening'], 0.25)
            self.assertGreater(halo['bottom_darkening'], 0.25)

    @harness.tier(1)
    @harness.feature('F9')
    @harness.target('host')
    def test_f9_higher_elevation_produces_stronger_shadow_than_low(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f9.a04;\n'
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
                '    View a = new View(this);\n'
                '    GradientDrawable g1 = new GradientDrawable();\n'
                '    g1.setColor(Color.WHITE); g1.setCornerRadius(16f);\n'
                '    a.setBackground(g1); a.setElevation(4f);\n'
                '    FrameLayout.LayoutParams lpa = new FrameLayout.LayoutParams(120, 80);\n'
                '    lpa.leftMargin = 120; lpa.topMargin = 100;\n'
                '    root.addView(a, lpa);\n'
                '    View c2 = new View(this);\n'
                '    GradientDrawable g2 = new GradientDrawable();\n'
                '    g2.setColor(Color.WHITE); g2.setCornerRadius(16f);\n'
                '    c2.setBackground(g2); c2.setElevation(32f);\n'
                '    FrameLayout.LayoutParams lpb = new FrameLayout.LayoutParams(120, 80);\n'
                '    lpb.leftMargin = 120; lpb.topMargin = 380;\n'
                '    root.addView(c2, lpb);\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f9-elev-') as ws:
            snap = ws.root / 'elev.ppm'
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f9.a04',
                java_src,
                frames=6,
                extra_env={'SHIRAZ_PRESENT_SNAPSHOT': str(snap)},
            )
            self.assertEqual(res.returncode, 0, stderr)
            img = harness.load_image_rgba(snap)
            halo_a = harness.check_shadow_halo(img, (120, 100, 120, 80), band_px=32)
            halo_b = harness.check_shadow_halo(img, (120, 380, 120, 80), band_px=32)
            self.assertTrue(halo_b['has_halo'], halo_b)
            self.assertGreater(halo_b['darkening_delta'], halo_a['darkening_delta'])

    @harness.tier(1)
    @harness.feature('F9')
    @harness.target('device')
    def test_f9_device_delta_create_profile_shadow_halo(self) -> None:
        with harness.TempWorkspace(prefix='t1-f9-dev-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                _device_open_delta_create_profile(client)
                _, _, png_bytes = client.screenshot(ws.root / 'profile.png')
                img = harness.parse_png_rgba(png_bytes)
                bbox = _delta_profile_card_bbox(img, with_osk=False)
                halo = harness.check_shadow_halo(img, bbox)
                self.assertTrue(halo['has_halo'], halo)
                self.assertGreater(halo['darkening_delta'], 1.0, halo)
                self.assertLess(halo['lr_asymmetry'], 5.0, halo)
                logs = device_probe.find_latest_session_logs('chat.delta')
                if logs:
                    tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                    self.assertNotIn('NativeGpu', tail)


class TestTier1F10SearchKeyboardPersistence(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F10')
    @harness.target('host')
    def test_f10_search_button_expands_searchview_and_requests_ime(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f10.a01;\n'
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
                '    Button btn = new Button(this);\n'
                '    btn.setText("Search");\n'
                '    final SearchView sv = new SearchView(this);\n'
                '    sv.setIconifiedByDefault(true);\n'
                '    sv.setLayoutParams(new LinearLayout.LayoutParams(-1, 120));\n'
                '    btn.setLayoutParams(new LinearLayout.LayoutParams(-1, 120));\n'
                '    btn.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        sv.setIconified(false);\n'
                '        sv.requestFocus();\n'
                '      }\n'
                '    });\n'
                '    root.addView(btn);\n'
                '    root.addView(sv);\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f10-src-') as ws:
            script = ws.root / 'tap.txt'
            script.write_text('3 down 180 60\n4 up 180 60\n', encoding='utf-8')
            res, _stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f10.a01',
                java_src,
                frames=20,
                extra_env={
                    'SHIRAZ_TRACE_FRAMES': '1',
                    'SHIRAZ_TRACE_INPUT': '1',
                    'SHIRAZ_INPUT_SCRIPT': str(script),
                },
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertIn('SHIRAZ_IME_REQUEST action=show attached=true focused=true', stderr)
            show_idx = stderr.rfind('SHIRAZ_IME_REQUEST action=show')
            self.assertEqual(stderr.find('SHIRAZ_IME_REQUEST action=hide', show_idx), -1)

    @harness.tier(1)
    @harness.feature('F10')
    @harness.target('host')
    def test_f10_ime_viewport_shrink_retains_search_focus(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f10.a02;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.LinearLayout;\n'
                'import android.widget.SearchView;\n'
                'public class MainActivity extends Activity {\n'
                '  private SearchView sv;\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    root.setOrientation(LinearLayout.VERTICAL);\n'
                '    sv = new SearchView(this);\n'
                '    sv.setIconified(false);\n'
                '    sv.addOnLayoutChangeListener(new View.OnLayoutChangeListener() {\n'
                '      public void onLayoutChange(View v, int l, int t, int r, int bm, '
                'int ol, int ot, int or, int ob) {\n'
                '        if (sv.hasFocus()) System.out.println("SEARCH_FOCUS_RETAINED_OK");\n'
                '      }\n'
                '    });\n'
                '    root.addView(sv, new LinearLayout.LayoutParams(-1, 120));\n'
                '    setContentView(root);\n'
                '    sv.post(new Runnable() { public void run() { sv.requestFocus(); } });\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f10-vp-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('resize 360 360\n', encoding='utf-8')
            res, stdout, stderr = _run_synthetic_apk(
                self,
                ws,
                'test.e2e.t1.f10.a02',
                java_src,
                frames=20,
                config_changes='orientation|screenSize|smallestScreenSize|keyboardHidden',
                extra_env={
                    'SHIRAZ_TRACE_FRAMES': '1',
                    'SHIRAZ_TRACE_INPUT': '1',
                    'SHIRAZ_LIVE_INPUT': str(live),
                },
            )
            self.assertEqual(res.returncode, 0, stderr)
            self.assertTrue(
                'SHIRAZ_IME_VIEWPORT 360x360' in stderr
                or 'SHIRAZ_RESIZE applied=360x360' in stderr,
                stderr,
            )
            self.assertIn('SEARCH_FOCUS_RETAINED_OK', stdout)
            self.assertNotIn('SHIRAZ_IME_REQUEST action=hide', stderr)

    @harness.tier(1)
    @harness.feature('F10')
    @harness.target('host')
    def test_f10_searchview_receives_text_after_viewport_shrink(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f10.a03;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.widget.LinearLayout;\n'
                'import android.widget.SearchView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    final SearchView sv = new SearchView(this);\n'
                '    sv.setIconified(false);\n'
                '    sv.setOnQueryTextListener(new SearchView.OnQueryTextListener() {\n'
                '      public boolean onQueryTextSubmit(String q) { return true; }\n'
                '      public boolean onQueryTextChange(String q) {\n'
                '        System.out.println("QUERY_CHANGE:" + q);\n'
                '        return true;\n'
                '      }\n'
                '    });\n'
                '    root.addView(sv, new LinearLayout.LayoutParams(-1, 120));\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f10-txt-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('down 180 20\nup 180 20\nresize 360 360\n', encoding='utf-8')
            apk, sha = _compile_and_build_apk(
                self,
                ws,
                'test.e2e.t1.f10.a03',
                java_src,
                config_changes='orientation|screenSize|smallestScreenSize|keyboardHidden',
            )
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
                env=_headless_env(ws, {'SHIRAZ_LIVE_INPUT': str(live)}),
            )
            err_log = SHIRAZ_ROOT / 'build' / 'runs' / sha / 'stderr.log'
            w_dead = time.monotonic() + 10.0
            while time.monotonic() < w_dead and proc.poll() is None:
                if err_log.is_file() and 'SHIRAZ_WINDOW' in err_log.read_text(errors='ignore'):
                    break
                time.sleep(0.02)
            time.sleep(0.1)
            with live.open('a', encoding='utf-8') as fh:
                fh.write('text "delta"\n')
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('QUERY_CHANGE:delta', stdout)

    @harness.tier(1)
    @harness.feature('F10')
    @harness.target('host')
    def test_f10_searchview_submits_query_on_enter_key(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f10.a04;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.widget.LinearLayout;\n'
                'import android.widget.SearchView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    final SearchView sv = new SearchView(this);\n'
                '    sv.setIconified(false);\n'
                '    sv.setOnQueryTextListener(new SearchView.OnQueryTextListener() {\n'
                '      public boolean onQueryTextSubmit(String q) {\n'
                '        System.out.println("QUERY_SUBMIT:" + q);\n'
                '        return true;\n'
                '      }\n'
                '      public boolean onQueryTextChange(String q) { return true; }\n'
                '    });\n'
                '    root.addView(sv, new LinearLayout.LayoutParams(-1, 120));\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f10-sub-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('down 180 20\nup 180 20\n', encoding='utf-8')
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t1.f10.a04', java_src)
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
                env=_headless_env(ws, {'SHIRAZ_LIVE_INPUT': str(live)}),
            )
            err_log = SHIRAZ_ROOT / 'build' / 'runs' / sha / 'stderr.log'
            w_dead = time.monotonic() + 10.0
            while time.monotonic() < w_dead and proc.poll() is None:
                if err_log.is_file() and 'SHIRAZ_WINDOW' in err_log.read_text(errors='ignore'):
                    break
                time.sleep(0.02)
            time.sleep(0.1)
            with live.open('a', encoding='utf-8') as fh:
                fh.write('text "query"\nkeydown "Return"\nkeyup "Return"\n')
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('QUERY_SUBMIT:query', stdout)

    @harness.tier(1)
    @harness.feature('F10')
    @harness.target('device')
    def test_f10_device_delta_search_opens_and_keeps_osk_visible(self) -> None:
        with harness.TempWorkspace(prefix='t1-f10-dev-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                client.tap(0.84, 0.07)
                opened = False
                samples: List[bool] = []
                deadline = time.monotonic() + 2.5
                while time.monotonic() < deadline:
                    vis = bool(client.status().get('keyboard_visible'))
                    if vis:
                        opened = True
                    if opened:
                        samples.append(vis)
                    time.sleep(0.25)
                self.assertTrue(opened, 'spectre-keyboard did not open on search tap')
                self.assertTrue(all(samples), f'OSK dismissed unexpectedly: {samples}')
                self.assertTrue(device_probe.get_osk_visible())
                _, _, shot = client.screenshot(ws.root / 'search_osk.png')
                self.assertTrue(harness.is_region_non_black(harness.parse_png_rgba(shot)))


class TestTier1F11SavedMessagesTextInput(unittest.TestCase):
    @harness.tier(1)
    @harness.feature('F11')
    @harness.target('host')
    def test_f11_edittext_input_connection_and_text_commit(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f11.a01;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.inputmethod.EditorInfo;\n'
                'import android.view.inputmethod.InputConnection;\n'
                'import android.widget.EditText;\n'
                'import android.widget.LinearLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    final EditText et = new EditText(this);\n'
                '    et.setLayoutParams(new LinearLayout.LayoutParams(-1, 140));\n'
                '    root.addView(et);\n'
                '    setContentView(root);\n'
                '    InputConnection ic = et.onCreateInputConnection(new EditorInfo());\n'
                '    if (et.onCheckIsTextEditor() && ic != null) {\n'
                '      System.out.println("INPUT_CONN_NONNULL");\n'
                '    }\n'
                '    et.postDelayed(new Runnable() {\n'
                '      public void run() {\n'
                '        System.out.println("EDITTEXT_VALUE:" + et.getText().toString());\n'
                '      }\n'
                '    }, 300);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f11-ic-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('down 180 70\nup 180 70\n', encoding='utf-8')
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t1.f11.a01', java_src)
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
                fh.write('text "Saved note 123"\n')
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('INPUT_CONN_NONNULL', stdout)
            self.assertIn('EDITTEXT_VALUE:Saved note 123', stdout)

    @harness.tier(1)
    @harness.feature('F11')
    @harness.target('host')
    def test_f11_edittext_ime_action_send_on_return(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f11.a02;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.view.KeyEvent;\n'
                'import android.view.inputmethod.EditorInfo;\n'
                'import android.widget.EditText;\n'
                'import android.widget.LinearLayout;\n'
                'import android.widget.TextView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    final EditText et = new EditText(this);\n'
                '    et.setImeOptions(EditorInfo.IME_ACTION_SEND);\n'
                '    et.setOnEditorActionListener(new TextView.OnEditorActionListener() {\n'
                '      public boolean onEditorAction(TextView v, int actionId, KeyEvent ev) {\n'
                '        if (ev != null && ev.getAction() != KeyEvent.ACTION_DOWN) return true;\n'
                '        System.out.println("SUBMITTED:" + v.getText().toString());\n'
                '        return true;\n'
                '      }\n'
                '    });\n'
                '    root.addView(et, new LinearLayout.LayoutParams(-1, 140));\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f11-snd-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('down 180 70\nup 180 70\n', encoding='utf-8')
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t1.f11.a02', java_src)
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
                fh.write('text "ping"\nkeydown "Return"\nkeyup "Return"\n')
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('SUBMITTED:ping', stdout)

    @harness.tier(1)
    @harness.feature('F11')
    @harness.target('host')
    def test_f11_saved_messages_type_and_send_button_clears_input(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f11.a03;\n'
                'import android.app.Activity;\n'
                'import android.graphics.Color;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.widget.Button;\n'
                'import android.widget.EditText;\n'
                'import android.widget.LinearLayout;\n'
                'import android.widget.TextView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    root.setOrientation(LinearLayout.VERTICAL);\n'
                '    root.setBackgroundColor(Color.WHITE);\n'
                '    final TextView transcript = new TextView(this);\n'
                '    transcript.setTextColor(Color.BLACK);\n'
                '    transcript.setBackgroundColor(0xFFCCE8CC);\n'
                '    root.addView(transcript, new LinearLayout.LayoutParams(-1, 200));\n'
                '    final EditText et = new EditText(this);\n'
                '    root.addView(et, new LinearLayout.LayoutParams(-1, 140));\n'
                '    Button send = new Button(this);\n'
                '    send.setText("Send");\n'
                '    send.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        String msg = et.getText().toString();\n'
                '        transcript.setText(msg);\n'
                '        et.setText("");\n'
                '        System.out.println("SENT:" + msg);\n'
                '        if (et.getText().length() == 0) System.out.println("EDITTEXT_CLEARED");\n'
                '      }\n'
                '    });\n'
                '    root.addView(send, new LinearLayout.LayoutParams(-1, 120));\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f11-btn-') as ws:
            live = ws.root / 'live.txt'
            snap = ws.root / 'sent.ppm'
            live.write_text('down 180 270\nup 180 270\n', encoding='utf-8')
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t1.f11.a03', java_src)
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
                env=_headless_env(
                    ws, {'SHIRAZ_LIVE_INPUT': str(live), 'SHIRAZ_PRESENT_SNAPSHOT': str(snap)}
                ),
            )
            _wait_for_window_ready(sha, proc)
            with live.open('a', encoding='utf-8') as fh:
                fh.write('text "hello world"\ndown 180 400\nup 180 400\n')
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('SENT:hello world', stdout)
            self.assertIn('EDITTEXT_CLEARED', stdout)
            img = harness.load_image_rgba(snap)
            self.assertTrue(harness.is_region_non_black(img, region=(10, 10, 300, 150)))

    @harness.tier(1)
    @harness.feature('F11')
    @harness.target('host')
    def test_f11_edittext_backspace_edits_cleanly_without_duplication(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t1.f11.a04;\n'
                'import android.app.Activity;\n'
                'import android.os.Bundle;\n'
                'import android.widget.EditText;\n'
                'import android.widget.LinearLayout;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    LinearLayout root = new LinearLayout(this);\n'
                '    final EditText et = new EditText(this);\n'
                '    root.addView(et, new LinearLayout.LayoutParams(-1, 140));\n'
                '    setContentView(root);\n'
                '    et.postDelayed(new Runnable() {\n'
                '      public void run() {\n'
                '        System.out.println("FINAL_TEXT=" + et.getText().toString());\n'
                '      }\n'
                '    }, 300);\n'
                '  }\n'
                '}\n'
            )
        }
        with harness.TempWorkspace(prefix='t1-f11-bsp-') as ws:
            live = ws.root / 'live.txt'
            live.write_text('down 180 70\nup 180 70\n', encoding='utf-8')
            apk, sha = _compile_and_build_apk(self, ws, 'test.e2e.t1.f11.a04', java_src)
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
                fh.write('text "abcz"\nkeydown "Backspace"\nkeyup "Backspace"\ntext "d"\n')
                fh.flush()
            rc = proc.wait(timeout=30.0)
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr)
            self.assertIn('FINAL_TEXT=abcd', stdout)

    @harness.tier(1)
    @harness.feature('F11')
    @harness.target('device')
    def test_f11_device_delta_saved_messages_input_and_submit(self) -> None:
        with harness.TempWorkspace(prefix='t1-f11-dev-') as ws:
            with device_probe.PhoneDebugClient() as client:
                device_probe.preflight_unlocked_screen(client, wake=True)
                _device_launch_and_ready('chat.delta')
                client.tap(0.5, 0.28)
                time.sleep(0.35)
                client.tap(0.45, 0.94)
                time.sleep(0.3)
                self.assertTrue(bool(client.status().get('keyboard_visible')))
                _, _, before_bytes = client.screenshot(ws.root / 'before.png')
                # Tap OSK character area + send button.
                client.tap(0.5, 0.72)
                time.sleep(0.15)
                client.tap(0.92, 0.56)
                time.sleep(0.4)
                _, _, after_bytes = client.screenshot(ws.root / 'after.png')
                diff = harness.compare_images(
                    harness.parse_png_rgba(before_bytes),
                    harness.parse_png_rgba(after_bytes),
                    region=(0, 200, 1080, 900),
                )
                self.assertGreater(diff['changed_ratio'], 0.01)
                logs = device_probe.find_latest_session_logs('chat.delta')
                if logs:
                    tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                    for bad_re in (
                        r'FATAL EXCEPTION',
                        r'NullPointerException',
                        r'IndexOutOfBoundsException',
                        r'InputConnection.*Exception',
                        r'shirazCommitText.*error',
                    ):
                        self.assertNotRegex(tail, bad_re)
