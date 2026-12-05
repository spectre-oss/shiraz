# SPDX-License-Identifier: GPL-3.0-only
"""Tier 1 E2E acceptance tests for F12-F16 (resource backend, tracking, mic, signer, Firefox)."""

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
_SCHEME_V3 = 0xF05368C0
_SCHEME_V31 = 0x1B93AD61
_ALG_RSA_PSS_SHA256 = 0x0101
_ALG_RSA_PKCS1_SHA256 = 0x0103
_ALG_ECDSA_SHA256 = 0x0201
_ALL_RESOURCE_KINDS = (
    'microphone',
    'camera',
    'audio-output',
    'location',
    'sensor',
    'notification',
    'wake-lock',
    'clipboard',
    'video-codec',
    'speech',
)


def _lp(data: bytes) -> bytes:
    return struct.pack('<I', len(data)) + data


def _build_elf_stub(*, bits: int = 64, machine: int = 183) -> bytes:
    blob = bytearray(64)
    blob[:7] = b'\x7fELF' + bytes([2 if bits == 64 else 1, 1, 1])
    struct.pack_into('<HHI', blob, 16, 3, machine, 1)
    struct.pack_into('<H', blob, 52 if bits == 64 else 40, 64 if bits == 64 else 52)
    return bytes(blob)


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


def _gen_openssl_identity(
    work_dir: Path,
    alg: str,
    cn: str,
) -> Tuple[Path, Path, bytes, bytes]:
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
    elif alg == 'ec':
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
    elif alg == 'ed25519':
        gen_cmd = ['openssl', 'genpkey', '-algorithm', 'ED25519', '-out', str(key)]
    else:
        raise ValueError(f'Unsupported alg: {alg}')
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
            f'/CN={cn}',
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
    return key, pem, crt.read_bytes(), spki


def _openssl_sign(key: Path, data: bytes, *, mode: str) -> bytes:
    if mode == 'rsa_pss':
        return subprocess.run(
            [
                'openssl',
                'dgst',
                '-sha256',
                '-sigopt',
                'rsa_padding_mode:pss',
                '-sigopt',
                'rsa_pss_saltlen:32',
                '-sign',
                str(key),
            ],
            input=data,
            check=True,
            capture_output=True,
        ).stdout
    return subprocess.run(
        ['openssl', 'dgst', '-sha256', '-sign', str(key)],
        input=data,
        check=True,
        capture_output=True,
    ).stdout


def _sign_apk_block(
    raw_apk: Path,
    dest_apk: Path,
    work_dir: Path,
    *,
    scheme: int,
    alg: str,
    alg_id: int,
    cn: str = 'ShirazTestSigner',
    sdk_range: Tuple[int, int] = (24, 0x7FFFFFFF),
) -> Tuple[Path, str]:
    key, _pem, cert_der, spki = _gen_openssl_identity(work_dir, alg, cn)
    raw = raw_apk.read_bytes()
    eocd_pos = raw.rfind(b'PK\x05\x06')
    if eocd_pos < 0:
        raise ValueError('Missing ZIP EOCD')
    cd_off = struct.unpack_from('<I', raw, eocd_pos + 16)[0]
    prefix = raw[:cd_off]
    cd = raw[cd_off:eocd_pos]
    eocd_orig = bytearray(raw[eocd_pos:])
    struct.pack_into('<I', eocd_orig, 16, cd_off)
    digest = _chunked_sha256(prefix, cd, bytes(eocd_orig))

    digests = _lp(struct.pack('<I', alg_id) + _lp(digest))
    certs = _lp(cert_der)
    if scheme == _SCHEME_V2:
        signed_data = _lp(digests) + _lp(certs) + _lp(b'')
    elif scheme in (_SCHEME_V3, _SCHEME_V31):
        signed_data = (
            _lp(digests) + _lp(certs) + struct.pack('<II', sdk_range[0], sdk_range[1]) + _lp(b'')
        )
    else:
        raise ValueError(f'Unsupported scheme {scheme:#x}')

    sign_mode = 'rsa_pss' if alg_id == _ALG_RSA_PSS_SHA256 else 'dgst'
    sig = _openssl_sign(key, signed_data, mode=sign_mode)
    sigs = _lp(struct.pack('<I', alg_id) + _lp(sig))
    if scheme == _SCHEME_V2:
        signer = _lp(signed_data) + _lp(sigs) + _lp(spki)
    else:
        signer = (
            _lp(signed_data)
            + struct.pack('<II', sdk_range[0], sdk_range[1])
            + _lp(sigs)
            + _lp(spki)
        )
    val = _lp(_lp(signer))
    pair = struct.pack('<QI', 4 + len(val), scheme) + val
    block_size = len(pair) + 24
    block = (
        struct.pack('<Q', block_size) + pair + struct.pack('<Q', block_size) + b'APK Sig Block 42'
    )
    new_eocd = bytearray(raw[eocd_pos:])
    struct.pack_into('<I', new_eocd, 16, cd_off + len(block))
    dest_apk.write_bytes(prefix + block + cd + bytes(new_eocd))
    return dest_apk, hashlib.sha256(cert_der).hexdigest()


