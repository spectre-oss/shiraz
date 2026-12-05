# SPDX-License-Identifier: GPL-3.0-only
"""Tier 3 E2E acceptance tests: 23 pairwise cross-feature tests covering F1-F16."""

from __future__ import annotations

import hashlib
import json
import math
import os
from pathlib import Path
import shlex
import shutil
import socket
import struct
import subprocess
import sys
import time
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple
import unittest

sys.dont_write_bytecode = True

_ACCEPT_DIR = Path(__file__).resolve().parent
if str(_ACCEPT_DIR) not in sys.path:
    sys.path.insert(0, str(_ACCEPT_DIR))

import device_probe  # noqa: E402
import harness  # noqa: E402

_SCHEME_V2 = 0x7109871A
_ALG_RSA_PKCS1_SHA256 = 0x0103
_ALG_ECDSA_SHA256 = 0x0201
_ANDROID_JAR = harness.SHIRAZ_ROOT / '.deps' / 'android-sdk' / 'android.jar'
_DX_BIN = (
    harness.SHIRAZ_ROOT / 'context' / 'art_standalone' / 'out' / 'host' / 'linux-x86' / 'bin' / 'dx'
)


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
    if not _ANDROID_JAR.is_file() or not _DX_BIN.is_file():
        raise unittest.SkipTest('android.jar or dx host tool not present')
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
            str(_ANDROID_JAR),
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
        [str(_DX_BIN), '--dex', '--min-sdk-version=27', f'--output={dex_path}', str(cls_dir)],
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
    apk_path = ws.root / f'{package.replace(".", "_")}_unsigned.apk'
    harness.build_apk(
        apk_path,
        manifest_bytes=manifest,
        dex_bytes=dex_path.read_bytes(),
        extra_files=extra_files,
    )
    sha = hashlib.sha256(apk_path.read_bytes()).hexdigest()
    run_dir = harness.SHIRAZ_ROOT / 'build' / 'runs' / sha
    data_dir = harness.SHIRAZ_ROOT / 'data' / 'apps' / package
    test_case.addCleanup(lambda d=run_dir: shutil.rmtree(d, ignore_errors=True))
    test_case.addCleanup(lambda d=data_dir: shutil.rmtree(d, ignore_errors=True))
    return apk_path, sha


def _read_run_logs(sha: str) -> Tuple[str, str]:
    run_dir = harness.SHIRAZ_ROOT / 'build' / 'runs' / sha
    out_p = run_dir / 'stdout.log'
    err_p = run_dir / 'stderr.log'
    stdout = out_p.read_text(encoding='utf-8', errors='replace') if out_p.is_file() else ''
    stderr = err_p.read_text(encoding='utf-8', errors='replace') if err_p.is_file() else ''
    return stdout, stderr


def _wait_for_run_log(
    sha: str,
    proc: Any,
    log_name: str,
    token: str,
    timeout: float = 10.0,
) -> bool:
    log_path = harness.SHIRAZ_ROOT / 'build' / 'runs' / sha / log_name
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline and proc.poll() is None:
        if log_path.is_file() and token in log_path.read_text(encoding='utf-8', errors='ignore'):
            return True
        time.sleep(0.02)
    return log_path.is_file() and token in log_path.read_text(encoding='utf-8', errors='ignore')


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


def _sign_apk_v2(
    raw_apk: Path,
    dest_apk: Path,
    work_dir: Path,
    *,
    alg: str = 'rsa',
    alg_id: int = _ALG_RSA_PKCS1_SHA256,
) -> Path:
    key = work_dir / f'{alg}.key'
    pem = work_dir / f'{alg}.pem'
    crt = work_dir / f'{alg}.der'
    if alg == 'rsa':
        gen_cmd = [
            'openssl',
            'genpkey',
            '-algorithm',
            'RSA',
            '-pkeyopt',
            'rsa_keygen_bits:2048',
            '-out',
            str(key),
        ]
    else:
        gen_cmd = [
            'openssl',
            'genpkey',
            '-algorithm',
            'EC',
            '-pkeyopt',
            'ec_paramgen_curve:prime256v1',
            '-out',
            str(key),
        ]
    subprocess.run(gen_cmd, check=True, capture_output=True)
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
            f'/CN={alg}',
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
    signed_data = _lp(_lp(struct.pack('<I', alg_id) + _lp(digest))) + _lp(_lp(cert_der)) + _lp(b'')
    sig = subprocess.run(
        ['openssl', 'dgst', '-sha256', '-sign', str(key)],
        input=signed_data,
        check=True,
        capture_output=True,
    ).stdout
    signer = _lp(signed_data) + _lp(_lp(struct.pack('<I', alg_id) + _lp(sig))) + _lp(spki)
    val = _lp(_lp(signer))
    pair = struct.pack('<QI', 4 + len(val), _SCHEME_V2) + val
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

    def send_only(self, obj: Mapping[str, Any]) -> None:
        self.f.write((json.dumps(dict(obj), separators=(',', ':')) + '\n').encode('utf-8'))

    def send_recv(self, obj: Mapping[str, Any]) -> Dict[str, Any]:
        self.f.write((json.dumps(dict(obj), separators=(',', ':')) + '\n').encode('utf-8'))
        line = self.f.readline()
        if not line:
            raise EOFError('Daemon closed resource_attach stream')
        return json.loads(line.decode('utf-8'))

    def read_push(self, timeout: float = 5.0) -> Dict[str, Any]:
        self.sock.settimeout(timeout)
        line = self.f.readline()
        if not line:
            raise EOFError('Daemon closed stream')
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


