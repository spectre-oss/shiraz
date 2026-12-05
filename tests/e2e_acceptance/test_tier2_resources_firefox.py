# SPDX-License-Identifier: GPL-3.0-only
"""Tier 2 E2E acceptance tests for F12-F16 (boundaries, errors, negative cases)."""

from __future__ import annotations

import hashlib
import json
import math
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import time
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple
import unittest
import zipfile

sys.dont_write_bytecode = True

_ACCEPT_DIR = Path(__file__).resolve().parent
if str(_ACCEPT_DIR) not in sys.path:
    sys.path.insert(0, str(_ACCEPT_DIR))

import device_probe  # noqa: E402
import harness  # noqa: E402

_SCHEME_V2 = 0x7109871A
_ALG_RSA_PKCS1_SHA256 = 0x0103


def _lp(data: bytes) -> bytes:
    return struct.pack('<I', len(data)) + data


def _build_elf_stub(*, bits: int = 64, machine: int = 183) -> bytes:
    blob = bytearray(64)
    blob[:7] = b'\x7fELF' + bytes([2 if bits == 64 else 1, 1, 1])
    struct.pack_into('<HHI', blob, 16, 3, machine, 1)
    struct.pack_into('<H', blob, 52 if bits == 64 else 40, 64 if bits == 64 else 52)
    return bytes(blob)


def _build_manifest_xml(
    package: str,
    *,
    version_code: int = 1,
    version_name: str = '1.0',
    label: str = 'Browser',
) -> bytes:
    return (
        '<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
        f'package="{package}" android:versionCode="{version_code}" '
        f'android:versionName="{version_name}">\n'
        '  <uses-sdk android:minSdkVersion="24"/>\n'
        f'  <application android:label="{label}">\n'
        '    <activity android:name=".MainActivity" android:exported="true">\n'
        '      <intent-filter>\n'
        '        <action android:name="android.intent.action.MAIN"/>\n'
        '        <category android:name="android.intent.category.LAUNCHER"/>\n'
        '      </intent-filter>\n'
        '    </activity>\n'
        '  </application>\n'
        '</manifest>\n'
    ).encode('utf-8')


def _chunked_sha256(prefix: bytes, cd: bytes, eocd_patched: bytes) -> bytes:
    chunk_digests: List[bytes] = []
    for sec in (prefix, cd, eocd_patched):
        if not sec:
            h = hashlib.sha256()
            h.update(b'\xa5\x00\x00\x00\x00')
            chunk_digests.append(h.digest())
            continue
        for off in range(0, len(sec), 1024 * 1024):
            chunk = sec[off : off + 1024 * 1024]
            h = hashlib.sha256()
            h.update(b'\xa5')
            h.update(struct.pack('<I', len(chunk)))
            h.update(chunk)
            chunk_digests.append(h.digest())
    top = hashlib.sha256()
    top.update(b'\x5a')
    top.update(struct.pack('<I', len(chunk_digests)))
    for d in chunk_digests:
        top.update(d)
    return top.digest()