def _sign_apk_v1_ed25519(raw_apk: Path, dest_apk: Path, work_dir: Path) -> Tuple[Path, str]:
    import base64

    key, pem, cert_der, _spki = _gen_openssl_identity(work_dir, 'ed25519', 'Ed25519Signer')
    mf_lines = ['Manifest-Version: 1.0', 'Created-By: Shiraz Test', '']
    with zipfile.ZipFile(raw_apk, 'r') as zin:
        entries = [(info, zin.read(info.filename)) for info in zin.infolist()]
    for info, payload in entries:
        b64 = base64.b64encode(hashlib.sha256(payload).digest()).decode('ascii')
        mf_lines.extend([f'Name: {info.filename}', f'SHA-256-Digest: {b64}', ''])
    mf_bytes = ('\r\n'.join(mf_lines) + '\r\n').encode('utf-8')
    mf_b64 = base64.b64encode(hashlib.sha256(mf_bytes).digest()).decode('ascii')
    sf_lines = [
        'Signature-Version: 1.0',
        f'SHA-256-Digest-Manifest: {mf_b64}',
        '',
    ]
    for info, payload in entries:
        d_b64 = base64.b64encode(hashlib.sha256(payload).digest()).decode('ascii')
        sec = f'Name: {info.filename}\r\nSHA-256-Digest: {d_b64}\r\n\r\n'
        sec_b64 = base64.b64encode(hashlib.sha256(sec.encode('utf-8')).digest()).decode('ascii')
        sf_lines.extend([f'Name: {info.filename}', f'SHA-256-Digest: {sec_b64}', ''])
    sf_bytes = ('\r\n'.join(sf_lines) + '\r\n').encode('utf-8')
    sf_path = work_dir / 'CERT.SF'
    ec_path = work_dir / 'CERT.EC'
    sf_path.write_bytes(sf_bytes)
    subprocess.run(
        [
            'openssl',
            'cms',
            '-sign',
            '-signer',
            str(pem),
            '-inkey',
            str(key),
            '-in',
            str(sf_path),
            '-out',
            str(ec_path),
            '-outform',
            'DER',
            '-binary',
        ],
        check=True,
        capture_output=True,
    )
    with zipfile.ZipFile(dest_apk, 'w', compression=zipfile.ZIP_DEFLATED) as zout:
        for info, payload in entries:
            zout.writestr(info.filename, payload)
        zout.writestr('META-INF/MANIFEST.MF', mf_bytes)
        zout.writestr('META-INF/CERT.SF', sf_bytes)
        zout.writestr('META-INF/CERT.EC', ec_path.read_bytes())
    return dest_apk, hashlib.sha256(cert_der).hexdigest()


class _GuestResourceClient:
    """Persistent AF_UNIX NDJSON client implementing daemon resource_attach protocol."""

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
            raise EOFError('Daemon closed stream while waiting for push')
        return json.loads(line.decode('utf-8'))

    def close(self) -> None:
        try:
            self.f.close()
        except OSError:
            pass
        try:
            self.sock.close()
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