def _run_java_guest(
    ws: harness.TempWorkspace,
    class_name: str,
    java_src: str,
    *,
    env: Optional[Mapping[str, str]] = None,
    jvm_props: Sequence[str] = (),
    timeout: float = 30.0,
) -> subprocess.CompletedProcess[str]:
    framework_classes = harness.SHIRAZ_ROOT / 'build' / 'framework' / 'classes'
    libandroid = harness.SHIRAZ_ROOT / 'build' / 'libandroid.so'
    if not framework_classes.is_dir() or not libandroid.is_file():
        raise unittest.SkipTest('build/framework/classes or libandroid.so not built')
    core_jar = (
        harness.SHIRAZ_ROOT
        / 'context'
        / 'art_standalone'
        / 'out'
        / 'host'
        / 'common'
        / 'obj'
        / 'JAVA_LIBRARIES'
        / 'core-libart-hostdex_intermediates'
        / 'classes.jar'
    )
    cp_items = [str(framework_classes)]
    if core_jar.is_file():
        cp_items.append(str(core_jar))
    compile_cp = ':'.join(cp_items)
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
            compile_cp,
            '-d',
            str(cls_dir),
            str(src_path),
        ],
        check=True,
        capture_output=True,
        text=True,
        timeout=30.0,
    )
    run_env = dict(env or ws.env())
    lib_dir = str(harness.SHIRAZ_ROOT / 'build')
    art_lib = (
        harness.SHIRAZ_ROOT / 'context' / 'art_standalone' / 'out' / 'host' / 'linux-x86' / 'lib64'
    )
    lib_paths = [lib_dir]
    if art_lib.is_dir():
        lib_paths.append(str(art_lib))
    ld_prev = run_env.get('LD_LIBRARY_PATH', '')
    if ld_prev:
        lib_paths.append(ld_prev)
    joined_libs = ':'.join(lib_paths)
    run_env['LD_LIBRARY_PATH'] = joined_libs
    cmd = [
        'java',
        '-Xcheck:jni',
        f'-Djava.library.path={joined_libs}',
        *jvm_props,
        '-cp',
        f'{cls_dir}:{compile_cp}',
        class_name,
    ]
    return subprocess.run(
        cmd,
        env=run_env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=timeout,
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


@harness.tier(3)
class Tier3PairwiseTests(unittest.TestCase):
    """Cross-feature pairwise integration tests covering F1..F16."""

    @harness.feature('F1', 'F2')
    @harness.target('host')
    def test_t3_p01_multicall_bin_with_home_shiraz_fallback(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            home_shiraz = ws.home / 'shiraz'
            (home_shiraz / 'build').mkdir(parents=True)
            ver = (harness.SHIRAZ_ROOT / 'VERSION').read_text(encoding='utf-8').strip()
            (home_shiraz / 'VERSION').write_text(ver + '\n', encoding='utf-8')

            bin_dir = ws.root / 'local-bin'
            bin_dir.mkdir()
            cli_src = harness.rust_binary_path('shiraz-cli')
            dmn_src = harness.rust_binary_path('shiraz-daemon')
            (bin_dir / 'shiraz-daemon').symlink_to(dmn_src)
            (bin_dir / 'shiraz-ctl').symlink_to(cli_src)

            env = ws.env()
            env.pop('SHIRAZ_HOME', None)
            sock_path = ws.runtime_dir / 'shiraz' / 'control.sock'
            status_path = ws.runtime_dir / 'shiraz' / 'status.json'
            dmn_proc = subprocess.Popen(
                [str(bin_dir / 'shiraz-daemon'), '--no-prewarm', '--no-aot'],
                env=env,
                cwd=str(ws.root),
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            try:
                deadline = time.monotonic() + 15.0
                while time.monotonic() < deadline:
                    if sock_path.exists():
                        try:
                            rep = harness.ctl_socket_request(sock_path, {'cmd': 'status'})
                            if rep.get('ok'):
                                break
                        except OSError:
                            pass
                    time.sleep(0.05)
                ctl = subprocess.run(
                    [str(bin_dir / 'shiraz-ctl'), 'status'],
                    env=env,
                    cwd=str(ws.root),
                    capture_output=True,
                    text=True,
                    timeout=10.0,
                )
                self.assertEqual(ctl.returncode, 0, ctl.stderr)
                payload = json.loads(ctl.stdout)
                self.assertTrue(payload.get('ok'))
                self.assertTrue(status_path.is_file())
            finally:
                if sock_path.exists():
                    try:
                        harness.ctl_socket_request(sock_path, {'cmd': 'shutdown'}, timeout=2.0)
                    except OSError:
                        pass
                try:
                    dmn_proc.wait(timeout=5.0)
                except subprocess.TimeoutExpired:
                    dmn_proc.terminate()
                    dmn_proc.wait(timeout=3.0)

    @harness.feature('F1', 'F16')
    @harness.target('host')
    def test_t3_p02_install_apk_multicall_with_fenix_abi_desktop(self) -> None:
        with harness.TempWorkspace() as ws:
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
            apk = _sign_apk_v2(raw, ws.root / 'fenix.apk', ws.root)
            inst = harness.run_cli(
                [str(apk), '--no-aot'],
                argv0_name='shiraz-install-apk',
                env=env,
            )
            self.assertEqual(inst.returncode, 0, inst.stderr)
            info = json.loads(inst.stdout)
            desktop_text = Path(info['desktop_file']).read_text(encoding='utf-8')
            self.assertIn('shiraz-launch', desktop_text)
            listed = json.loads(harness.run_cli(['list-apps'], env=env).stdout)
            self.assertEqual([x['package'] for x in listed], ['org.mozilla.fenix'])

    @harness.feature('F1', 'F3')
    @harness.target('host')
    def test_t3_p03_rust_cli_version_parity_and_commit_guard(self) -> None:
        self.assertTrue(harness.rust_binaries_available())
        expected_ver = (harness.SHIRAZ_ROOT / 'VERSION').read_text(encoding='utf-8').strip()
        res = harness.run_cli(['--version'])
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn(expected_ver, res.stdout)
        guard = harness.run_commit_guard(timeout=90.0)
        self.assertEqual(guard.returncode, 0, guard.stderr or guard.stdout)

    @harness.feature('F2', 'F13')
    @harness.target('host')
    def test_t3_p04_daemon_restart_resets_resource_registry(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env) as d1:
                with _GuestResourceClient(d1.sock_path, 'chat.delta', os.getpid()) as g:
                    g.send_recv(
                        {
                            'op': 'register',
                            'kind': 'microphone',
                            'package': 'chat.delta',
                            'backend': 'linux_mobile',
                            'device': 'mic0',
                            'state': 'in_use',
                        }
                    )
                    listed_before = json.loads(harness.run_cli(['resources'], env=env).stdout)
                    self.assertEqual(len(listed_before['connections']), 1)
            with harness.start_daemon(env=env) as d2:
                listed = json.loads(harness.run_cli(['resources'], env=env).stdout)
                self.assertEqual(listed['connections'], [])
                self.assertEqual(d2.read_status_json().get('active_resources', []), [])

    @harness.feature('F2', 'F15')
    @harness.target('host')
    def test_t3_p05_daemon_install_ipc_with_signer_verification(self) -> None:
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
            )
            valid = _sign_apk_v2(raw, ws.root / 'valid.apk', ws.root)
            tampered_bytes = bytearray(valid.read_bytes())
            tampered_bytes[14] ^= 0x01
            bad = ws.root / 'bad.apk'
            bad.write_bytes(bytes(tampered_bytes))

            with harness.start_daemon(env=env) as daemon:
                r_bad = daemon.request({'cmd': 'install', 'apk': str(bad), 'compile_aot': False})
                self.assertFalse(r_bad.get('ok'))
                self.assertEqual(daemon.read_status_json().get('installed_apps', []), [])

                r_ok = daemon.request({'cmd': 'install', 'apk': str(valid), 'compile_aot': False})
                self.assertTrue(r_ok.get('ok'), r_ok)
                st_after = daemon.request({'cmd': 'status'})['status']
                apps = [a['package'] for a in st_after.get('installed_apps', [])]
                self.assertIn('org.mozilla.fenix', apps)

    @harness.feature('F3', 'F12')
    @harness.target('host')
    def test_t3_p06_commit_guard_and_resource_backends_boundary(self) -> None:
        guard = harness.run_commit_guard(timeout=90.0)
        self.assertEqual(guard.returncode, 0, guard.stderr or guard.stdout)
        cargo = harness.run_cargo_test('shiraz-resources')
        self.assertEqual(cargo.returncode, 0, cargo.stderr or cargo.stdout)
        backends_dir = harness.SHIRAZ_ROOT / 'native' / 'backends'
        for path in backends_dir.rglob('*'):
            if path.is_file():
                self.assertIn(path.suffix, ('.hpp', '.h', '.cpp', '.cc', '.c', '.inc'))

    @harness.feature('F4', 'F5')
    @harness.target('device')
    def test_t3_p07_device_osmand_dmabuf_and_frame_pacing(self) -> None:
        cfg = device_probe.default_device_config()
        remote_stats = f'/tmp/shiraz-t3p07-{os.getpid()}.txt'
        proc: Optional[subprocess.Popen[str]] = None
        with device_probe.PhoneDebugClient(cfg=cfg) as client:
            st = device_probe.preflight_unlocked_screen(client, wake=True)
            wl = str(st['wayland'])
            reg_dir, apk_path = _resolve_device_enrolled_apk(self, 'net.osmand.plus')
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
                w, h, png0 = client.screenshot()
                self.assertTrue(
                    harness.is_region_non_black(
                        harness.load_image_rgba(png0),
                        region=(0, 0, w, h),
                    )
                )
                client.swipe(0.65, 0.55, 0.30, 0.45, steps=10)
                stdout_s, stderr_s = proc.communicate(timeout=45.0)
                self.assertEqual(proc.returncode, 0, stderr_s + stdout_s)
                json_start = stdout_s.find('{')
                stderr = ''
                if json_start >= 0:
                    session_res = json.loads(stdout_s[json_start:])
                    apps = session_res.get('apps') or []
                    if apps:
                        stderr = str(apps[0].get('stderr') or '')
                if not stderr:
                    logs = device_probe.find_latest_session_logs('net.osmand.plus')
                    self.assertIsNotNone(logs, 'OsmAnd~ session logs missing')
                    assert logs is not None
                    stderr = device_probe.read_remote_log_tail(logs['stderr_log'], lines=400)
                stats_text = device_probe.ssh_run(
                    f'cat {shlex.quote(remote_stats)}',
                    cfg=cfg,
                ).stdout
                self.assertIn('SHIRAZ_GPU device=', stderr)
                self.assertNotIn('SHIRAZ_RUNTIME_FATAL zero-copy', stderr)
                self.assertNotIn('DMA-BUF import failed', stderr)
                self.assertNotIn('consumer-fallback', stderr)
                self.assertNotRegex(stderr, r'SHIRAZ_EGL_ZERO_COPY.*mode=readback')
                stats = harness.parse_frame_stats(file_source=stats_text, stderr_text=stderr)
                self.assertIsNotNone(
                    stats['summary'],
                    f'Missing SHIRAZ_FRAME_STATS: {stderr[-300:]}',
                )
                assert stats['summary'] is not None
                self.assertGreaterEqual(len(stats['samples']), 30)
                self.assertGreaterEqual(stats['summary']['presented'], 10)
                self.assertGreater(stats['summary']['present_fps'], 15.0)
                self.assertLess(stats['summary']['frame_p95_ms'], 50.0)
                self.assertLess(stats['summary']['present_interval_p95_ms'], 66.7)
            finally:
                if proc is not None and proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=5.0)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait(timeout=3.0)
                device_probe.ssh_run(f'rm -f {shlex.quote(remote_stats)}', cfg=cfg, check=False)
                device_probe.shiraz_ctl(['stop', 'net.osmand.plus'], cfg=cfg, check=False)

    @harness.feature('F4', 'F7')
    @harness.target('host')
    def test_t3_p08_gpu_zero_copy_surface_and_image_crop(self) -> None:
        rgba = bytearray()
        for y in range(16):
            for x in range(16):
                if x < 8 and y < 8:
                    rgba.extend((240, 40, 40, 255))
                elif x >= 8 and y >= 8:
                    rgba.extend((40, 220, 40, 255))
                else:
                    rgba.extend((40, 40, 220, 255))
        png_bytes = harness.build_png_rgba(16, 16, bytes(rgba))

        src = (
            'import android.graphics.*;\n'
            'import java.io.*;\n'
            'public final class ZeroCopyCropTest {\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  if (shiraz.runtime.HostOs.linux()) {\n'
            '   if (ShirazWindowDraw.MAC || !ShirazWindowDraw.ZERO_COPY_HOST) {\n'
            '    throw new AssertionError("Linux must use ZERO_COPY_HOST");\n'
            '   }\n'
            '  }\n'
            '  byte[] raw = java.nio.file.Files.readAllBytes(\n'
            '      new File(System.getProperty("shiraz.png")).toPath());\n'
            '  ImageDecoder.Source src = ImageDecoder.createSource(raw);\n'
            '  Bitmap bmp = ImageDecoder.decodeBitmap(src,\n'
            '      new ImageDecoder.OnHeaderDecodedListener() {\n'
            '   public void onHeaderDecoded(ImageDecoder d, ImageDecoder.ImageInfo info,\n'
            '       ImageDecoder.Source s) {\n'
            '    d.setTargetSize(8, 8);\n'
            '    d.setCrop(new Rect(4, 4, 8, 8));\n'
            '   }\n'
            '  });\n'
            '  if (bmp.getWidth() != 4 || bmp.getHeight() != 4) {\n'
            '   throw new AssertionError("crop size=" + bmp.getWidth() + "x" + bmp.getHeight());\n'
            '  }\n'
            '  int px = bmp.getPixel(2, 2);\n'
            '  if (((px >> 8) & 0xff) < 180) throw new AssertionError("wrong green px=" + px);\n'
            '  bmp.recycle();\n'
            '  System.out.println("ZERO_COPY_CROP_OK");\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            png_file = ws.root / 'quad.png'
            png_file.write_bytes(png_bytes)
            decoded = harness.load_image_rgba(png_bytes)
            cropped = harness.crop_rgba(decoded, 8, 8, 8, 8)
            self.assertEqual((cropped.width, cropped.height), (8, 8))
            res = _run_java_guest(
                ws,
                'ZeroCopyCropTest',
                src,
                jvm_props=[f'-Dshiraz.png={png_file}'],
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            self.assertIn('ZERO_COPY_CROP_OK', res.stdout.splitlines())

    @harness.feature('F5', 'F6')
    @harness.target('host')
    def test_t3_p09_frame_pacing_and_navigation_trace_telemetry(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t3.p09;\n'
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
                '      }\n'
                '    });\n'
                '    setContentView(v);\n'
                '  }\n'
                '}\n'
            ),
            'ChatActivity.java': (
                'package test.e2e.t3.p09;\n'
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
        with harness.TempWorkspace(prefix='t3-p09-') as ws:
            apk_path, sha = _compile_and_build_apk(
                self,
                ws,
                'test.e2e.t3.p09',
                java_src,
                extra_activities=('.ChatActivity',),
            )
            stats_path = ws.root / 'stats.txt'
            snap_path = harness.SHIRAZ_ROOT / 'build' / f'e2e-t3-p09-{os.getpid()}.ppm'
            snap_path.parent.mkdir(parents=True, exist_ok=True)
            snap_path.unlink(missing_ok=True)
            self.addCleanup(lambda p=snap_path: p.unlink(missing_ok=True))
            tap_script = ws.root / 'tap.txt'
            tap_script.write_text('2 down 180 320\n4 up 180 320\n', encoding='utf-8')
            res = harness.run_cli(
                [
                    'run',
                    str(apk_path),
                    '--no-sandbox',
                    '--width',
                    '360',
                    '--height',
                    '640',
                    '--frames',
                    '45',
                    '--timeout',
                    '30',
                    '--snapshot',
                    str(snap_path),
                ],
                env=_headless_env(
                    ws,
                    {
                        'SHIRAZ_TRACE_FRAMES': '1',
                        'SHIRAZ_FRAME_STATS': str(stats_path),
                        'SHIRAZ_INPUT_SCRIPT': str(tap_script),
                    },
                ),
                timeout=45.0,
            )
            _stdout, stderr = _read_run_logs(sha)
            self.assertEqual(res.returncode, 0, stderr + res.stderr)
            trace = harness.parse_trace_frames(stderr)
            nav_frames = trace['SHIRAZ_NAVIGATION_FRAME']
            self.assertGreaterEqual(len(nav_frames), 1, stderr)
            self.assertLess(nav_frames[0]['compose_present_ms'], 200)
            stats = harness.parse_frame_stats(file_source=stats_path, stderr_text=stderr)
            self.assertGreaterEqual(len(stats['samples']), 10)
            self.assertIsNotNone(stats['summary'], stderr)
            assert stats['summary'] is not None
            self.assertGreaterEqual(stats['summary']['presented'], 1)
            self.assertLess(stats['summary']['frame_p95_ms'], 100.0)
            self.assertTrue(harness.is_region_non_black(harness.load_image_rgba(snap_path)))

    @harness.feature('F6', 'F8')
    @harness.target('device')
    def test_t3_p10_device_deltachat_tap_and_menu_animation(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
            try:
                device_probe.ssh_run(
                    'XDG_RUNTIME_DIR=/run/user/1000 ~/.local/bin/shiraz-launch chat.delta',
                    timeout=35.0,
                )
                time.sleep(2.0)
                _, _, png0 = client.screenshot()
                img0 = harness.load_image_rgba(png0)
                client.tap(0.93, 0.07)
                burst = [harness.parse_png_rgba(client.screenshot()[2]) for _ in range(6)]
                time.sleep(0.30)
                _, _, png2 = client.screenshot()
                img_settled = harness.load_image_rgba(png2)
                diff02 = harness.compare_images(img0, img_settled)
                self.assertGreater(diff02['changed_ratio'], 0.01)
                self.assertTrue(
                    any(
                        harness.compare_images(img0, frame)['changed_ratio'] > 0.002
                        and harness.compare_images(frame, img_settled)['changed_ratio'] > 0.002
                        for frame in burst
                    ),
                    'Overflow menu snapped without intermediate animation frame',
                )
                client.tap(0.2, 0.5)
            finally:
                device_probe.shiraz_ctl(['stop', 'chat.delta'], check=False)

    @harness.feature('F7', 'F9')
    @harness.target('device')
    def test_t3_p11_device_deltachat_image_render_and_profile_shadow(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
            try:
                device_probe.ssh_run(
                    'XDG_RUNTIME_DIR=/run/user/1000 ~/.local/bin/shiraz-launch chat.delta',
                    timeout=35.0,
                )
                time.sleep(2.5)
                w, h, png0 = client.screenshot()
                img0 = harness.load_image_rgba(png0)
                self.assertTrue(
                    harness.is_region_non_black(img0, region=(0, 0, w, h), min_ratio=0.05)
                )
                self.assertGreater(harness.image_variance(img0), 10.0)
                avatar_crop = harness.crop_rgba(
                    img0,
                    0,
                    int(h * 0.12),
                    int(w * 0.25),
                    int(h * 0.60),
                )
                self.assertGreater(harness.image_variance(avatar_crop), 5.0)
                self.assertTrue(harness.is_region_non_black(avatar_crop, min_ratio=0.05))

                client.tap(0.93, 0.07)
                time.sleep(0.35)
                _, _, png_card = client.screenshot()
                img_card = harness.load_image_rgba(png_card)
                self.assertGreater(harness.compare_images(img0, img_card)['changed_ratio'], 0.005)
                halo = harness.check_shadow_halo(
                    img_card,
                    (int(w * 0.35), int(h * 0.08), int(w * 0.58), int(h * 0.32)),
                )
                self.assertLess(halo['lr_asymmetry'], 5.0, f'Asymmetric card shadow: {halo}')
                client.tap(0.2, 0.5)

                logs = device_probe.find_latest_session_logs('chat.delta')
                self.assertIsNotNone(logs, 'chat.delta session logs missing')
                assert logs is not None
                tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                self.assertIn('SHIRAZ_GPU device=', tail)
                for bad in (
                    'SIGSEGV',
                    'FATAL EXCEPTION',
                    'DecodeException',
                    'NativeGpu',
                    'consumer-fallback',
                ):
                    self.assertNotIn(bad, tail)
            finally:
                device_probe.shiraz_ctl(['stop', 'chat.delta'], check=False)

    @harness.feature('F8', 'F10')
    @harness.target('host')
    def test_t3_p12_modal_dismissal_preserves_ime_viewport(self) -> None:
        java_src = {
            'MainActivity.java': (
                'package test.e2e.t3.p12;\n'
                'import android.app.Activity;\n'
                'import android.app.Dialog;\n'
                'import android.content.Context;\n'
                'import android.os.Bundle;\n'
                'import android.view.View;\n'
                'import android.view.inputmethod.InputMethodManager;\n'
                'import android.widget.Button;\n'
                'import android.widget.LinearLayout;\n'
                'import android.widget.SearchView;\n'
                'import android.widget.TextView;\n'
                'public class MainActivity extends Activity {\n'
                '  protected void onCreate(Bundle b) {\n'
                '    super.onCreate(b);\n'
                '    final LinearLayout root = new LinearLayout(this);\n'
                '    root.setOrientation(LinearLayout.VERTICAL);\n'
                '    final SearchView sv = new SearchView(this);\n'
                '    sv.setIconified(false);\n'
                '    sv.setOnQueryTextListener(new SearchView.OnQueryTextListener() {\n'
                '      public boolean onQueryTextSubmit(String q) { return true; }\n'
                '      public boolean onQueryTextChange(String q) {\n'
                '        System.out.println("MODAL_IME_QUERY:" + q);\n'
                '        return true;\n'
                '      }\n'
                '    });\n'
                '    root.addView(sv, new LinearLayout.LayoutParams(-1, 120));\n'
                '    Button modalBtn = new Button(this);\n'
                '    modalBtn.setText("Modal");\n'
                '    modalBtn.setOnClickListener(new View.OnClickListener() {\n'
                '      public void onClick(View v) {\n'
                '        final Dialog d = new Dialog(MainActivity.this);\n'
                '        TextView msg = new TextView(MainActivity.this);\n'
                '        msg.setText("Modal");\n'
                '        d.setContentView(msg);\n'
                '        d.show();\n'
                '        System.out.println("DIALOG_SHOWN=true");\n'
                '        root.postDelayed(new Runnable() {\n'
                '          public void run() {\n'
                '            d.dismiss();\n'
                '            System.out.println("DIALOG_DISMISSED=true");\n'
                '          }\n'
                '        }, 40);\n'
                '        root.postDelayed(new Runnable() {\n'
                '          public void run() {\n'
                '            InputMethodManager imm = (InputMethodManager)\n'
                '                getSystemService(Context.INPUT_METHOD_SERVICE);\n'
                '            System.out.println(\n'
                '                "POST_DISMISS_STATE FOCUS=" + sv.hasFocus()\n'
                '                + " IMM=" + (imm != null && imm.isAcceptingText())\n'
                '                + " QUERY=" + sv.getQuery().toString()\n'
                '                + " H=" + root.getHeight());\n'
                '          }\n'
                '        }, 300);\n'
                '      }\n'
                '    });\n'
                '    root.addView(modalBtn, new LinearLayout.LayoutParams(-1, 120));\n'
                '    setContentView(root);\n'
                '  }\n'
                '}\n'
            ),
        }
        with harness.TempWorkspace(prefix='t3-p12-') as ws:
            apk_path, sha = _compile_and_build_apk(
                self,
                ws,
                'test.e2e.t3.p12',
                java_src,
                config_changes=(
                    'orientation|screenSize|smallestScreenSize|screenLayout|keyboardHidden'
                ),
            )
            live = ws.root / 'live.txt'
            live.write_text('down 180 20\nup 180 20\n', encoding='utf-8')
            proc = harness.popen_cli(
                [
                    'run',
                    str(apk_path),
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
                env=_headless_env(
                    ws,
                    {
                        'SHIRAZ_TRACE_FRAMES': '1',
                        'SHIRAZ_TRACE_INPUT': '1',
                        'SHIRAZ_LIVE_INPUT': str(live),
                    },
                ),
            )
            try:
                _wait_for_run_log(sha, proc, 'stderr.log', 'SHIRAZ_IME_REQUEST action=show')
                with live.open('a', encoding='utf-8') as fh:
                    fh.write('down 180 180\nup 180 180\n')
                    fh.flush()
                _wait_for_run_log(sha, proc, 'stdout.log', 'DIALOG_DISMISSED=true')
                with live.open('a', encoding='utf-8') as fh:
                    fh.write('resize 360 360\ntext "after_modal"\n')
                    fh.flush()
                rc = proc.wait(timeout=35.0)
            finally:
                proc.close()
            stdout, stderr = _read_run_logs(sha)
            self.assertEqual(rc, 0, stderr + stdout)
            self.assertIn('SHIRAZ_IME_REQUEST action=show attached=true focused=true', stderr)
            self.assertTrue(
                'SHIRAZ_IME_VIEWPORT 360x360' in stderr
                or 'SHIRAZ_RESIZE applied=360x360' in stderr,
                stderr,
            )
            if 'SHIRAZ_RESIZE applied=360x360' in stderr:
                self.assertIn('recreated=false', stderr)
            self.assertIn('DIALOG_SHOWN=true', stdout)
            self.assertIn('DIALOG_DISMISSED=true', stdout)
            self.assertIn('MODAL_IME_QUERY:after_modal', stdout)
            self.assertIn(
                'POST_DISMISS_STATE FOCUS=true IMM=true QUERY=after_modal H=360',
                stdout,
            )

    @harness.feature('F10', 'F11')
    @harness.target('device')
    def test_t3_p13_device_deltachat_search_osk_and_text_submit(self) -> None:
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
                self.assertTrue(opened, 'spectre-keyboard did not open on Delta Chat search tap')
                post_open = samples[samples.index(True) :]
                self.assertGreaterEqual(len(post_open), 6, f'OSK dwell too short: {samples}')
                self.assertTrue(all(post_open), f'OSK dismissed during dwell: {samples}')
                self.assertTrue(device_probe.get_osk_visible())

                w, h, png_s0 = client.screenshot()
                client.tap(0.5, 0.72)
                time.sleep(0.25)
                _, _, png_s1 = client.screenshot()
                search_diff = harness.compare_images(
                    harness.parse_png_rgba(png_s0),
                    harness.parse_png_rgba(png_s1),
                    region=(0, 0, w, int(h * 0.16)),
                )
                self.assertGreater(search_diff['changed_ratio'], 0.001)

                client.tap(0.08, 0.07)
                time.sleep(0.35)
                client.tap(0.5, 0.28)
                time.sleep(0.4)
                client.tap(0.45, 0.94)
                time.sleep(0.35)
                self.assertTrue(bool(client.status().get('keyboard_visible')))
                _, _, pre_png = client.screenshot()
                client.tap(0.5, 0.72)
                time.sleep(0.15)
                client.tap(0.92, 0.56)
                time.sleep(0.4)
                _, _, post_png = client.screenshot()
                msg_diff = harness.compare_images(
                    harness.parse_png_rgba(pre_png),
                    harness.parse_png_rgba(post_png),
                    region=(0, int(h * 0.12), w, int(h * 0.45)),
                )
                self.assertGreater(msg_diff['changed_ratio'], 0.005)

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

    @harness.feature('F11', 'F14')
    @harness.target('device')
    def test_t3_p14_device_deltachat_text_input_and_pipewire_mic_coexist(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
            try:
                device_probe.ssh_run(
                    'XDG_RUNTIME_DIR=/run/user/1000 ~/.local/bin/shiraz-launch chat.delta',
                    timeout=35.0,
                )
                time.sleep(2.0)
                client.tap(0.5, 0.28)
                time.sleep(0.4)
                client.tap(0.45, 0.94)
                time.sleep(0.35)
                self.assertTrue(device_probe.get_osk_visible())
                self.assertTrue(bool(client.status().get('keyboard_visible')))
                client.tap(0.5, 0.72)
                self.assertIn(
                    'chat.delta',
                    device_probe.daemon_status().get('running_packages', []),
                )
                self.assertTrue(
                    device_probe.device_has_audio_source(node_name_substr='HiFi__Mic'),
                    'Poco F1 HiFi__Mic source missing while D-Bus OSK active',
                )
                self.assertIn('Sources:', device_probe.wpctl_status())
                self.assertTrue(device_probe.get_osk_visible())
                logs = device_probe.find_latest_session_logs('chat.delta')
                self.assertIsNotNone(logs, 'chat.delta session logs missing')
                assert logs is not None
                tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
                for bad in ('FATAL EXCEPTION', 'NullPointerException', 'SIGSEGV'):
                    self.assertNotIn(bad, tail)
            finally:
                try:
                    client.keyboard(False)
                except Exception:
                    pass
                device_probe.shiraz_ctl(['stop', 'chat.delta'], check=False)

    @harness.feature('F12', 'F13')
    @harness.target('host')
    def test_t3_p15_backend_env_selection_and_resource_registry(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env({'SHIRAZ_FORM_FACTOR': 'desktop'})
            with harness.start_daemon(env=env) as daemon:
                with _GuestResourceClient(daemon.sock_path, 'org.mozilla.fenix', os.getpid()) as g:
                    self.assertEqual(g.ack.get('backend'), 'linux_desktop')
                    reg = g.send_recv(
                        {
                            'op': 'register',
                            'kind': 'camera',
                            'package': 'org.mozilla.fenix',
                            'backend': 'linux_desktop',
                            'device': 'v4l2:/dev/video0',
                            'state': 'in_use',
                        }
                    )
                    cid = reg['connection_id']
                    listed = json.loads(
                        harness.run_cli(['resources'], argv0_name='shiraz-ctl', env=env).stdout
                    )
                    self.assertEqual(listed['connections'][0]['backend'], 'linux_desktop')
                    proc = harness.popen_cli(
                        ['stop-resource', '--id', cid],
                        argv0_name='shiraz-ctl',
                        env=env,
                    )
                    try:
                        push = g.read_push(timeout=5.0)
                        self.assertEqual(push['connection_id'], cid)
                        g.send_only({'op': 'stopped', 'connection_id': cid})
                        self.assertEqual(proc.wait(timeout=10.0), 0)
                    finally:
                        proc.close()
                    after = json.loads(
                        harness.run_cli(['resources'], argv0_name='shiraz-ctl', env=env).stdout
                    )
                    self.assertEqual(after['connections'][0]['state'], 'idle')

    @harness.feature('F13', 'F14')
    @harness.target('host')
    def test_t3_p16_live_audiorecord_stopped_by_shiraz_ctl(self) -> None:
        src = (
            'import android.media.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class LiveAudioStopTest {\n'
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
            '   int first = ar.read(buf, 0, buf.length);\n'
            '   if (first <= 0) throw new AssertionError("initial read=" + first);\n'
            '   System.out.println("READY_FOR_STOP");\n'
            '   System.out.flush();\n'
            '   int revRc = 0;\n'
            '   for (int i = 0; i < 60; i++) {\n'
            '    revRc = ar.read(buf, 0, buf.length);\n'
            '    if (revRc < 0) break;\n'
            '    Thread.sleep(50);\n'
            '   }\n'
            '   ar.release();\n'
            '   if (revRc != AudioRecord.ERROR_INVALID_OPERATION) {\n'
            '    throw new AssertionError("expected -3 on stop, got " + revRc);\n'
            '   }\n'
            '   System.out.println("REVOKED_OK");\n'
            '  } finally { CapturePermissions.install(null); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = _create_sine_alsa_env(ws)
            with harness.start_daemon(env=env) as daemon:
                env['SHIRAZ_PACKAGE'] = 'chat.delta'
                env['SHIRAZ_CONTROL_SOCKET'] = str(daemon.sock_path)
                proc = _popen_java_guest(
                    ws,
                    'LiveAudioStopTest',
                    src,
                    env=env,
                    jvm_props=[f'-Dshiraz.tdir={ws.root}'],
                )
                try:
                    assert proc.stdout is not None
                    ready_line = proc.stdout.readline().strip()
                    self.assertEqual(ready_line, 'READY_FOR_STOP')
                    listed = json.loads(
                        harness.run_cli(
                            ['resources', '--package', 'chat.delta', '--kind', 'microphone'],
                            argv0_name='shiraz-ctl',
                            env=env,
                        ).stdout
                    )
                    self.assertEqual(len(listed['connections']), 1)
                    self.assertEqual(listed['connections'][0]['state'], 'in_use')

                    stop_res = harness.run_cli(
                        ['stop-resource', '--package', 'chat.delta', '--kind', 'microphone'],
                        argv0_name='shiraz-ctl',
                        env=env,
                    )
                    self.assertEqual(stop_res.returncode, 0, stop_res.stderr)
                    out, err = proc.communicate(timeout=10.0)
                    self.assertEqual(proc.returncode, 0, err + out)
                    self.assertIn('REVOKED_OK', out.splitlines())
                finally:
                    if proc.poll() is None:
                        proc.kill()
                        proc.wait(timeout=3.0)

    @harness.feature('F12', 'F14')
    @harness.target('host')
    def test_t3_p17_backend_mic_routing_and_ogg_opus_capture(self) -> None:
        src = (
            'import android.media.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class BackendRoutingOpusTest {\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  File d = new File(System.getProperty("shiraz.tdir"));\n'
            '  Properties p = new Properties();\n'
            '  p.setProperty("permission.count", "1");\n'
            '  p.setProperty("permission.0", CapturePermissions.MICROPHONE);\n'
            '  CapturePermissions pol = new CapturePermissions(d, "RoutingApp", p);\n'
            '  CapturePermissions.install(pol);\n'
            '  try {\n'
            '   java.lang.reflect.Method dec = CapturePermissions.class.getDeclaredMethod(\n'
            '       "decide", String.class, String.class);\n'
            '   dec.setAccessible(true);\n'
            '   dec.invoke(pol, CapturePermissions.MICROPHONE, "foreground");\n'
            '   MediaRecorder mr = new MediaRecorder();\n'
            '   mr.setAudioSource(MediaRecorder.AudioSource.MIC);\n'
            '   mr.setOutputFormat(MediaRecorder.OutputFormat.OGG);\n'
            '   mr.setAudioEncoder(MediaRecorder.AudioEncoder.OPUS);\n'
            '   mr.setAudioSamplingRate(48000);\n'
            '   mr.setAudioChannels(1);\n'
            '   mr.setOutputFile(new File(d, "routed.ogg").getAbsolutePath());\n'
            '   mr.prepare(); mr.start();\n'
            '   System.out.println("RECORDING_ACTIVE"); System.out.flush();\n'
            '   Thread.sleep(600);\n'
            '   mr.stop(); mr.release();\n'
            '  } finally { CapturePermissions.install(null); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = _create_sine_alsa_env(ws)
            env['SHIRAZ_RESOURCE_BACKEND'] = 'linux_mobile'
            with harness.start_daemon(env=env) as daemon:
                env['SHIRAZ_PACKAGE'] = 'chat.delta'
                env['SHIRAZ_CONTROL_SOCKET'] = str(daemon.sock_path)
                proc = _popen_java_guest(
                    ws,
                    'BackendRoutingOpusTest',
                    src,
                    env=env,
                    jvm_props=[f'-Dshiraz.tdir={ws.root}'],
                )
                try:
                    assert proc.stdout is not None
                    self.assertEqual(proc.stdout.readline().strip(), 'RECORDING_ACTIVE')
                    listed = json.loads(
                        harness.run_cli(
                            ['resources'],
                            argv0_name='shiraz-ctl',
                            env=env,
                        ).stdout
                    )
                    self.assertEqual(len(listed['connections']), 1)
                    conn = listed['connections'][0]
                    self.assertEqual(conn['backend'], 'linux_mobile')
                    self.assertEqual(conn['device'], 'alsa:shiraz_test')
                    out, err = proc.communicate(timeout=10.0)
                    self.assertEqual(proc.returncode, 0, err + out)
                finally:
                    if proc.poll() is None:
                        proc.kill()
                        proc.wait(timeout=3.0)
            info = harness.inspect_audio_file(ws.root / 'routed.ogg')
            self.assertEqual(info.codec, 'opus')
            self.assertTrue(info.is_non_silent)

    @harness.feature('F13', 'F16')
    @harness.target('host')
    def test_t3_p18_multiapp_resource_isolation_fenix_vs_deltachat(self) -> None:
        helper = (
            'import json, os, socket, sys\n'
            's = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)\n'
            's.connect(sys.argv[1])\n'
            'f = s.makefile("rwb", buffering=0)\n'
            'f.write((json.dumps({"cmd":"resource_attach","package":"org.mozilla.fenix",'
            '"pid":os.getpid()}) + "\\n").encode())\n'
            'f.readline()\n'
            'cids = []\n'
            'for kind, dev in (("camera", "cam0"), ("audio_output", "spk0")):\n'
            ' f.write((json.dumps({"op":"register","kind":kind,"package":"org.mozilla.fenix",'
            '"backend":"linux_mobile","device":dev,"state":"in_use"}) + "\\n").encode())\n'
            ' cids.append(json.loads(f.readline().decode())["connection_id"])\n'
            'print(json.dumps(cids), flush=True)\n'
            'stopped = 0\n'
            'while stopped < 2:\n'
            ' ln = f.readline()\n'
            ' if not ln: break\n'
            ' msg = json.loads(ln.decode())\n'
            ' if msg.get("op") == "stop":\n'
            '  f.write((json.dumps({"op":"stopped","connection_id":msg["connection_id"]})'
            ' + "\\n").encode())\n'
            '  stopped += 1\n'
            'sys.stdin.read()\n'
        )
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env) as daemon:
                fx_proc = subprocess.Popen(
                    [sys.executable, '-B', '-c', helper, str(daemon.sock_path)],
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                )
                try:
                    assert fx_proc.stdout is not None
                    fx_cam_id, fx_aud_id = json.loads(fx_proc.stdout.readline())
                    with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as g_dc:
                        dc_mic = g_dc.send_recv(
                            {
                                'op': 'register',
                                'kind': 'microphone',
                                'package': 'chat.delta',
                                'backend': 'linux_mobile',
                                'device': 'mic0',
                                'state': 'in_use',
                            }
                        )
                        stop_res = harness.run_cli(
                            ['stop-resource', '--package', 'org.mozilla.fenix'],
                            argv0_name='shiraz-ctl',
                            env=env,
                        )
                        self.assertEqual(stop_res.returncode, 0, stop_res.stderr)
                        states = {
                            c['id']: c['state']
                            for c in json.loads(harness.run_cli(['resources'], env=env).stdout)[
                                'connections'
                            ]
                        }
                        self.assertEqual(states[fx_cam_id], 'idle')
                        self.assertEqual(states[fx_aud_id], 'idle')
                        self.assertEqual(states[dc_mic['connection_id']], 'in_use')
                finally:
                    for pipe in (fx_proc.stdin, fx_proc.stdout, fx_proc.stderr):
                        if pipe is not None:
                            try:
                                pipe.close()
                            except OSError:
                                pass
                    fx_proc.terminate()
                    fx_proc.wait(timeout=5.0)

    @harness.feature('F15', 'F16')
    @harness.target('host')
    def test_t3_p19_ecdsa_apk_signer_and_fenix_install_flow(self) -> None:
        with harness.TempWorkspace() as ws:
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
            ec_apk = _sign_apk_v2(
                raw,
                ws.root / 'fenix_ecdsa.apk',
                ws.root,
                alg='ec',
                alg_id=_ALG_ECDSA_SHA256,
            )
            ver = harness.run_cli(['verify-signature', str(ec_apk)])
            self.assertEqual(ver.returncode, 0, ver.stderr or ver.stdout)
            inst = harness.run_cli(
                [str(ec_apk), '--no-aot'],
                argv0_name='shiraz-install-apk',
                env=env,
            )
            self.assertEqual(inst.returncode, 0, inst.stderr or inst.stdout)
            tampered = bytearray(ec_apk.read_bytes())
            tampered[12] ^= 0x01
            bad_apk = ws.root / 'tampered_ecdsa.apk'
            bad_apk.write_bytes(bytes(tampered))
            self.assertNotEqual(harness.run_cli(['verify-signature', str(bad_apk)]).returncode, 0)

    @harness.feature('F3', 'F15')
    @harness.target('host')
    def test_t3_p20_registry_cargo_gate_and_commit_guard_hygiene(self) -> None:
        r1 = harness.run_cargo_test('shiraz-registry')
        self.assertEqual(r1.returncode, 0, r1.stderr or r1.stdout)
        r2 = harness.run_cargo_test('shiraz-apk')
        self.assertEqual(r2.returncode, 0, r2.stderr or r2.stdout)
        guard = harness.run_commit_guard(timeout=90.0)
        self.assertEqual(guard.returncode, 0, guard.stderr or guard.stdout)

    @harness.feature('F1', 'F5')
    @harness.target('device')
    def test_t3_p21_device_rust_launcher_and_osmand_runtime(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        chk = device_probe.ssh_run(
            'file -L ~/.local/bin/shiraz-launch && readlink -f ~/.local/bin/shiraz-launch'
        )
        self.assertIn('ELF', chk.stdout)
        self.assertNotIn('Python', chk.stdout)
        self.assertNotIn('/home/spectre/shiraz/bin/', chk.stdout)
        _check_sw_bin_untouched(self)
        try:
            device_probe.ssh_run(
                'XDG_RUNTIME_DIR=/run/user/1000 ~/.local/bin/shiraz-launch net.osmand.plus',
                timeout=35.0,
            )
            time.sleep(2.0)
            running = device_probe.daemon_status().get('running_packages', [])
            self.assertIn('net.osmand.plus', running)
        finally:
            device_probe.shiraz_ctl(['stop', 'net.osmand.plus'], check=False)

    @harness.feature('F14', 'F16')
    @harness.target('device')
    def test_t3_p22_device_firefox_launch_with_pipewire_mic_intact(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        status = device_probe.daemon_status()
        installed = [app.get('package') for app in status.get('installed_apps', [])]
        pkg = next(
            (p for p in ('org.mozilla.fenix', 'org.mozilla.firefox_beta') if p in installed),
            None,
        )
        self.assertIsNotNone(pkg, 'Firefox Nightly/Beta not installed on Poco F1')
        assert pkg is not None
        try:
            device_probe.ssh_run(
                f'XDG_RUNTIME_DIR=/run/user/1000 ~/.local/bin/shiraz-launch {pkg}',
                timeout=35.0,
            )
            time.sleep(2.0)
            self.assertTrue(device_probe.device_has_audio_source(node_name_substr='HiFi__Mic'))
            self.assertEqual(device_probe.daemon_status().get('state'), 'ready')
        finally:
            device_probe.shiraz_ctl(['stop', pkg], check=False)

    @harness.feature('F4', 'F9')
    @harness.target('host')
    def test_t3_p23_gpu_zero_copy_pipeline_and_shadow_halo_symmetry(self) -> None:
        src = (
            'import android.content.*;\n'
            'import android.content.res.*;\n'
            'import android.graphics.*;\n'
            'import android.graphics.drawable.*;\n'
            'import android.os.*;\n'
            'import android.view.*;\n'
            'import android.widget.*;\n'
            'import java.io.*;\n'
            'public final class ShadowHaloHostTest {\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  Looper.prepareMainLooper();\n'
            '  try {\n'
            '   if (shiraz.runtime.HostOs.linux() && !ShirazWindowDraw.ZERO_COPY_HOST) {\n'
            '    throw new AssertionError("expected ZERO_COPY_HOST");\n'
            '   }\n'
            '   Context ctx = new ContextWrapper(null) {\n'
            '    public Resources getResources() { return Resources.getSystem(); }\n'
            '    public Resources.Theme getTheme() { return Resources.getSystem().newTheme(); }\n'
            '   };\n'
            '   final FrameLayout root = new FrameLayout(ctx);\n'
            '   View card = new View(ctx);\n'
            '   GradientDrawable bg = new GradientDrawable();\n'
            '   bg.setColor(0xfff4f4f4);\n'
            '   bg.setCornerRadius(16f);\n'
            '   card.setBackground(bg);\n'
            '   card.setElevation(14f);\n'
            '   FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(120, 80);\n'
            '   lp.leftMargin = 60; lp.topMargin = 60;\n'
            '   root.addView(card, lp);\n'
            '   root.measure(\n'
            '       View.MeasureSpec.makeMeasureSpec(240, View.MeasureSpec.EXACTLY),\n'
            '       View.MeasureSpec.makeMeasureSpec(200, View.MeasureSpec.EXACTLY));\n'
            '   root.layout(0, 0, 240, 200);\n'
            '   final Surface surf = new Surface();\n'
            '   surf.shirazConfigure(240, 200, PixelFormat.RGBA_8888);\n'
            '   final boolean[] posted = {false};\n'
            '   Choreographer.getInstance().shirazDoFrame(System.nanoTime(), new Runnable() {\n'
            '    public void run() {\n'
            '     Canvas sc = surf.lockCanvas(null);\n'
            '     sc.drawColor(0xfffafafa);\n'
            '     root.draw(sc);\n'
            '     surf.unlockCanvasAndPost(sc);\n'
            '     posted[0] = true;\n'
            '    }\n'
            '   });\n'
            '   if (!posted[0]) throw new AssertionError("Choreographer surface draw missed");\n'
            '   Bitmap out = Bitmap.createBitmap(240, 200, Bitmap.Config.ARGB_8888);\n'
            '   out.eraseColor(0xfffafafa);\n'
            '   Canvas dst = Canvas.shirazScreen(out);\n'
            '   surf.shirazDraw(dst, 240, 200);\n'
            '   int[] px = new int[240 * 200];\n'
            '   out.getPixels(px, 0, 240, 0, 0, 240, 200);\n'
            '   String ppmPath = System.getProperty("shiraz.ppm");\n'
            '   try (FileOutputStream fos = new FileOutputStream(ppmPath)) {\n'
            '    fos.write("P6\\n240 200\\n255\\n".getBytes("US-ASCII"));\n'
            '    byte[] rgb = new byte[px.length * 3];\n'
            '    for (int i = 0; i < px.length; i++) {\n'
            '     rgb[i * 3] = (byte)((px[i] >> 16) & 0xff);\n'
            '     rgb[i * 3 + 1] = (byte)((px[i] >> 8) & 0xff);\n'
            '     rgb[i * 3 + 2] = (byte)(px[i] & 0xff);\n'
            '    }\n'
            '    fos.write(rgb);\n'
            '   }\n'
            '   out.recycle();\n'
            '   surf.release();\n'
            '   System.out.println("P23_SURFACE_OK");\n'
            '  } finally { Looper.shirazShutdownMain(); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            ppm = ws.root / 'shadow.ppm'
            res = _run_java_guest(
                ws,
                'ShadowHaloHostTest',
                src,
                jvm_props=[f'-Dshiraz.ppm={ppm}'],
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            self.assertIn('P23_SURFACE_OK', res.stdout.splitlines())
            img = harness.load_image_rgba(ppm)
            halo = harness.check_shadow_halo(img, (60, 60, 120, 80), band_px=16, margin_px=16)
            self.assertTrue(halo['has_halo'], f'Expected shadow halo: {halo}')
            self.assertLess(halo['lr_asymmetry'], 2.5, f'Shadow L/R asymmetric: {halo}')