def _gen_rsa_identity(work_dir: Path, tag: str) -> Tuple[Path, bytes, bytes]:
    key = work_dir / f'{tag}.key'
    pem = work_dir / f'{tag}.pem'
    crt = work_dir / f'{tag}.der'
    if not key.is_file():
        subprocess.run(
            [
                'openssl',
                'genpkey',
                '-algorithm',
                'RSA',
                '-pkeyopt',
                'rsa_keygen_bits:2048',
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
                f'/CN={tag}',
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
    return key, crt.read_bytes(), spki


def _sign_rsa_v2(
    raw_apk: Path,
    dest_apk: Path,
    work_dir: Path,
    *,
    tag: str = 'rsa',
    override_sig: Optional[bytes] = None,
    override_spki: Optional[bytes] = None,
) -> Path:
    key, cert_der, spki = _gen_rsa_identity(work_dir, tag)
    raw = raw_apk.read_bytes()
    eocd_pos = raw.rfind(b'PK\x05\x06')
    cd_off = struct.unpack_from('<I', raw, eocd_pos + 16)[0]
    prefix, cd = raw[:cd_off], raw[cd_off:eocd_pos]
    eocd_orig = bytearray(raw[eocd_pos:])
    struct.pack_into('<I', eocd_orig, 16, cd_off)
    digest = _chunked_sha256(prefix, cd, bytes(eocd_orig))
    signed_data = (
        _lp(_lp(struct.pack('<I', _ALG_RSA_PKCS1_SHA256) + _lp(digest)))
        + _lp(_lp(cert_der))
        + _lp(b'')
    )
    sig = (
        override_sig
        if override_sig is not None
        else subprocess.run(
            ['openssl', 'dgst', '-sha256', '-sign', str(key)],
            input=signed_data,
            check=True,
            capture_output=True,
        ).stdout
    )
    pk = override_spki if override_spki is not None else spki
    signer = (
        _lp(signed_data) + _lp(_lp(struct.pack('<I', _ALG_RSA_PKCS1_SHA256) + _lp(sig))) + _lp(pk)
    )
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


def _create_sine_alsa_env(ws: harness.TempWorkspace, freq_hz: float = 440.0) -> Dict[str, str]:
    pcm_path = ws.root / 'input.pcm'
    samples = bytearray()
    for i in range(44100):
        val = int(12000 * math.sin(i * 2.0 * math.pi * freq_hz / 44100.0))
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
    capture_so = harness.SHIRAZ_ROOT / 'build' / 'libshiraz-capture.so'
    if not framework_classes.is_dir() or not capture_so.is_file():
        raise unittest.SkipTest('build/framework/classes or libshiraz-capture.so not built')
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


@harness.tier(2)
class Tier2ResourceArchitectureTests(unittest.TestCase):
    """F12 Tier 2: Backend fallback, invalid kinds/leases, and platform isolation."""

    @harness.feature('F12')
    @harness.target('host')
    def test_f12_t2_host_unknown_backend_env_falls_back_cleanly(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env({'SHIRAZ_RESOURCE_BACKEND': 'bogus_os', 'SHIRAZ_PLATFORM': 'unknown'})
            with harness.start_daemon(env=env) as daemon:
                with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as g:
                    self.assertTrue(g.ack.get('ok'))
                    self.assertEqual(g.ack.get('backend'), 'linux_mobile')

    @harness.feature('F12')
    @harness.target('host')
    def test_f12_t2_host_cli_rejects_unknown_resource_kind(self) -> None:
        with harness.TempWorkspace() as ws:
            env = ws.env()
            r1 = harness.run_cli(['resources', '--kind', 'quantum-mic'], env=env)
            self.assertNotEqual(r1.returncode, 0)
            r2 = harness.run_cli(['stop-resource', '--kind', 'quantum-mic'], env=env)
            self.assertNotEqual(r2.returncode, 0)

    @harness.feature('F12')
    @harness.target('host')
    def test_f12_t2_host_resource_attach_empty_package_fallback_and_invalid_op(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env) as daemon:
                with _GuestResourceClient(daemon.sock_path, '', os.getpid()) as g_empty:
                    self.assertTrue(g_empty.ack.get('ok'), g_empty.ack)
                    self.assertEqual(g_empty.ack.get('package'), '')
                    reg_empty = g_empty.send_recv(
                        {
                            'op': 'register',
                            'kind': 'microphone',
                            'package': '',
                            'backend': 'linux_mobile',
                            'device': 'mic',
                            'state': 'in_use',
                        }
                    )
                    self.assertTrue(reg_empty.get('ok'), reg_empty)
                    cid = reg_empty['connection_id']
                    listed_fb = json.loads(harness.run_cli(['resources'], env=env).stdout)
                    self.assertEqual(len(listed_fb['connections']), 1)
                    self.assertEqual(
                        listed_fb['connections'][0]['package'],
                        f'pid:{os.getpid()}',
                    )
                    unreg = g_empty.send_recv({'op': 'unregister', 'connection_id': cid})
                    self.assertTrue(unreg.get('ok'), unreg)

                with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as g:
                    missing_kind = g.send_recv({'op': 'register', 'package': 'chat.delta'})
                    self.assertFalse(missing_kind.get('ok'))
                    self.assertTrue(missing_kind.get('error'))
                    bad_kind = g.send_recv(
                        {
                            'op': 'register',
                            'kind': 'bogus_kind',
                            'package': 'chat.delta',
                            'backend': 'linux_mobile',
                            'device': 'mic',
                            'state': 'in_use',
                        }
                    )
                    self.assertFalse(bad_kind.get('ok'))
                    self.assertTrue(bad_kind.get('error'))
                    bad_op = g.send_recv({'op': 'bogus_op'})
                    self.assertFalse(bad_op.get('ok'))
                    self.assertTrue(bad_op.get('error'))
                    listed = json.loads(harness.run_cli(['resources'], env=env).stdout)
                    self.assertEqual(listed['connections'], [])

    @harness.feature('F12')
    @harness.target('host')
    def test_f12_t2_host_non_linux_backends_isolated_from_linux_headers(self) -> None:
        native_root = harness.SHIRAZ_ROOT / 'native' / 'backends'
        rust_root = (
            harness.SHIRAZ_ROOT
            / 'rust'
            / 'crates'
            / 'host'
            / 'shiraz-resources'
            / 'src'
            / 'backends'
        )
        for plat in ('darwin', 'win32', 'web'):
            for src_file in (native_root / plat).iterdir():
                if src_file.is_file():
                    text = src_file.read_text(encoding='utf-8')
                    self.assertNotIn('<alsa/', text)
                    self.assertNotIn('<pipewire/', text)
            rust_text = (rust_root / f'{plat}.rs').read_text(encoding='utf-8')
            self.assertNotIn('linux_common', rust_text)

    @harness.feature('F12')
    @harness.target('host')
    def test_f12_t2_host_resources_without_daemon_fails_closed(self) -> None:
        with harness.TempWorkspace() as ws:
            res = harness.run_cli(['resources'], env=ws.env())
            self.assertNotEqual(res.returncode, 0)
            self.assertTrue(res.stderr.strip())


@harness.tier(2)
class Tier2ResourceTrackingAndStopTests(unittest.TestCase):
    """F13 Tier 2: Stop-resource error paths, timeouts, EOF cleanup, concurrency."""

    @harness.feature('F13')
    @harness.target('host')
    def test_f13_t2_host_stop_resource_without_selector_fails_closed(self) -> None:
        with harness.TempWorkspace() as ws:
            res = harness.run_cli(['stop-resource'], env=ws.env())
            self.assertNotEqual(res.returncode, 0)
            self.assertIn('--all', res.stderr)

    @harness.feature('F13')
    @harness.target('host')
    def test_f13_t2_host_stop_resource_unknown_id_preserves_active_leases(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env) as daemon:
                with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as g:
                    reg = g.send_recv(
                        {
                            'op': 'register',
                            'kind': 'microphone',
                            'package': 'chat.delta',
                            'backend': 'linux_mobile',
                            'device': 'mic0',
                            'state': 'in_use',
                        }
                    )
                    res = harness.run_cli(
                        ['stop-resource', '--id', 'res-microphone-999999'],
                        env=env,
                    )
                    self.assertEqual(res.returncode, 0, res.stderr)
                    body = json.loads(res.stdout)
                    self.assertTrue(body.get('ok'))
                    self.assertEqual(body.get('stopped_ids'), [])
                    after = json.loads(harness.run_cli(['resources'], env=env).stdout)
                    self.assertEqual(after['connections'][0]['id'], reg['connection_id'])
                    self.assertEqual(after['connections'][0]['state'], 'in_use')

    @harness.feature('F13')
    @harness.target('host')
    def test_f13_t2_host_unresponsive_guest_times_out_without_hanging_daemon(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env) as daemon:
                with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as g:
                    reg = g.send_recv(
                        {
                            'op': 'register',
                            'kind': 'camera',
                            'package': 'chat.delta',
                            'backend': 'linux_mobile',
                            'device': 'cam0',
                            'state': 'in_use',
                        }
                    )
                    cid = reg['connection_id']
                    res = harness.run_cli(
                        ['stop-resource', '--id', cid],
                        env=env,
                        timeout=10.0,
                    )
                    body = json.loads(res.stdout)
                    self.assertIn(cid, body.get('failed', []))
                    st = daemon.request({'cmd': 'status'})
                    self.assertTrue(st.get('ok'))

    @harness.feature('F13')
    @harness.target('host')
    def test_f13_t2_host_guest_socket_eof_auto_unregisters_orphaned_leases(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env) as daemon:
                g = _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid())
                g.send_recv(
                    {
                        'op': 'register',
                        'kind': 'microphone',
                        'package': 'chat.delta',
                        'backend': 'linux_mobile',
                        'device': 'mic',
                        'state': 'in_use',
                    }
                )
                g.send_recv(
                    {
                        'op': 'register',
                        'kind': 'camera',
                        'package': 'chat.delta',
                        'backend': 'linux_mobile',
                        'device': 'cam',
                        'state': 'in_use',
                    }
                )
                g.close()
                deadline = time.monotonic() + 5.0
                conns: List[Dict[str, Any]] = []
                while time.monotonic() < deadline:
                    listed = json.loads(harness.run_cli(['resources'], env=env).stdout)
                    conns = listed['connections']
                    if not conns:
                        break
                    time.sleep(0.05)
                self.assertEqual(conns, [])
                st = daemon.request({'cmd': 'status'})['status']
                self.assertEqual(st.get('active_resources', []), [])

    @harness.feature('F13')
    @harness.target('host')
    def test_f13_t2_host_concurrent_packages_stop_isolation_and_stop_all(self) -> None:
        helper = (
            'import json, os, socket, sys\n'
            's = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)\n'
            's.connect(sys.argv[1])\n'
            'f = s.makefile("rwb", buffering=0)\n'
            'f.write((json.dumps({"cmd":"resource_attach","package":"org.mozilla.fenix",'
            '"pid":os.getpid()}) + "\\n").encode())\n'
            'f.readline()\n'
            'f.write((json.dumps({"op":"register","kind":"camera","package":"org.mozilla.fenix",'
            '"backend":"linux_mobile","device":"cam","state":"in_use"}) + "\\n").encode())\n'
            'reg = json.loads(f.readline().decode())\n'
            'print(reg["connection_id"], flush=True)\n'
            'while True:\n'
            ' ln = f.readline()\n'
            ' if not ln: break\n'
            ' msg = json.loads(ln.decode())\n'
            ' if msg.get("op") == "stop":\n'
            '  f.write((json.dumps({"op":"stopped","connection_id":msg["connection_id"]})'
            ' + "\\n").encode())\n'
            '  break\n'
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
                    cid2 = fx_proc.stdout.readline().strip()
                    with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as g_dc:
                        r1 = g_dc.send_recv(
                            {
                                'op': 'register',
                                'kind': 'microphone',
                                'package': 'chat.delta',
                                'backend': 'linux_mobile',
                                'device': 'mic',
                                'state': 'in_use',
                            }
                        )
                        proc = harness.popen_cli(
                            ['stop-resource', '--package', 'chat.delta'],
                            env=env,
                        )
                        try:
                            push = g_dc.read_push(timeout=5.0)
                            self.assertEqual(push['connection_id'], r1['connection_id'])
                            g_dc.send_only({'op': 'stopped', 'connection_id': r1['connection_id']})
                            self.assertEqual(proc.wait(timeout=10.0), 0)
                        finally:
                            proc.close()

                        after_pkg = {
                            c['id']: c['state']
                            for c in json.loads(harness.run_cli(['resources'], env=env).stdout)[
                                'connections'
                            ]
                        }
                        self.assertEqual(after_pkg[r1['connection_id']], 'idle')
                        self.assertEqual(after_pkg[cid2], 'in_use')

                        stop_all = harness.run_cli(['stop-resource', '--all'], env=env)
                        self.assertEqual(stop_all.returncode, 0, stop_all.stderr)
                        after_all = {
                            c['id']: c['state']
                            for c in json.loads(harness.run_cli(['resources'], env=env).stdout)[
                                'connections'
                            ]
                        }
                        self.assertEqual(after_all[cid2], 'idle')
                finally:
                    for pipe in (fx_proc.stdin, fx_proc.stdout, fx_proc.stderr):
                        if pipe is not None:
                            try:
                                pipe.close()
                            except OSError:
                                pass
                    fx_proc.terminate()
                    fx_proc.wait(timeout=5.0)


@harness.tier(2)
class Tier2MicrophoneBoundaryTests(unittest.TestCase):
    """F14 Tier 2: Permission denials, background expiry, MediaRecorder/ALSA/EOS bounds."""

    @harness.feature('F14')
    @harness.target('host')
    def test_f14_t2_host_ungranted_mic_permission_denied_fail_closed(self) -> None:
        src = (
            'import android.media.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class DeniedMicTest {\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  File d = new File(System.getProperty("shiraz.tdir"));\n'
            '  Properties p = new Properties();\n'
            '  p.setProperty("permission.count", "1");\n'
            '  p.setProperty("permission.0", CapturePermissions.MICROPHONE);\n'
            '  CapturePermissions pol = new CapturePermissions(d, "DeniedApp", p);\n'
            '  CapturePermissions.install(pol);\n'
            '  try {\n'
            '   try {\n'
            '    new AudioRecord(1, 44100, 16, 2, 8192);\n'
            '    throw new AssertionError("expected SecurityException on AudioRecord");\n'
            '   } catch (SecurityException expected) {}\n'
            '   try {\n'
            '    NativeCapture.microphoneOpen(44100, 1);\n'
            '    throw new AssertionError("expected SecurityException on NativeCapture");\n'
            '   } catch (SecurityException expected) {}\n'
            '   java.lang.reflect.Method dec = CapturePermissions.class.getDeclaredMethod(\n'
            '       "decide", String.class, String.class);\n'
            '   dec.setAccessible(true);\n'
            '   dec.invoke(pol, CapturePermissions.MICROPHONE, "denied");\n'
            '   if (pol.granted(CapturePermissions.MICROPHONE) ||\n'
            '       !pol.wasDenied(CapturePermissions.MICROPHONE)) {\n'
            '    throw new AssertionError("denial state wrong");\n'
            '   }\n'
            '   System.out.println("DENIED_FAIL_CLOSED_OK");\n'
            '  } finally { CapturePermissions.install(null); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            env = _create_sine_alsa_env(ws)
            env['SHIRAZ_RESOURCE_DAEMON'] = '0'
            res = _run_java_guest(
                ws,
                'DeniedMicTest',
                src,
                env=env,
                jvm_props=[f'-Dshiraz.tdir={ws.root}'],
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            self.assertIn('DENIED_FAIL_CLOSED_OK', res.stdout.splitlines())
            props = (ws.root / 'privacy' / 'permissions.properties').read_text(encoding='utf-8')
            self.assertIn('denied', props)

    @harness.feature('F14')
    @harness.target('host')
    def test_f14_t2_host_background_expires_onetime_and_stops_capture(self) -> None:
        src = (
            'import android.media.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class OneTimeBgTest {\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  File d = new File(System.getProperty("shiraz.tdir"));\n'
            '  Properties p = new Properties();\n'
            '  p.setProperty("permission.count", "1");\n'
            '  p.setProperty("permission.0", CapturePermissions.MICROPHONE);\n'
            '  CapturePermissions pol = new CapturePermissions(d, "BgApp", p);\n'
            '  CapturePermissions.install(pol);\n'
            '  try {\n'
            '   java.lang.reflect.Method dec = CapturePermissions.class.getDeclaredMethod(\n'
            '       "decide", String.class, String.class);\n'
            '   dec.setAccessible(true);\n'
            '   dec.invoke(pol, CapturePermissions.MICROPHONE, "once");\n'
            '   AudioRecord ar = new AudioRecord(1, 44100, 16, 2, 8192);\n'
            '   ar.startRecording();\n'
            '   pol.setForeground(false);\n'
            '   if (ar.getRecordingState() != AudioRecord.RECORDSTATE_STOPPED) {\n'
            '    throw new AssertionError("expected RECORDSTATE_STOPPED");\n'
            '   }\n'
            '   byte[] buf = new byte[1024];\n'
            '   int rc = ar.read(buf, 0, buf.length);\n'
            '   if (rc != AudioRecord.ERROR_INVALID_OPERATION) {\n'
            '    throw new AssertionError("expected -3 got " + rc);\n'
            '   }\n'
            '   pol.setForeground(true);\n'
            '   if (pol.granted(CapturePermissions.MICROPHONE)) {\n'
            '    throw new AssertionError("once grant must not survive background");\n'
            '   }\n'
            '   ar.release();\n'
            '   System.out.println("BG_EXPIRE_OK");\n'
            '  } finally { CapturePermissions.install(null); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            env = _create_sine_alsa_env(ws)
            env['SHIRAZ_RESOURCE_DAEMON'] = '0'
            res = _run_java_guest(
                ws,
                'OneTimeBgTest',
                src,
                env=env,
                jvm_props=[f'-Dshiraz.tdir={ws.root}'],
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            self.assertIn('BG_EXPIRE_OK', res.stdout.splitlines())
            hist = (ws.root / 'privacy' / 'access-history.log').read_text(encoding='utf-8')
            self.assertIn('one-time-expired', hist)

    @harness.feature('F14')
    @harness.target('host')
    def test_f14_t2_host_mediarecorder_invalid_params_and_state_machine(self) -> None:
        src = (
            'import android.media.*;\n'
            'import java.io.*;\n'
            'public final class RecorderBoundsTest {\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  MediaRecorder r = new MediaRecorder();\n'
            '  try { r.setAudioSamplingRate(7999); throw new AssertionError("rate"); }\n'
            '  catch (IllegalArgumentException ok) {}\n'
            '  try { r.setAudioChannels(0); throw new AssertionError("ch0"); }\n'
            '  catch (IllegalArgumentException ok) {}\n'
            '  try { r.setAudioChannels(3); throw new AssertionError("ch3"); }\n'
            '  catch (IllegalArgumentException ok) {}\n'
            '  try { r.setAudioEncodingBitRate(5999); throw new AssertionError("br"); }\n'
            '  catch (IllegalArgumentException ok) {}\n'
            '  try { r.start(); throw new AssertionError("start unprepared"); }\n'
            '  catch (IllegalStateException ok) {}\n'
            '  try { r.stop(); throw new AssertionError("stop unstarted"); }\n'
            '  catch (IllegalStateException ok) {}\n'
            '  r.setAudioSource(MediaRecorder.AudioSource.MIC);\n'
            '  r.setOutputFormat(MediaRecorder.OutputFormat.OGG);\n'
            '  r.setOutputFile(new File(System.getProperty("shiraz.tdir"), "bad.ogg").getPath());\n'
            '  try {\n'
            '   r.setAudioEncoder(MediaRecorder.AudioEncoder.AAC);\n'
            '   r.prepare();\n'
            '   throw new AssertionError("OGG+AAC");\n'
            '  } catch (UnsupportedOperationException ok) {}\n'
            '  r.release();\n'
            '  System.out.println("REC_BOUNDS_OK");\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            res = _run_java_guest(
                ws,
                'RecorderBoundsTest',
                src,
                jvm_props=[f'-Dshiraz.tdir={ws.root}'],
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            self.assertIn('REC_BOUNDS_OK', res.stdout.splitlines())

    @harness.feature('F14')
    @harness.target('host')
    def test_f14_t2_host_missing_alsa_device_and_pfd_output_boundary(self) -> None:
        src = (
            'import android.media.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class AlsaAndFdBoundaryTest {\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  File d = new File(System.getProperty("shiraz.tdir"));\n'
            '  Properties p = new Properties();\n'
            '  p.setProperty("permission.count", "1");\n'
            '  p.setProperty("permission.0", CapturePermissions.MICROPHONE);\n'
            '  CapturePermissions pol = new CapturePermissions(d, "BoundaryApp", p);\n'
            '  CapturePermissions.install(pol);\n'
            '  try {\n'
            '   java.lang.reflect.Method dec = CapturePermissions.class.getDeclaredMethod(\n'
            '       "decide", String.class, String.class);\n'
            '   dec.setAccessible(true);\n'
            '   dec.invoke(pol, CapturePermissions.MICROPHONE, "foreground");\n'
            '   if ("1".equals(System.getenv("SHIRAZ_TEST_BAD_DEV"))) {\n'
            '    AudioRecord ar = new AudioRecord(1, 44100, 16, 2, 8192);\n'
            '    try {\n'
            '     ar.startRecording();\n'
            '     throw new AssertionError("expected device failure");\n'
            '    } catch (RuntimeException expected) {\n'
            '     System.out.println("BAD_DEV_OK");\n'
            '    } finally { ar.release(); }\n'
            '   } else {\n'
            '    File out = new File(d, "fd_voice.ogg");\n'
            '    try (FileOutputStream fos = new FileOutputStream(out)) {\n'
            '     MediaRecorder mr = new MediaRecorder();\n'
            '     mr.setAudioSource(MediaRecorder.AudioSource.MIC);\n'
            '     mr.setOutputFormat(MediaRecorder.OutputFormat.OGG);\n'
            '     mr.setAudioEncoder(MediaRecorder.AudioEncoder.OPUS);\n'
            '     mr.setAudioSamplingRate(48000);\n'
            '     mr.setAudioChannels(1);\n'
            '     mr.setOutputFile(fos.getFD());\n'
            '     mr.prepare(); mr.start(); Thread.sleep(240); mr.stop(); mr.release();\n'
            '    }\n'
            '    System.out.println("FD_OUT_OK");\n'
            '   }\n'
            '  } finally { CapturePermissions.install(null); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            bad_env = ws.env(
                {
                    'SHIRAZ_FORCE_ALSA_CAPTURE': '1',
                    'SHIRAZ_CAPTURE_AUDIO_DEVICE': 'nonexistent_shiraz_dev_xyz',
                    'SHIRAZ_RESOURCE_DAEMON': '0',
                    'SHIRAZ_TEST_BAD_DEV': '1',
                }
            )
            r_bad = _run_java_guest(
                ws,
                'AlsaAndFdBoundaryTest',
                src,
                env=bad_env,
                jvm_props=[f'-Dshiraz.tdir={ws.root}'],
            )
            self.assertEqual(r_bad.returncode, 0, r_bad.stderr + r_bad.stdout)
            self.assertIn('BAD_DEV_OK', r_bad.stdout.splitlines())
            hist = (ws.root / 'privacy' / 'access-history.log').read_text(encoding='utf-8')
            self.assertIn('device-unavailable', hist)

            good_env = _create_sine_alsa_env(ws)
            good_env['SHIRAZ_RESOURCE_DAEMON'] = '0'
            r_fd = _run_java_guest(
                ws,
                'AlsaAndFdBoundaryTest',
                src,
                env=good_env,
                jvm_props=[f'-Dshiraz.tdir={ws.root}'],
            )
            self.assertEqual(r_fd.returncode, 0, r_fd.stderr + r_fd.stdout)
            self.assertIn('FD_OUT_OK', r_fd.stdout.splitlines())
            info = harness.inspect_audio_file(ws.root / 'fd_voice.ogg')
            self.assertEqual(info.codec, 'opus')
            self.assertTrue(info.is_non_silent)

    @harness.feature('F14')
    @harness.target('host')
    def test_f14_t2_host_ogg_opus_short_tail_and_resampling_boundary(self) -> None:
        src = (
            'import android.media.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class OpusResampleShortTest {\n'
            ' static void rec(File f, int rate) throws Exception {\n'
            '  MediaRecorder r = new MediaRecorder();\n'
            '  r.setAudioSource(MediaRecorder.AudioSource.MIC);\n'
            '  r.setOutputFormat(MediaRecorder.OutputFormat.OGG);\n'
            '  r.setAudioEncoder(MediaRecorder.AudioEncoder.OPUS);\n'
            '  r.setAudioSamplingRate(rate);\n'
            '  r.setAudioChannels(1);\n'
            '  r.setOutputFile(f.getAbsolutePath());\n'
            '  r.prepare(); r.start(); Thread.sleep(150); r.stop(); r.release();\n'
            ' }\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  File d = new File(System.getProperty("shiraz.tdir"));\n'
            '  Properties p = new Properties();\n'
            '  p.setProperty("permission.count", "1");\n'
            '  p.setProperty("permission.0", CapturePermissions.MICROPHONE);\n'
            '  CapturePermissions pol = new CapturePermissions(d, "ShortOpus", p);\n'
            '  CapturePermissions.install(pol);\n'
            '  try {\n'
            '   java.lang.reflect.Method dec = CapturePermissions.class.getDeclaredMethod(\n'
            '       "decide", String.class, String.class);\n'
            '   dec.setAccessible(true);\n'
            '   dec.invoke(pol, CapturePermissions.MICROPHONE, "foreground");\n'
            '   rec(new File(d, "short16.ogg"), 16000);\n'
            '   rec(new File(d, "short44.ogg"), 44100);\n'
            '  } finally { CapturePermissions.install(null); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            env = _create_sine_alsa_env(ws)
            env['SHIRAZ_RESOURCE_DAEMON'] = '0'
            res = _run_java_guest(
                ws,
                'OpusResampleShortTest',
                src,
                env=env,
                jvm_props=[f'-Dshiraz.tdir={ws.root}'],
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            for name in ('short16.ogg', 'short44.ogg'):
                info = harness.inspect_audio_file(ws.root / name)
                self.assertEqual(info.codec, 'opus')
                self.assertGreater(info.duration_sec, 0.0)
                self.assertGreater(info.n_samples, 0)

    @harness.feature('F14')
    @harness.target('device')
    def test_f14_t2_device_no_stuck_input_stream_when_idle_and_clean_logs(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        streams = device_probe.device_active_input_streams()
        stuck = [
            s
            for s in streams
            if 'shiraz'
            in (
                f"{s.get('node_name', '')} "
                f"{s.get('application_name', '')} "
                f"{s.get('node_description', '')}"
            ).lower()
        ]
        self.assertEqual(stuck, [], f'Orphaned shiraz input streams remain: {stuck}')
        logs = device_probe.find_latest_session_logs('chat.delta')
        if logs and logs.get('stderr_log'):
            tail = device_probe.read_remote_log_tail(logs['stderr_log'], lines=200)
            self.assertNotIn('Microphone is unavailable', tail)


@harness.tier(2)
class Tier2ApkSignerSecurityTests(unittest.TestCase):
    """F15 Tier 2: Tampered APKs, forged DER signatures, ABI mismatch, signer rotation."""

    @harness.feature('F15')
    @harness.target('host')
    def test_f15_t2_host_tampered_apk_content_rejected(self) -> None:
        with harness.TempWorkspace() as ws:
            raw = harness.build_apk(
                ws.root / 'raw.apk',
                manifest_bytes=_build_manifest_xml('org.mozilla.fenix'),
            )
            signed = _sign_rsa_v2(raw, ws.root / 'signed.apk', ws.root)
            tampered = bytearray(signed.read_bytes())
            tampered[14] ^= 0x01
            bad_apk = ws.root / 'tampered.apk'
            bad_apk.write_bytes(bytes(tampered))
            res = harness.run_cli(['verify-signature', str(bad_apk)])
            self.assertNotEqual(res.returncode, 0)
            self.assertIn('digest', res.stderr.lower())

    @harness.feature('F15')
    @harness.target('host')
    def test_f15_t2_host_forged_signature_rejected(self) -> None:
        with harness.TempWorkspace() as ws:
            raw = harness.build_apk(
                ws.root / 'raw.apk',
                manifest_bytes=_build_manifest_xml('org.mozilla.fenix'),
            )
            forged = _sign_rsa_v2(
                raw,
                ws.root / 'forged.apk',
                ws.root,
                override_sig=b'FORGED_SIGNATURE_BYTES',
            )
            res = harness.run_cli(['verify-signature', str(forged)])
            self.assertNotEqual(res.returncode, 0)

    @harness.feature('F15')
    @harness.target('host')
    def test_f15_t2_host_mismatched_leaf_cert_vs_spki_rejected(self) -> None:
        with harness.TempWorkspace() as ws:
            raw = harness.build_apk(
                ws.root / 'raw.apk',
                manifest_bytes=_build_manifest_xml('org.mozilla.fenix'),
            )
            _k2, _c2, spki2 = _gen_rsa_identity(ws.root, 'other_key')
            mismatch = _sign_rsa_v2(
                raw,
                ws.root / 'mismatch.apk',
                ws.root,
                override_spki=spki2,
            )
            res = harness.run_cli(['verify-signature', str(mismatch)])
            self.assertNotEqual(res.returncode, 0)
            self.assertIn('SubjectPublicKeyInfo', res.stderr)

    @harness.feature('F15')
    @harness.target('host')
    def test_f15_t2_host_abi_mismatch_arm64_dir_with_x86_64_elf_rejected(self) -> None:
        with harness.TempWorkspace() as ws:
            apk = harness.build_apk(
                ws.root / 'bad_abi.apk',
                manifest_bytes=_build_manifest_xml('org.mozilla.fenix'),
                extra_files={'lib/arm64-v8a/libxul.so': _build_elf_stub(bits=64, machine=62)},
            )
            res = harness.run_cli(['inspect', str(apk)])
            self.assertNotEqual(res.returncode, 0)
            self.assertIn('disagrees with ELF', res.stderr)

    @harness.feature('F15')
    @harness.target('host')
    def test_f15_t2_host_upgrade_with_changed_signer_rejected(self) -> None:
        with harness.TempWorkspace() as ws:
            env = ws.env()
            raw1 = harness.build_apk(
                ws.root / 'r1.apk',
                manifest_bytes=_build_manifest_xml('org.mozilla.fenix', version_code=1),
            )
            raw2 = harness.build_apk(
                ws.root / 'r2.apk',
                manifest_bytes=_build_manifest_xml('org.mozilla.fenix', version_code=2),
            )
            apk1 = _sign_rsa_v2(raw1, ws.root / 'v1.apk', ws.root, tag='signer1')
            apk2 = _sign_rsa_v2(raw2, ws.root / 'v2.apk', ws.root, tag='signer2')
            self.assertEqual(
                harness.run_cli(['install-app', str(apk1), '--no-aot'], env=env).returncode,
                0,
            )
            up = harness.run_cli(['install-app', str(apk2), '--no-aot'], env=env)
            self.assertNotEqual(up.returncode, 0)
            self.assertIn('signer changed', up.stderr.lower())


@harness.tier(2)
class Tier2FirefoxInstallBoundaryTests(unittest.TestCase):
    """F16 Tier 2: Missing APK, malformed ZIPs, unregistered launch, downgrade, RSS."""

    @harness.feature('F16')
    @harness.target('host')
    def test_f16_t2_host_install_nonexistent_apk_fails_closed(self) -> None:
        with harness.TempWorkspace() as ws:
            res = harness.run_cli(
                [str(ws.root / 'does-not-exist.apk'), '--no-aot'],
                argv0_name='shiraz-install-apk',
                env=ws.env(),
            )
            self.assertNotEqual(res.returncode, 0)

    @harness.feature('F16')
    @harness.target('host')
    def test_f16_t2_host_malformed_traversal_and_missing_manifest_rejected(self) -> None:
        with harness.TempWorkspace() as ws:
            trav = ws.root / 'trav.apk'
            with zipfile.ZipFile(trav, 'w') as zf:
                zf.writestr('AndroidManifest.xml', _build_manifest_xml('org.mozilla.fenix'))
                zf.writestr('classes.dex', harness.build_dex())
                zf.writestr('../escape.txt', b'evil')
            self.assertNotEqual(harness.run_cli(['inspect', str(trav)]).returncode, 0)

            no_man = ws.root / 'no_man.apk'
            with zipfile.ZipFile(no_man, 'w') as zf:
                zf.writestr('classes.dex', harness.build_dex())
            self.assertNotEqual(harness.run_cli(['inspect', str(no_man)]).returncode, 0)

    @harness.feature('F16')
    @harness.target('host')
    def test_f16_t2_host_launch_unregistered_package_fails_closed(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env):
                res = harness.run_cli(
                    ['org.mozilla.not.installed', '--timeout', '2'],
                    argv0_name='shiraz-launch',
                    env=env,
                )
                self.assertNotEqual(res.returncode, 0)

    @harness.feature('F16')
    @harness.target('host')
    def test_f16_t2_host_downgrade_version_code_rejected(self) -> None:
        with harness.TempWorkspace() as ws:
            env = ws.env()
            raw_hi = harness.build_apk(
                ws.root / 'hi.apk',
                manifest_bytes=_build_manifest_xml('org.mozilla.fenix', version_code=10),
            )
            raw_lo = harness.build_apk(
                ws.root / 'lo.apk',
                manifest_bytes=_build_manifest_xml('org.mozilla.fenix', version_code=5),
            )
            apk_hi = _sign_rsa_v2(raw_hi, ws.root / 'hi_s.apk', ws.root, tag='same_key')
            apk_lo = _sign_rsa_v2(raw_lo, ws.root / 'lo_s.apk', ws.root, tag='same_key')
            self.assertEqual(
                harness.run_cli(['install-app', str(apk_hi), '--no-aot'], env=env).returncode,
                0,
            )
            down = harness.run_cli(['install-app', str(apk_lo), '--no-aot'], env=env)
            self.assertNotEqual(down.returncode, 0)
            self.assertIn('downgrade', down.stderr.lower())

    @harness.feature('F16')
    @harness.target('device')
    def test_f16_t2_device_firefox_rss_sanity_and_clean_stop(self) -> None:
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
            time.sleep(2.5)
            pgrep = device_probe.ssh_run(f'pgrep -f {pkg} | head -n1', check=False)
            if pgrep.stdout.strip().isdigit():
                rss_kb = device_probe.get_process_vmrss_kb(int(pgrep.stdout.strip()))
                self.assertGreater(rss_kb, 1000)
                self.assertLess(rss_kb, 2_000_000)
        finally:
            device_probe.shiraz_ctl(['stop', pkg], check=False)
        after = device_probe.daemon_status()
        self.assertNotIn(pkg, after.get('running_packages', []))