@harness.tier(1)
class Tier1ResourceArchitectureTests(unittest.TestCase):
    """F12 Tier 1: Native system resource cross-platform backend boundary."""

    @harness.feature('F12')
    @harness.target('host')
    def test_f12_t1_host_shiraz_resources_cargo_gate(self) -> None:
        proc = harness.run_cargo_test('shiraz-resources')
        self.assertEqual(proc.returncode, 0, proc.stderr or proc.stdout)
        self.assertIn('test result: ok.', proc.stdout)

    @harness.feature('F12')
    @harness.target('host')
    def test_f12_t1_host_clean_backend_directory_layout(self) -> None:
        native_backends = harness.SHIRAZ_ROOT / 'native' / 'backends'
        rust_backends = (
            harness.SHIRAZ_ROOT
            / 'rust'
            / 'crates'
            / 'host'
            / 'shiraz-resources'
            / 'src'
            / 'backends'
        )
        backend_dirs = (
            'common',
            'linux_common',
            'linux_mobile',
            'linux_desktop',
            'darwin',
            'win32',
            'web',
        )
        for name in backend_dirs:
            self.assertTrue((native_backends / name).is_dir(), f'Missing native/backends/{name}')
            self.assertTrue(
                any((native_backends / name).iterdir()),
                f'Empty native/backends/{name}',
            )
        for mod_name in (
            'mod.rs',
            'linux_common.rs',
            'linux_mobile.rs',
            'linux_desktop.rs',
            'darwin.rs',
            'win32.rs',
            'web.rs',
        ):
            self.assertTrue((rust_backends / mod_name).is_file(), f'Missing {mod_name}')

    @harness.feature('F12')
    @harness.target('host')
    def test_f12_t1_host_daemon_selects_configured_platform_backend(self) -> None:
        for env_overrides, expected_backend in (
            ({'SHIRAZ_FORM_FACTOR': 'mobile'}, 'linux_mobile'),
            ({'SHIRAZ_FORM_FACTOR': 'desktop'}, 'linux_desktop'),
            ({'SHIRAZ_RESOURCE_BACKEND': 'darwin'}, 'darwin'),
            ({'SHIRAZ_RESOURCE_BACKEND': 'win32'}, 'win32'),
            ({'SHIRAZ_RESOURCE_BACKEND': 'web'}, 'web'),
        ):
            with self.subTest(expected=expected_backend):
                with harness.TempWorkspace() as ws:
                    ws.create_wayland_socket()
                    with harness.start_daemon(env=ws.env(env_overrides)) as daemon:
                        with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as g:
                            self.assertTrue(g.ack.get('ok'))
                            self.assertEqual(g.ack.get('backend'), expected_backend)

    @harness.feature('F12')
    @harness.target('host')
    def test_f12_t1_host_cli_supports_all_ten_resource_kinds(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env):
                for kind in _ALL_RESOURCE_KINDS:
                    res = harness.run_cli(['resources', '--kind', kind], env=env)
                    self.assertEqual(res.returncode, 0, f'kind={kind}: {res.stderr}')
                    payload = json.loads(res.stdout)
                    self.assertTrue(payload.get('ok'))
                    self.assertEqual(payload.get('connections'), [])

    @harness.feature('F12')
    @harness.target('device')
    def test_f12_t1_device_live_poco_backend_status_and_resources(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        status = device_probe.daemon_status()
        self.assertTrue(status.get('available'))
        res = device_probe.shiraz_ctl(['resources'])
        self.assertTrue(res.get('ok'))
        self.assertIsInstance(res.get('connections'), list)


@harness.tier(1)
class Tier1ResourceTrackingAndStopTests(unittest.TestCase):
    """F13 Tier 1: Active resource tracking (in_use vs idle) and stop control."""

    @harness.feature('F13')
    @harness.target('host')
    def test_f13_t1_host_register_tracks_in_use_and_summary(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env) as daemon:
                with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as guest:
                    reg = guest.send_recv(
                        {
                            'op': 'register',
                            'kind': 'microphone',
                            'package': 'chat.delta',
                            'backend': 'linux_mobile',
                            'device': 'alsa_input.platform-sound.HiFi__Mic__source',
                            'state': 'in_use',
                        }
                    )
                    self.assertTrue(reg.get('ok'))
                    res = harness.run_cli(['resources'], argv0_name='shiraz-ctl', env=env)
                    self.assertEqual(res.returncode, 0, res.stderr)
                    body = json.loads(res.stdout)
                    self.assertEqual(len(body['connections']), 1)
                    self.assertEqual(body['connections'][0]['state'], 'in_use')
                    self.assertEqual(body['connections'][0]['kind'], 'microphone')
                    self.assertEqual(body['summary'][0]['in_use'], 1)

    @harness.feature('F13')
    @harness.target('host')
    def test_f13_t1_host_state_transition_in_use_idle_and_status_json(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env) as daemon:
                with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as guest:
                    reg = guest.send_recv(
                        {
                            'op': 'register',
                            'kind': 'camera',
                            'package': 'chat.delta',
                            'backend': 'linux_mobile',
                            'device': 'v4l2:/dev/video0',
                            'state': 'in_use',
                        }
                    )
                    cid = reg['connection_id']
                    st_use = daemon.request({'cmd': 'status'})['status']
                    self.assertEqual(len(st_use.get('active_resources', [])), 1)

                    upd = guest.send_recv({'op': 'state', 'connection_id': cid, 'state': 'idle'})
                    self.assertTrue(upd.get('ok'))
                    self.assertEqual(upd.get('state'), 'idle')

                    st_idle = daemon.request({'cmd': 'status'})['status']
                    self.assertEqual(st_idle.get('active_resources', []), [])
                    res = json.loads(harness.run_cli(['resources'], env=env).stdout)
                    self.assertEqual(res['connections'][0]['state'], 'idle')

    @harness.feature('F13')
    @harness.target('host')
    def test_f13_t1_host_stop_resource_by_id_notifies_guest_and_idles(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env) as daemon:
                with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as guest:
                    reg = guest.send_recv(
                        {
                            'op': 'register',
                            'kind': 'microphone',
                            'package': 'chat.delta',
                            'backend': 'linux_mobile',
                            'device': 'pw:mic',
                            'state': 'in_use',
                        }
                    )
                    cid = reg['connection_id']
                    proc = harness.popen_cli(
                        ['stop-resource', '--id', cid],
                        argv0_name='shiraz-ctl',
                        env=env,
                    )
                    try:
                        push = guest.read_push(timeout=5.0)
                        self.assertEqual(push.get('op'), 'stop')
                        self.assertEqual(push.get('connection_id'), cid)
                        guest.send_only({'op': 'stopped', 'connection_id': cid})
                        rc = proc.wait(timeout=10.0)
                        self.assertEqual(rc, 0)
                        out = json.loads(proc.stdout.read())
                        self.assertTrue(out.get('ok'))
                        self.assertEqual(out.get('stopped_ids'), [cid])
                    finally:
                        proc.close()
                    after = json.loads(harness.run_cli(['resources'], env=env).stdout)
                    self.assertEqual(after['connections'][0]['state'], 'idle')

    @harness.feature('F13')
    @harness.target('host')
    def test_f13_t1_host_stop_resource_scoped_by_package_and_kind(self) -> None:
        with harness.TempWorkspace() as ws:
            ws.create_wayland_socket()
            env = ws.env()
            with harness.start_daemon(env=env) as daemon:
                with _GuestResourceClient(daemon.sock_path, 'chat.delta', os.getpid()) as g1:
                    r_mic = g1.send_recv(
                        {
                            'op': 'register',
                            'kind': 'microphone',
                            'package': 'chat.delta',
                            'backend': 'linux_mobile',
                            'device': 'mic0',
                            'state': 'in_use',
                        }
                    )
                    r_cam = g1.send_recv(
                        {
                            'op': 'register',
                            'kind': 'camera',
                            'package': 'chat.delta',
                            'backend': 'linux_mobile',
                            'device': 'cam0',
                            'state': 'in_use',
                        }
                    )
                    proc = harness.popen_cli(
                        ['stop-resource', '--package', 'chat.delta', '--kind', 'camera'],
                        env=env,
                    )
                    try:
                        push = g1.read_push(timeout=5.0)
                        self.assertEqual(push['connection_id'], r_cam['connection_id'])
                        g1.send_only({'op': 'stopped', 'connection_id': r_cam['connection_id']})
                        self.assertEqual(proc.wait(timeout=10.0), 0)
                    finally:
                        proc.close()
                    conns = {
                        c['id']: c['state']
                        for c in json.loads(harness.run_cli(['resources'], env=env).stdout)[
                            'connections'
                        ]
                    }
                    self.assertEqual(conns[r_cam['connection_id']], 'idle')
                    self.assertEqual(conns[r_mic['connection_id']], 'in_use')

    @harness.feature('F13')
    @harness.target('device')
    def test_f13_t1_device_resources_query_schema(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        res = device_probe.shiraz_ctl(['resources'])
        self.assertTrue(res.get('ok'))
        self.assertIn('connections', res)
        self.assertIn('summary', res)


@harness.tier(1)
class Tier1MicrophoneAndPipeWireTests(unittest.TestCase):
    """F14 Tier 1: Delta Chat voice mic formats, AudioRecord, Consent, and Poco F1 PipeWire."""

    @harness.feature('F14')
    @harness.target('host')
    def test_f14_t1_host_mediarecorder_ogg_opus_capture_and_ffprobe(self) -> None:
        src = (
            'import android.media.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class OggOpusHostTest {\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  File d = new File(System.getProperty("shiraz.tdir"));\n'
            '  Properties p = new Properties();\n'
            '  p.setProperty("permission.count", "1");\n'
            '  p.setProperty("permission.0", CapturePermissions.MICROPHONE);\n'
            '  CapturePermissions pol = new CapturePermissions(d, "VoiceTest", p);\n'
            '  CapturePermissions.install(pol);\n'
            '  try {\n'
            '   java.lang.reflect.Method dec = CapturePermissions.class.getDeclaredMethod(\n'
            '       "decide", String.class, String.class);\n'
            '   dec.setAccessible(true);\n'
            '   dec.invoke(pol, CapturePermissions.MICROPHONE, "foreground");\n'
            '   MediaRecorder rec = new MediaRecorder();\n'
            '   File out = new File(d, "voice.ogg");\n'
            '   rec.setAudioSource(MediaRecorder.AudioSource.MIC);\n'
            '   rec.setOutputFormat(MediaRecorder.OutputFormat.OGG);\n'
            '   rec.setAudioEncoder(MediaRecorder.AudioEncoder.OPUS);\n'
            '   rec.setAudioSamplingRate(48000);\n'
            '   rec.setAudioChannels(1);\n'
            '   rec.setOutputFile(out.getAbsolutePath());\n'
            '   rec.prepare();\n'
            '   rec.start();\n'
            '   Thread.sleep(320);\n'
            '   rec.stop();\n'
            '   rec.release();\n'
            '   System.out.println("OGG_OK:" + out.length());\n'
            '  } finally { CapturePermissions.install(null); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            env = _create_sine_alsa_env(ws)
            env['SHIRAZ_RESOURCE_DAEMON'] = '0'
            res = _run_java_guest(
                ws,
                'OggOpusHostTest',
                src,
                env=env,
                jvm_props=[f'-Dshiraz.tdir={ws.root}'],
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            ogg = ws.root / 'voice.ogg'
            self.assertTrue(ogg.is_file() and ogg.stat().st_size > 100)
            info = harness.inspect_audio_file(ogg)
            self.assertEqual(info.codec, 'opus')
            self.assertEqual(info.channels, 1)
            self.assertGreater(info.duration_sec, 0.15)
            self.assertGreater(info.n_samples, 0)
            self.assertTrue(info.is_non_silent)

    @harness.feature('F14')
    @harness.target('host')
    def test_f14_t1_host_mediarecorder_mpeg4_and_3gpp_aac_capture(self) -> None:
        src = (
            'import android.media.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class AacFormatsHostTest {\n'
            ' static void record(File out, int fmt) throws Exception {\n'
            '  MediaRecorder r = new MediaRecorder();\n'
            '  r.setAudioSource(MediaRecorder.AudioSource.MIC);\n'
            '  r.setOutputFormat(fmt);\n'
            '  r.setAudioEncoder(MediaRecorder.AudioEncoder.AAC);\n'
            '  r.setAudioSamplingRate(44100);\n'
            '  r.setAudioChannels(1);\n'
            '  r.setOutputFile(out.getAbsolutePath());\n'
            '  r.prepare(); r.start(); Thread.sleep(280); r.stop(); r.release();\n'
            ' }\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  File d = new File(System.getProperty("shiraz.tdir"));\n'
            '  Properties p = new Properties();\n'
            '  p.setProperty("permission.count", "1");\n'
            '  p.setProperty("permission.0", CapturePermissions.MICROPHONE);\n'
            '  CapturePermissions pol = new CapturePermissions(d, "AacTest", p);\n'
            '  CapturePermissions.install(pol);\n'
            '  try {\n'
            '   java.lang.reflect.Method dec = CapturePermissions.class.getDeclaredMethod(\n'
            '       "decide", String.class, String.class);\n'
            '   dec.setAccessible(true);\n'
            '   dec.invoke(pol, CapturePermissions.MICROPHONE, "foreground");\n'
            '   record(new File(d, "v.m4a"), MediaRecorder.OutputFormat.MPEG_4);\n'
            '   record(new File(d, "v.3gp"), MediaRecorder.OutputFormat.THREE_GPP);\n'
            '  } finally { CapturePermissions.install(null); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            env = _create_sine_alsa_env(ws)
            env['SHIRAZ_RESOURCE_DAEMON'] = '0'
            res = _run_java_guest(
                ws,
                'AacFormatsHostTest',
                src,
                env=env,
                jvm_props=[f'-Dshiraz.tdir={ws.root}'],
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            for fname in ('v.m4a', 'v.3gp'):
                info = harness.inspect_audio_file(ws.root / fname)
                self.assertEqual(info.codec, 'aac')
                self.assertEqual(info.sample_rate, 44100)
                self.assertGreater(info.n_samples, 0)
                self.assertTrue(info.is_non_silent)

    @harness.feature('F14')
    @harness.target('host')
    def test_f14_t1_host_audiorecord_pcm16_amplitude_and_metrics(self) -> None:
        src = (
            'import android.media.*;\n'
            'import android.os.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class PcmAmplitudeHostTest {\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  File d = new File(System.getProperty("shiraz.tdir"));\n'
            '  Properties p = new Properties();\n'
            '  p.setProperty("permission.count", "1");\n'
            '  p.setProperty("permission.0", CapturePermissions.MICROPHONE);\n'
            '  CapturePermissions pol = new CapturePermissions(d, "PcmTest", p);\n'
            '  CapturePermissions.install(pol);\n'
            '  try {\n'
            '   java.lang.reflect.Method dec = CapturePermissions.class.getDeclaredMethod(\n'
            '       "decide", String.class, String.class);\n'
            '   dec.setAccessible(true);\n'
            '   dec.invoke(pol, CapturePermissions.MICROPHONE, "foreground");\n'
            '   int minSz = AudioRecord.getMinBufferSize(16000, 16, 2);\n'
            '   if (minSz <= 0) throw new AssertionError("minSz=" + minSz);\n'
            '   AudioRecord ar = new AudioRecord(1, 44100, 16, 2, 8192);\n'
            '   ar.startRecording();\n'
            '   byte[] buf = new byte[2048];\n'
            '   int n = ar.read(buf, 0, buf.length);\n'
            '   ar.stop(); ar.release();\n'
            '   int peak = 0;\n'
            '   for (int i = 0; i + 1 < n; i += 2) {\n'
            '    int s = Math.abs((short)((buf[i] & 0xff) | (buf[i + 1] << 8)));\n'
            '    if (s > peak) peak = s;\n'
            '   }\n'
            '   if (n != buf.length || peak < 1000) throw new AssertionError("peak=" + peak);\n'
            '   MediaRecorder mr = new MediaRecorder();\n'
            '   mr.setAudioSource(MediaRecorder.AudioSource.MIC);\n'
            '   mr.setOutputFormat(MediaRecorder.OutputFormat.OGG);\n'
            '   mr.setAudioEncoder(MediaRecorder.AudioEncoder.OPUS);\n'
            '   mr.setAudioSamplingRate(48000);\n'
            '   mr.setAudioChannels(1);\n'
            '   mr.setAudioEncodingBitRate(32000);\n'
            '   mr.setOutputFile(new File(d, "m.ogg").getAbsolutePath());\n'
            '   mr.prepare(); mr.start(); Thread.sleep(240);\n'
            '   int amp1 = mr.getMaxAmplitude(); int amp2 = mr.getMaxAmplitude();\n'
            '   mr.stop();\n'
            '   PersistableBundle b = mr.getMetrics();\n'
            '   mr.release();\n'
            '   if (amp1 < 1000 || amp2 != 0) throw new AssertionError("amp=" + amp1);\n'
            '   if (b.getInt(MediaRecorder.MetricsConstants.AUDIO_SAMPLERATE) != 48000) {\n'
            '    throw new AssertionError("bad rate metric");\n'
            '   }\n'
            '   System.out.println("PCM_METRICS_OK");\n'
            '  } finally { CapturePermissions.install(null); }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            env = _create_sine_alsa_env(ws)
            env['SHIRAZ_RESOURCE_DAEMON'] = '0'
            res = _run_java_guest(
                ws,
                'PcmAmplitudeHostTest',
                src,
                env=env,
                jvm_props=[f'-Dshiraz.tdir={ws.root}'],
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            self.assertIn('PCM_METRICS_OK', res.stdout.splitlines())

    @harness.feature('F14')
    @harness.target('host')
    def test_f14_t1_host_capture_permissions_consent_and_audit_log(self) -> None:
        src = (
            'import android.app.*;\n'
            'import android.content.*;\n'
            'import android.content.res.*;\n'
            'import android.media.*;\n'
            'import android.os.*;\n'
            'import android.view.*;\n'
            'import android.widget.*;\n'
            'import java.io.*;\n'
            'import java.util.*;\n'
            'import shiraz.runtime.*;\n'
            'public final class ConsentAuditHostTest {\n'
            ' static Button find(View v, String label) {\n'
            '  if (v instanceof Button && label.contentEquals(((Button)v).getText())) {\n'
            '   return (Button)v;\n'
            '  }\n'
            '  if (v instanceof ViewGroup) {\n'
            '   for (int i = 0; i < ((ViewGroup)v).getChildCount(); i++) {\n'
            '    Button b = find(((ViewGroup)v).getChildAt(i), label);\n'
            '    if (b != null) return b;\n'
            '   }\n'
            '  }\n'
            '  return null;\n'
            ' }\n'
            ' public static void main(String[] a) throws Exception {\n'
            '  Looper.prepareMainLooper();\n'
            '  File d = new File(System.getProperty("shiraz.tdir"));\n'
            '  Properties p = new Properties();\n'
            '  p.setProperty("permission.count", "1");\n'
            '  p.setProperty("permission.0", CapturePermissions.MICROPHONE);\n'
            '  CapturePermissions pol = new CapturePermissions(d, "ConsentApp", p);\n'
            '  CapturePermissions.install(pol);\n'
            '  try {\n'
            '   Activity act = new Activity();\n'
            '   Context ctx = new ContextWrapper(null) {\n'
            '    private final Resources.Theme th = Resources.getSystem().newTheme();\n'
            '    public Resources getResources() { return Resources.getSystem(); }\n'
            '    public Resources.Theme getTheme() { return th; }\n'
            '   };\n'
            '   java.lang.reflect.Method ab = ContextWrapper.class.getDeclaredMethod(\n'
            '       "attachBaseContext", Context.class);\n'
            '   ab.setAccessible(true); ab.invoke(act, ctx);\n'
            '   AlertDialog dlg = pol.prompt(act, CapturePermissions.MICROPHONE, new Runnable(){\n'
            '    public void run() {}\n'
            '   });\n'
            '   find(dlg.getWindow().getDecorView(), "While using app").performClick();\n'
            '   if (!pol.granted(CapturePermissions.MICROPHONE)) {\n'
            '    throw new AssertionError("ungranted");\n'
            '   }\n'
            '   AudioRecord ar = new AudioRecord(1, 44100, 16, 2, 8192);\n'
            '   ar.startRecording();\n'
            '   String active = pol.activeSummary();\n'
            '   ar.stop(); ar.release();\n'
            '   String idle = pol.activeSummary();\n'
            '   if (!active.contains("Microphone") || !idle.isEmpty()) {\n'
            '    throw new AssertionError("summary=" + active + "/" + idle);\n'
            '   }\n'
            '   System.out.println("CONSENT_AUDIT_OK");\n'
            '  } finally {\n'
            '   CapturePermissions.install(null); DialogOverlay.clear();\n'
            '   Looper.shirazShutdownMain();\n'
            '  }\n'
            ' }\n'
            '}\n'
        )
        with harness.TempWorkspace() as ws:
            env = _create_sine_alsa_env(ws)
            env['SHIRAZ_RESOURCE_DAEMON'] = '0'
            fw_res = harness.SHIRAZ_ROOT / 'build' / 'framework-res' / 'framework-res.apk'
            res = _run_java_guest(
                ws,
                'ConsentAuditHostTest',
                src,
                env=env,
                jvm_props=[
                    f'-Dshiraz.tdir={ws.root}',
                    f'-Dshiraz.frameworkResources={fw_res}',
                ],
            )
            self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
            self.assertIn('CONSENT_AUDIT_OK', res.stdout.splitlines())
            hist = (ws.root / 'privacy' / 'access-history.log').read_text(encoding='utf-8')
            self.assertIn('decision:foreground', hist)
            self.assertIn('capture-start', hist)
            self.assertIn('capture-stop', hist)

    @harness.feature('F14')
    @harness.target('device')
    def test_f14_t1_device_pipewire_ucm2_hifi_mic_source_active(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        dump = device_probe.pw_dump()
        self.assertTrue(
            device_probe.has_audio_source(dump, node_name_substr='HiFi__Mic'),
            'Expected Poco F1 PipeWire source matching HiFi__Mic',
        )
        wpctl = device_probe.wpctl_status()
        self.assertIn('Sources:', wpctl)

    @harness.feature('F14')
    @harness.target('device')
    def test_f14_t1_device_pipewire_mic_captures_non_silent_audio(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        remote_wav = f'/tmp/shiraz-e2e-mic-{os.getpid()}.wav'
        with harness.TempWorkspace() as ws:
            local_wav = ws.root / 'poco_mic.wav'
            try:
                cmd = (
                    'XDG_RUNTIME_DIR=/run/user/1000 '
                    'pw-record --target alsa_input.platform-sound.HiFi__Mic__source '
                    f'--rate 48000 --channels 1 {remote_wav} & '
                    f'PID=$!; sleep 1.4; kill -INT $PID 2>/dev/null || true; wait $PID || true; '
                    f'base64 -w0 {remote_wav}'
                )
                proc = device_probe.ssh_run(cmd, timeout=25.0)
                import base64

                local_wav.write_bytes(base64.b64decode(proc.stdout.strip()))
            finally:
                device_probe.ssh_run(f'rm -f {remote_wav}', check=False)
            info = harness.inspect_audio_file(local_wav, silence_threshold_db=-90.0)
            self.assertGreater(info.n_samples, 0)
            self.assertGreater(info.duration_sec, 0.2)
            self.assertTrue(info.is_non_silent)


@harness.tier(1)
class Tier1ApkSignerAndCompatibilityTests(unittest.TestCase):
    """F15 Tier 1: APK signer (RSA, ECDSA, Ed25519, v3.1) and ABI/SDK compatibility."""

    @harness.feature('F15')
    @harness.target('host')
    def test_f15_t1_host_verify_signature_rsa_v2_and_v3(self) -> None:
        with harness.TempWorkspace() as ws:
            raw = harness.build_apk(
                ws.root / 'raw.apk',
                manifest_bytes=harness.build_axml_manifest(
                    package='org.mozilla.fenix',
                    icon_res_id=None,
                    label_literal='Firefox Nightly',
                ),
            )
            v2_apk, fp_v2 = _sign_apk_block(
                raw,
                ws.root / 'v2.apk',
                ws.root,
                scheme=_SCHEME_V2,
                alg='rsa',
                alg_id=_ALG_RSA_PKCS1_SHA256,
            )
            r2 = harness.run_cli(['verify-signature', str(v2_apk)])
            self.assertEqual(r2.returncode, 0, r2.stderr)
            self.assertEqual(json.loads(r2.stdout)['verified_signers_sha256'], [fp_v2])

            v3_apk, fp_v3 = _sign_apk_block(
                raw,
                ws.root / 'v3.apk',
                ws.root,
                scheme=_SCHEME_V3,
                alg='rsa',
                alg_id=_ALG_RSA_PSS_SHA256,
            )
            r3 = harness.run_cli(['verify-signature', str(v3_apk)])
            self.assertEqual(r3.returncode, 0, r3.stderr)
            self.assertEqual(json.loads(r3.stdout)['verified_signers_sha256'], [fp_v3])

    @harness.feature('F15')
    @harness.target('host')
    def test_f15_t1_host_verify_signature_and_install_ecdsa_p256(self) -> None:
        with harness.TempWorkspace() as ws:
            raw = harness.build_apk(
                ws.root / 'raw.apk',
                manifest_bytes=harness.build_axml_manifest(
                    package='org.mozilla.fenix',
                    icon_res_id=None,
                    label_literal='Firefox Nightly',
                ),
                extra_files={'lib/arm64-v8a/libxul.so': _build_elf_stub(bits=64, machine=183)},
            )
            ec_apk, fp = _sign_apk_block(
                raw,
                ws.root / 'ecdsa_p256.apk',
                ws.root,
                scheme=_SCHEME_V2,
                alg='ec',
                alg_id=_ALG_ECDSA_SHA256,
                cn='MozillaECDSA',
            )
            ver = harness.run_cli(['verify-signature', str(ec_apk)])
            self.assertEqual(ver.returncode, 0, ver.stderr or ver.stdout)
            self.assertEqual(json.loads(ver.stdout)['verified_signers_sha256'], [fp])
            inst = harness.run_cli(['install-app', str(ec_apk), '--no-aot'], env=ws.env())
            self.assertEqual(inst.returncode, 0, inst.stderr or inst.stdout)
            self.assertEqual(json.loads(inst.stdout)['package'], 'org.mozilla.fenix')

    @harness.feature('F15')
    @harness.target('host')
    def test_f15_t1_host_verify_signature_ed25519(self) -> None:
        with harness.TempWorkspace() as ws:
            raw = harness.build_apk(
                ws.root / 'raw.apk',
                manifest_bytes=harness.build_axml_manifest(
                    package='org.mozilla.firefox_beta',
                    icon_res_id=None,
                    label_literal='Firefox Beta',
                ),
            )
            ed_apk, fp = _sign_apk_v1_ed25519(raw, ws.root / 'ed25519.apk', ws.root)
            ver = harness.run_cli(['verify-signature', str(ed_apk)])
            self.assertEqual(ver.returncode, 0, ver.stderr or ver.stdout)
            self.assertEqual(json.loads(ver.stdout)['verified_signers_sha256'], [fp])

    @harness.feature('F15')
    @harness.target('host')
    def test_f15_t1_host_verify_signature_scheme_v31(self) -> None:
        with harness.TempWorkspace() as ws:
            raw = harness.build_apk(
                ws.root / 'raw.apk',
                manifest_bytes=harness.build_axml_manifest(
                    package='org.mozilla.fenix',
                    icon_res_id=None,
                    label_literal='Firefox Nightly',
                ),
            )
            v31_apk, fp = _sign_apk_block(
                raw,
                ws.root / 'v31.apk',
                ws.root,
                scheme=_SCHEME_V31,
                alg='rsa',
                alg_id=_ALG_RSA_PSS_SHA256,
                cn='MozillaV31',
                sdk_range=(33, 0x7FFFFFFF),
            )
            ver = harness.run_cli(['verify-signature', str(v31_apk)])
            self.assertEqual(ver.returncode, 0, ver.stderr or ver.stdout)
            self.assertEqual(json.loads(ver.stdout)['verified_signers_sha256'], [fp])

    @harness.feature('F15')
    @harness.target('host')
    def test_f15_t1_host_inspect_fenix_arm64_abi_and_sdk(self) -> None:
        with harness.TempWorkspace() as ws:
            apk = harness.build_apk(
                ws.root / 'fenix.apk',
                manifest_bytes=harness.build_axml_manifest(
                    package='org.mozilla.fenix',
                    icon_res_id=None,
                    label_literal='Firefox Nightly',
                ),
                extra_files={'lib/arm64-v8a/libxul.so': _build_elf_stub(bits=64, machine=183)},
            )
            res = harness.run_cli(['inspect', str(apk)])
            self.assertEqual(res.returncode, 0, res.stderr)
            report = json.loads(res.stdout)
            self.assertEqual(report['manifest']['package'], 'org.mozilla.fenix')
            self.assertEqual(report['native_abis'], ['arm64-v8a'])
            self.assertEqual(report['native_libraries'][0]['machine'], 183)


@harness.tier(1)
class Tier1FirefoxInstallAndLaunchTests(unittest.TestCase):
    """F16 Tier 1: Firefox Nightly/Beta install, list, uninstall, and live Poco F1 render."""

    @harness.feature('F16')
    @harness.target('host')
    def test_f16_t1_host_install_apk_creates_desktop_icon_and_registry(self) -> None:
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
            signed, _ = _sign_apk_block(
                raw,
                ws.root / 'fenix.apk',
                ws.root,
                scheme=_SCHEME_V2,
                alg='rsa',
                alg_id=_ALG_RSA_PKCS1_SHA256,
            )
            inst = harness.run_cli(
                [str(signed), '--no-aot'],
                argv0_name='shiraz-install-apk',
                env=env,
            )
            self.assertEqual(inst.returncode, 0, inst.stderr or inst.stdout)
            info = json.loads(inst.stdout)
            self.assertEqual(info['package'], 'org.mozilla.fenix')
            self.assertTrue(Path(info['desktop_file']).is_file())
            self.assertTrue(Path(info['icon_file']).is_file())

    @harness.feature('F16')
    @harness.target('host')
    def test_f16_t1_host_list_and_uninstall_enrolled_firefox_package(self) -> None:
        with harness.TempWorkspace() as ws:
            env = ws.env()
            raw = harness.build_apk(
                ws.root / 'raw.apk',
                manifest_bytes=harness.build_axml_manifest(
                    package='org.mozilla.firefox_beta',
                    icon_res_id=None,
                    label_literal='Firefox Beta',
                ),
            )
            signed, _ = _sign_apk_block(
                raw,
                ws.root / 'beta.apk',
                ws.root,
                scheme=_SCHEME_V2,
                alg='rsa',
                alg_id=_ALG_RSA_PKCS1_SHA256,
            )
            self.assertEqual(
                harness.run_cli(['install-app', str(signed), '--no-aot'], env=env).returncode,
                0,
            )
            listed = json.loads(harness.run_cli(['list-apps'], env=env).stdout)
            self.assertEqual([item['package'] for item in listed], ['org.mozilla.firefox_beta'])
            uninst = harness.run_cli(['uninstall-app', 'org.mozilla.firefox_beta'], env=env)
            self.assertEqual(uninst.returncode, 0, uninst.stderr)
            self.assertEqual(json.loads(harness.run_cli(['list-apps'], env=env).stdout), [])

    @harness.feature('F16')
    @harness.target('device')
    def test_f16_t1_device_firefox_installed_in_registry(self) -> None:
        with device_probe.PhoneDebugClient() as client:
            device_probe.preflight_unlocked_screen(client, wake=True)
        status = device_probe.daemon_status()
        installed = {app.get('package') for app in status.get('installed_apps', [])}
        self.assertTrue(
            bool(installed & {'org.mozilla.fenix', 'org.mozilla.firefox_beta'}),
            f'Neither Firefox Nightly nor Beta installed: {sorted(installed)}',
        )

    @harness.feature('F16')
    @harness.target('device')
    def test_f16_t1_device_firefox_launches_without_crash(self) -> None:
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
            launch_res = device_probe.ssh_run(
                f'XDG_RUNTIME_DIR=/run/user/1000 ~/.local/bin/shiraz-launch {pkg}',
                timeout=35.0,
            )
            self.assertEqual(launch_res.returncode, 0, launch_res.stderr)
            time.sleep(2.0)
            after = device_probe.daemon_status()
            self.assertIn(pkg, after.get('running_packages', []))
        finally:
            device_probe.shiraz_ctl(['stop', pkg], check=False)

    @harness.feature('F16')
    @harness.target('device')
    def test_f16_t1_device_firefox_renders_non_black_window(self) -> None:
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
                w, h, png = client.screenshot()
                img = harness.load_image_rgba(png)
                self.assertTrue(
                    harness.is_region_non_black(
                        img,
                        region=(w // 8, h // 8, (w * 3) // 4, (h * 3) // 4),
                    )
                )
                self.assertGreater(harness.image_variance(img), 5.0)
            finally:
                device_probe.shiraz_ctl(['stop', pkg], check=False)
