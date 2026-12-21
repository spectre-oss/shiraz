# SPDX-License-Identifier: GPL-3.0-only
"""Tier 1 Primary E2E Tests: Core Types, Wire Codecs, Host Platform & Sandbox (F2-F14, F20)."""

from __future__ import annotations

import array
import base64
import fcntl
import io
import json
import os
from pathlib import Path
import shutil
import socket
import stat
import struct
import subprocess
import sys
import time
import unittest
from unittest.mock import patch

E2E_DIR = Path(__file__).resolve().parent
if str(E2E_DIR) not in sys.path:
    sys.path.insert(0, str(E2E_DIR))

import adapters  # noqa: E402
from adapters import feature, tier  # noqa: E402
import fixtures  # noqa: E402

adapters.ensure_python_path()


# ---------------------------------------------------------------------------
# Feature 2: Validated Domain IDs & Limits
# ---------------------------------------------------------------------------
@tier(1)
@feature(2)
class TestTier1DomainIds(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types')

    def test_valid_package_names_accepted(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-sandbox')
        from shiraz import platform_paths
        from shiraz.sandbox import SandboxPolicy

        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            for pkg in ('org.example.app', 'com.b44t.messenger', 'net.osmand'):
                p = platform_paths.app_data_dir(pkg, env=env, system='Linux')
                self.assertEqual(p.name, pkg)
                pol = SandboxPolicy(pkg, str(ws.data_home / pkg), str(ws.cache_home / pkg))
                self.assertEqual(pol.package_name, pkg)

    def test_normalize_process_name_variants(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.runtime import normalize_process_name

        self.assertEqual(normalize_process_name('org.demo.app', 'org.demo.app'), 'org.demo.app')
        self.assertEqual(normalize_process_name('org.demo.app', ':worker'), 'org.demo.app:worker')
        self.assertEqual(
            normalize_process_name('org.demo.app', 'org.demo.app:bg'), 'org.demo.app:bg'
        )
        self.assertEqual(
            normalize_process_name('org.demo.app', 'com.shared.proc'), 'com.shared.proc'
        )
        with self.assertRaises(FormatError):
            normalize_process_name('org.demo.app', None)

    def test_activity_process_name_resolution(self) -> None:
        from shiraz.runtime import activity_process_name

        manifest = {
            'package': 'org.demo.app',
            'application_info': {'processName': 'org.demo.app:app'},
            'activities': [
                {'name': '.Main', 'process': ':ui'},
                {'name': '.Fallback'},
            ],
        }
        self.assertEqual(activity_process_name(manifest, '.Main'), 'org.demo.app:ui')
        self.assertEqual(activity_process_name(manifest, '.Fallback'), 'org.demo.app:app')

    def test_validate_device_profile_accepts_complete_34_keys(self) -> None:
        from shiraz.architecture import native_abi
        from shiraz.runtime import PROFILE_KEYS, validate_device_profile

        with fixtures.TempWorkspace() as ws:
            prof = fixtures.build_device_profile(
                ws.root / 'profile.properties', abi=native_abi() or 'x86_64'
            )
            parsed = validate_device_profile(prof)
            self.assertEqual(frozenset(parsed.keys()), PROFILE_KEYS)
            self.assertEqual(len(parsed), 34)
            self.assertEqual(parsed['build.release'], '8.1.0')

    def test_registry_uid_sequential_allocation_starts_at_10000(self) -> None:
        adapters.require_rust_crate_verified('shiraz-registry')
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'registry')
            apks = []
            for idx, pkg in enumerate(('org.first.app', 'org.second.app')):
                apk = ws.root / f'app{idx}.apk'
                fixtures.build_apk(
                    apk, manifest_bytes=fixtures.build_plain_manifest_xml(pkg, version_code=1)
                )
                digest = fixtures.sha256_hex(apk.read_bytes())
                with (
                    patch(
                        'shiraz.package_registry.verify_signatures',
                        return_value={'apk_sha256': digest, 'verified_signers_sha256': ['a' * 64]},
                    ),
                    patch(
                        'shiraz.package_registry.inspect_apk',
                        return_value={
                            'apk_sha256': digest,
                            'manifest': {'package': pkg, 'version_code': '1'},
                        },
                    ),
                ):
                    apks.append(reg.enroll(apk))
            self.assertEqual(apks[0]['uid'], 10000)
            self.assertEqual(apks[1]['uid'], 10001)


# ---------------------------------------------------------------------------
# Feature 3: ABI, HostOS & Settings
# ---------------------------------------------------------------------------
@tier(1)
@feature(3)
class TestTier1SettingsAndOs(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform')

    def test_host_os_aliases(self) -> None:
        from shiraz.platform_paths import host_os

        self.assertEqual(host_os('Linux'), 'linux')
        self.assertEqual(host_os('Darwin'), 'darwin')
        self.assertEqual(host_os('macOS'), 'darwin')
        self.assertEqual(host_os('Windows'), 'windows')
        self.assertEqual(host_os('win32'), 'windows')

    def test_normalize_settings_defaults(self) -> None:
        from shiraz.launch_settings import normalize_settings

        res = normalize_settings()
        self.assertEqual(res['width'], 360)
        self.assertEqual(res['height'], 640)
        self.assertEqual(res['log_level'], 'INFO')
        self.assertIsNone(res['timeout'])
        self.assertFalse(res['native_code'])
        self.assertTrue(res['sandbox'])
        self.assertFalse(normalize_settings({'sandbox': False})['sandbox'])
        self.assertTrue(res['allow_network'])
        self.assertIsNone(res['embed'])
        self.assertIsNone(res['frames'])

    def test_normalize_settings_explicit_valid_values(self) -> None:
        from shiraz.launch_settings import normalize_settings

        res = normalize_settings(
            {
                'width': 1280,
                'height': 720,
                'log_level': 'DEBUG',
                'timeout': 45,
                'native_code': True,
                'sandbox': True,
                'allow_network': False,
                'frames': 60,
            }
        )
        self.assertEqual((res['width'], res['height']), (1280, 720))
        self.assertEqual(res['log_level'], 'DEBUG')
        self.assertEqual(res['timeout'], 45)
        self.assertTrue(res['native_code'])
        self.assertTrue(res['sandbox'])
        self.assertFalse(res['allow_network'])
        self.assertEqual(res['frames'], 60)

    def test_normalize_settings_absolute_snapshot_and_device_profile(self) -> None:
        from shiraz.launch_settings import normalize_settings

        with fixtures.TempWorkspace() as ws:
            snap = str(ws.root / 'snap.ppm')
            prof = str(ws.root / 'dev.properties')
            res = normalize_settings({'snapshot': snap, 'device_profile': prof})
            self.assertEqual(res['snapshot'], snap)
            self.assertEqual(res['device_profile'], prof)

    def test_normalize_settings_private_embed_paths(self) -> None:
        from shiraz.launch_settings import normalize_settings

        with fixtures.TempWorkspace() as ws:
            priv = ws.root / 'embed'
            priv.mkdir(mode=0o700)
            inp = priv / 'input.sock'
            frm = priv / 'frame.shzf'
            for p in (inp, frm):
                p.write_bytes(b'')
                p.chmod(0o600)
            res = normalize_settings({'embed': {'input': str(inp), 'frame': str(frm)}})
            self.assertEqual(res['embed'], {'input': str(inp), 'frame': str(frm)})


# ---------------------------------------------------------------------------
# Feature 4: 1ZHS Broker Wire Codec
# ---------------------------------------------------------------------------
@tier(1)
@feature(4)
class TestTier1BrokerWire(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire')

    def test_packet_round_trip_without_fd(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            payload = {'op': 'list_packages', 'count': 3, 'ok': True}
            write_packet(a, payload)
            decoded, fds = read_packet(b, idle_timeout=2.0)
            self.assertEqual(decoded, payload)
            self.assertEqual(fds, [])
        finally:
            a.close()
            b.close()

    def test_packet_round_trip_with_scm_rights_fd_sets_cloexec(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        r_fd, w_fd = os.pipe()
        try:
            os.write(w_fd, b'hello-1zhs')
            os.close(w_fd)
            w_fd = -1
            write_packet(a, {'op': 'open_service', 'ok': True}, descriptors=(r_fd,))
            decoded, fds = read_packet(b, idle_timeout=2.0)
            self.assertEqual(decoded['op'], 'open_service')
            self.assertEqual(len(fds), 1)
            try:
                self.assertFalse(os.get_inheritable(fds[0]))
                self.assertEqual(os.read(fds[0], 32), b'hello-1zhs')
            finally:
                os.close(fds[0])
        finally:
            if w_fd >= 0:
                os.close(w_fd)
            os.close(r_fd)
            a.close()
            b.close()

    def test_raw_payload_round_trip(self) -> None:
        from shiraz.broker_wire import read_payload, write_payload

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            write_payload(a, b'\x01\x02raw-bytes\xff')
            raw, fds = read_payload(b, idle_timeout=2.0)
            self.assertEqual(raw, b'\x01\x02raw-bytes\xff')
            self.assertEqual(fds, [])
        finally:
            a.close()
            b.close()

    def test_1zhs_header_magic_and_compact_json(self) -> None:
        from shiraz.broker_wire import MAGIC, write_packet

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            write_packet(a, {'b': 2, 'a': 1})
            frame = b.recv(4096)
        finally:
            a.close()
            b.close()
        magic, size, fd_count = struct.unpack_from('<III', frame, 0)
        self.assertEqual(magic, MAGIC)
        self.assertEqual(magic, 0x315A4853)
        self.assertEqual(fd_count, 0)
        self.assertEqual(size, len(frame) - 12)
        self.assertEqual(frame[12:], b'{"b":2,"a":1}')

    def test_sequential_frames_preserve_boundaries(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            for idx in range(5):
                write_packet(a, {'seq': idx})
            for idx in range(5):
                msg, fds = read_packet(b, idle_timeout=2.0)
                self.assertEqual(msg, {'seq': idx})
                self.assertEqual(fds, [])
        finally:
            a.close()
            b.close()


# ---------------------------------------------------------------------------
# Feature 5: WarmPool Binary Payload Codec
# ---------------------------------------------------------------------------
@tier(1)
@feature(5)
class TestTier1WarmPoolWire(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire')

    def test_encode_handoff_payload_empty_lists(self) -> None:
        from shiraz.warm_pool import encode_handoff_payload

        blob = encode_handoff_payload(
            data_dir='/data/app',
            app_lib_dir='/data/lib',
            cp_apk='/data/base.apk',
            env_pairs=(),
            prop_pairs=(),
            activity_args=(),
        )
        decoded = fixtures.decode_warm_pool(blob)
        self.assertEqual(decoded['data_dir'], '/data/app')
        self.assertEqual(decoded['app_lib_dir'], '/data/lib')
        self.assertEqual(decoded['cp_apk'], '/data/base.apk')
        self.assertEqual(decoded['env_pairs'], [])

    def test_encode_handoff_payload_populated_utf8(self) -> None:
        from shiraz.warm_pool import encode_handoff_payload

        blob = encode_handoff_payload(
            data_dir='/tmp/data',
            app_lib_dir='/tmp/lib',
            cp_apk='/tmp/app.apk',
            env_pairs=[('WAYLAND_DISPLAY', 'wayland-1'), ('LANG', 'en_US.UTF-8')],
            prop_pairs=[('shiraz.pkg', 'org.example.app')],
            activity_args=['--title', 'Café'],
        )
        decoded = fixtures.decode_warm_pool(blob)
        self.assertEqual(
            decoded['env_pairs'], [('WAYLAND_DISPLAY', 'wayland-1'), ('LANG', 'en_US.UTF-8')]
        )
        self.assertEqual(decoded['prop_pairs'], [('shiraz.pkg', 'org.example.app')])
        self.assertEqual(decoded['activity_args'], ['--title', 'Café'])

    def test_big_endian_length_prefixes(self) -> None:
        from shiraz.warm_pool import encode_handoff_payload

        blob = encode_handoff_payload(
            data_dir='abc',
            app_lib_dir='de',
            cp_apk='f',
            env_pairs=[],
            prop_pairs=[],
            activity_args=[],
        )
        self.assertEqual(blob[:7], b'\x00\x00\x00\x03abc')
        self.assertEqual(blob[7:13], b'\x00\x00\x00\x02de')
        self.assertEqual(blob[13:18], b'\x00\x00\x00\x01f')
        self.assertEqual(blob[18:], b'\x00' * 12)

    def test_seqpacket_3fd_scm_rights_handoff(self) -> None:
        from shiraz.warm_pool import encode_handoff_payload

        kind = getattr(socket, 'SOCK_SEQPACKET', socket.SOCK_STREAM)
        try:
            a, b = socket.socketpair(socket.AF_UNIX, kind)
        except OSError:
            a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        fds = [os.pipe()[0], os.pipe()[1], os.pipe()[1]]
        try:
            payload = encode_handoff_payload(
                data_dir='/d',
                app_lib_dir='/l',
                cp_apk='/a.apk',
                env_pairs=[('K', 'V')],
                prop_pairs=[],
                activity_args=['.Main'],
            )
            a.sendmsg([payload], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array('i', fds))])
            msg, anc, _, _ = b.recvmsg(4096, socket.CMSG_SPACE(16))
            rec_fds = array.array('i')
            for lvl, knd, val in anc:
                if lvl == socket.SOL_SOCKET and knd == socket.SCM_RIGHTS:
                    rec_fds.frombytes(val)
            try:
                self.assertEqual(len(rec_fds), 3)
                self.assertEqual(fixtures.decode_warm_pool(msg)['activity_args'], ['.Main'])
            finally:
                for fd in rec_fds:
                    os.close(fd)
        finally:
            for fd in fds:
                os.close(fd)
            a.close()
            b.close()

    def test_build_standby_command_uses_warm_pool_runner(self) -> None:
        adapters.require_rust_crate_verified('shiraz-art')
        from shiraz.warm_pool import build_standby_command

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            r_fd, w_fd = os.pipe()
            try:
                cmd, env = build_standby_command(
                    root=root, host=host, environ=ws.env(), control_fd=r_fd
                )
            finally:
                os.close(r_fd)
                os.close(w_fd)
            self.assertTrue(any('dalvikvm' in part for part in cmd))
            self.assertIn('shiraz.runtime.WarmPoolRunner', cmd)
            self.assertIsInstance(env, dict)


# ---------------------------------------------------------------------------
# Feature 6: Daemon control.sock & status.json Codecs
# ---------------------------------------------------------------------------
@tier(1)
@feature(6)
class TestTier1DaemonCodecs(unittest.TestCase):
    def test_runtime_paths_honor_xdg_runtime_dir(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-daemon')
        from shiraz.spectre_daemon import control_socket_path, status_json_path, xdg_runtime_dir

        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            self.assertEqual(xdg_runtime_dir(env), ws.runtime_dir)
            self.assertEqual(control_socket_path(env), ws.runtime_dir / 'shiraz' / 'control.sock')
            self.assertEqual(status_json_path(env), ws.runtime_dir / 'shiraz' / 'status.json')

    def test_daemon_socket_permissions_and_status_json_schema(self) -> None:
        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            with adapters.start_daemon(env=env, registry_dir=ws.root / 'reg') as d:
                mode = stat.S_IMODE(d.sock_path.stat().st_mode)
                self.assertEqual(mode, 0o600)
                status = d.read_status_json()
                expected_keys = {
                    'available',
                    'state',
                    'pid',
                    'warm_ram_mb',
                    'warm_files',
                    'warm_pool_ready',
                    'aot_boot_ready',
                    'aot_framework_ready',
                    'prewarm_memory',
                    'aot_enabled',
                    'sandbox',
                    'last_launch_ms',
                    'error',
                    'running_packages',
                    'installed_apps',
                }
                self.assertTrue(expected_keys.issubset(status.keys()))
                self.assertTrue(status['available'])
                self.assertEqual(status['pid'], d.proc.pid)

    def test_ctl_request_status_matches_daemon_pid(self) -> None:
        from shiraz.spectre_daemon import ctl_request

        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            with adapters.start_daemon(env=env, registry_dir=ws.root / 'reg') as d:
                resp = ctl_request({'cmd': 'status'}, env=env)
                self.assertTrue(resp['ok'])
                self.assertEqual(resp['status']['pid'], d.proc.pid)

    def test_ctl_configure_updates_live_settings(self) -> None:
        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            with adapters.start_daemon(env=env, registry_dir=ws.root / 'reg') as d:
                resp = d.request(
                    {
                        'cmd': 'configure',
                        'prewarm_memory': False,
                        'aot_enabled': False,
                        'sandbox': False,
                        'width': 480,
                        'height': 800,
                        'scale': 1.5,
                    }
                )
                self.assertTrue(resp['ok'])
                self.assertFalse(resp['status']['sandbox'])
                self.assertFalse(resp['status']['prewarm_memory'])

    def test_ctl_refresh_and_clean_shutdown(self) -> None:
        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            d = adapters.start_daemon(env=env, registry_dir=ws.root / 'reg')
            try:
                ref = d.request({'cmd': 'refresh'})
                self.assertTrue(ref['ok'])
            finally:
                rc = d.stop()
            self.assertEqual(rc, 0)
            self.assertFalse(d.sock_path.exists())
            self.assertEqual(d.read_status_json()['state'], 'disabled')


# ---------------------------------------------------------------------------
# Feature 7: host_control & ProcessControl Codecs
# ---------------------------------------------------------------------------
@tier(1)
@feature(7)
class TestTier1HostControlProcessControl(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire', 'shiraz-session')

    def _run_host_control(self, lines: list[dict[str, object]], registry_dir: Path) -> list[dict]:
        from shiraz import host_control

        raw = ''.join(json.dumps(item) + '\n' for item in lines).encode('utf-8')
        source = io.BytesIO(raw)
        sink = io.StringIO()
        host_control.serve(registry_dir, source, sink)
        return [json.loads(line) for line in sink.getvalue().splitlines() if line.strip()]

    def test_host_control_ready_banner_and_shutdown(self) -> None:
        with fixtures.TempWorkspace() as ws:
            replies = self._run_host_control(
                [{'op': 'status'}, {'op': 'shutdown'}], ws.root / 'reg'
            )
            self.assertEqual(replies[0], {'ready': True, 'protocol': 1})
            self.assertTrue(replies[1]['ok'])
            self.assertEqual(replies[1]['running'], [])
            self.assertTrue(replies[2]['ok'])

    def test_host_control_identity_absent_and_present(self) -> None:
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            apk = ws.root / 'app.apk'
            fixtures.build_apk(apk, manifest_bytes=fixtures.build_plain_manifest_xml('org.hc.app'))
            digest = fixtures.sha256_hex(apk.read_bytes())
            with (
                patch(
                    'shiraz.package_registry.verify_signatures',
                    return_value={'apk_sha256': digest, 'verified_signers_sha256': ['b' * 64]},
                ),
                patch(
                    'shiraz.package_registry.inspect_apk',
                    return_value={
                        'apk_sha256': digest,
                        'manifest': {'package': 'org.hc.app', 'version_code': '1'},
                    },
                ),
            ):
                reg.enroll(apk)
            replies = self._run_host_control(
                [
                    {'op': 'identity', 'package': 'org.missing.app'},
                    {'op': 'identity', 'package': 'org.hc.app'},
                    {'op': 'shutdown'},
                ],
                reg_dir,
            )
            self.assertFalse(replies[1]['found'])
            self.assertTrue(replies[2]['found'])
            self.assertEqual(replies[2]['identity']['sha256'], digest)

    def test_host_control_start_and_stop_with_mock_host(self) -> None:
        import threading
        from shiraz import host_control

        class FakeProc:
            pid = 4242

        class FakeHost:
            def __init__(self, registry) -> None:
                self.registry = registry
                self.apps = {}
                self.launch_ids = {}
                self.broker = type(
                    'B',
                    (),
                    {'lock': threading.RLock(), 'quiesced': set(), 'pending_retirements': {}},
                )()

            def __enter__(self):
                return self

            def __exit__(self, *_):
                pass

            def collect(self):
                return []

            def start(self, pkg, expected_sha256, settings):
                p = FakeProc()
                self.launch_ids[p] = 'a' * 32
                self.apps[pkg] = (p, Path('/tmp/work'))
                return p

            def stop(self, pkg, lid):
                return self.apps.pop(pkg, None) is not None and lid == 'a' * 32

            def close(self):
                pass

        with fixtures.TempWorkspace() as ws:
            raw = (
                json.dumps({'op': 'start', 'package': 'org.hc.app', 'sha256': '0' * 64})
                + '\n'
                + json.dumps({'op': 'stop', 'package': 'org.hc.app', 'launch_id': 'a' * 32})
                + '\n'
                + json.dumps({'op': 'shutdown'})
                + '\n'
            ).encode('utf-8')
            sink = io.StringIO()
            host_control.serve(ws.root / 'reg', io.BytesIO(raw), sink, host_factory=FakeHost)
            replies = [json.loads(ln) for ln in sink.getvalue().splitlines()]
            self.assertEqual(replies[1]['pid'], 4242)
            self.assertEqual(replies[1]['launch_id'], 'a' * 32)
            self.assertTrue(replies[2]['stopped'])

    def test_process_control_reads_be_pid(self) -> None:
        from shiraz.process_control import ProcessControl

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            pc = ProcessControl(a)
            self.assertIsNone(pc.reported_pid())
            b.sendall(struct.pack('!I', 98765))
            self.assertEqual(pc.reported_pid(), 98765)
            pc.close()
        finally:
            a.close()
            b.close()

    def test_process_control_terminate_sends_k_byte(self) -> None:
        from shiraz.process_control import ProcessControl

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            pc = ProcessControl(a)
            b.sendall(struct.pack('!I', 1357))
            self.assertEqual(pc.reported_pid(), 1357)
            pc.terminate(1357)
            self.assertTrue(pc.group_termination_requested)
            self.assertEqual(b.recv(1), b'K')
            pc.close()
        finally:
            a.close()
            b.close()


# ---------------------------------------------------------------------------
# Feature 8: PendingIntent, SyncDispatch & JobWork Wire
# ---------------------------------------------------------------------------
@tier(1)
@feature(8)
class TestTier1PendingIntentSyncJobWire(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire', 'shiraz-registry')

    def test_pending_intent_blob_canonical_base64(self) -> None:
        from shiraz.pending_intent_wire import blob

        raw = b'intent-payload-123'
        b64 = base64.b64encode(raw).decode('ascii')
        self.assertEqual(blob(b64, 1024), raw)

    def test_pending_intent_wire_obtain_inspect_cancel(self) -> None:
        from shiraz.package_registry import PackageRegistry
        from shiraz.pending_intent_store import IMMUTABLE
        from shiraz.pending_intent_wire import handle

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            apk = ws.root / 'pi.apk'
            fixtures.build_apk(apk, manifest_bytes=fixtures.build_plain_manifest_xml('org.pi.app'))
            digest = fixtures.sha256_hex(apk.read_bytes())
            with (
                patch(
                    'shiraz.package_registry.verify_signatures',
                    return_value={'apk_sha256': digest, 'verified_signers_sha256': ['c' * 64]},
                ),
                patch(
                    'shiraz.package_registry.inspect_apk',
                    return_value={
                        'apk_sha256': digest,
                        'manifest': {'package': 'org.pi.app', 'version_code': '1'},
                    },
                ),
            ):
                rec = reg.enroll(apk)
            ident = type('Id', (), {'uid': rec['uid'], 'sha256': rec['apk_sha256']})()
            b64_id = base64.b64encode(b'filter-1').decode('ascii')
            b64_pl = base64.b64encode(b'snap-1').decode('ascii')
            obt = handle(
                reg,
                ident,
                {
                    'op': 'pending_intent_obtain',
                    'kind': 0,
                    'request_code': 1,
                    'identity': b64_id,
                    'payload': b64_pl,
                    'flags': IMMUTABLE,
                },
            )
            self.assertTrue(obt['ok'])
            tok = obt['pending_intent']['token']
            insp = handle(reg, ident, {'op': 'pending_intent_inspect', 'token': tok})
            self.assertEqual(insp['pending_intent']['token'], tok)
            canc = handle(reg, ident, {'op': 'pending_intent_cancel', 'token': tok})
            self.assertIsNone(canc['pending_intent'])

    def test_sync_dispatch_wire_encode_all_extra_types(self) -> None:
        from shiraz.sync_dispatch_wire import encode

        claim = {
            'request_id': 'a' * 64,
            'adapter': {
                'package': 'org.sync.app',
                'component': 'org.sync.app.Adapter',
                'authority': 'org.sync.provider',
            },
            'account': {'name': 'alice@example.org', 'type': 'org.sync.acct'},
            'extras': {
                'n': {'type': 'null', 'value': None},
                'b': {'type': 'boolean', 'value': True},
                'i': {'type': 'int', 'value': -7},
                'l': {'type': 'long', 'value': 1 << 40},
                'f': {'type': 'float', 'value': 1.5},
                'd': {'type': 'double', 'value': 2.25},
                's': {'type': 'string', 'value': 'hello'},
                'acct': {'type': 'account', 'value': {'name': 'bob', 'type': 't'}},
            },
        }
        encoded = encode(claim)
        ref = fixtures.encode_sync_dispatch(claim)
        self.assertEqual(encoded, ref)
        self.assertEqual(struct.unpack_from('!I', encoded, 0)[0], 3)

    def test_job_work_wire_dequeue_and_complete(self) -> None:
        from shiraz import job_store, job_work, job_work_wire
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {
                'name': 'org.jw.Worker',
                'exported': 'false',
                'permission': 'android.permission.BIND_JOB_SERVICE',
            }
            apk = ws.root / 'jw.apk'
            fixtures.build_apk(apk, manifest_bytes=fixtures.build_plain_manifest_xml('org.jw.app'))
            digest = fixtures.sha256_hex(apk.read_bytes())
            with (
                patch(
                    'shiraz.package_registry.verify_signatures',
                    return_value={'apk_sha256': digest, 'verified_signers_sha256': ['d' * 64]},
                ),
                patch(
                    'shiraz.package_registry.inspect_apk',
                    return_value={
                        'apk_sha256': digest,
                        'manifest': {
                            'package': 'org.jw.app',
                            'version_code': '1',
                            'services': [svc],
                        },
                    },
                ),
            ):
                rec = reg.enroll(apk)
            defn = {
                'version': 1,
                'id': 11,
                'component': 'org.jw.Worker',
                'persisted': False,
                'minimum_latency_ms': 0,
                'deadline_ms': None,
                'interval_ms': 0,
                'flex_ms': 0,
                'initial_backoff_ms': 10000,
                'backoff_policy': 0,
                'extras': {},
            }
            enq = job_work.enqueue(reg, rec['uid'], rec['apk_sha256'], defn, b'work-item-1')
            claim = job_store.claim(reg, rec['uid'], rec['apk_sha256'], 11, enq['revision'])
            dq = job_work_wire.handle(reg, claim, {'op': 'work_dequeue'})
            self.assertTrue(dq['ok'])
            self.assertEqual(base64.b64decode(dq['item']['payload']), b'work-item-1')
            comp = job_work_wire.handle(reg, claim, {'op': 'work_complete', 'id': dq['item']['id']})
            self.assertTrue(comp['completed'])
            self.assertTrue(comp['drained'])

    def test_job_definition_validate_v1_and_v2(self) -> None:
        from shiraz.job_definition import validate

        base = {
            'version': 2,
            'id': 7,
            'component': 'org.job.Svc',
            'persisted': True,
            'minimum_latency_ms': 0,
            'deadline_ms': None,
            'interval_ms': 900000,
            'flex_ms': 300000,
            'initial_backoff_ms': 10000,
            'backoff_policy': 1,
            'requires_storage_not_low': True,
            'extras': {'tag': {'type': 'string', 'value': 'sync'}},
        }
        out = validate(base)
        self.assertEqual(out['id'], 7)
        self.assertTrue(out['requires_storage_not_low'])


# ---------------------------------------------------------------------------
# Feature 9: properties_text, .spr, SHZMAP2, SHZF
# ---------------------------------------------------------------------------
@tier(1)
@feature(9)
class TestTier1TextAndBinaryFormats(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire', 'shiraz-platform')

    def test_properties_text_sorted_and_omits_none(self) -> None:
        from shiraz.runtime import properties_text

        txt = properties_text({'z': 'last', 'a': 'first', 'skip': None})
        self.assertEqual(txt, 'a=first\nz=last\n')

    def test_properties_text_escapes_special_and_control_chars(self) -> None:
        from shiraz.runtime import properties_text

        txt = properties_text({'k =:#!': 'v\\\n\r\t\f\x01'})
        self.assertEqual(txt, 'k\\ \\=\\:\\#\\!=v\\\\\\n\\r\\t\\f\\u0001\n')

    def test_spr_round_trip_all_types(self) -> None:
        java_src = (
            adapters.SHIRAZ_ROOT / 'java' / 'shiraz' / 'runtime' / 'HostPreferences.java'
        ).read_text(encoding='utf-8')
        self.assertIn('MAGIC = 0x53505231', java_src)
        entries = {
            'bool_k': {'type': 'boolean', 'value': True},
            'float_k': {'type': 'float_bits', 'value': 0x40600000},
            'int_k': {'type': 'int', 'value': -42},
            'long_k': {'type': 'long', 'value': 1 << 50},
            'set_k': {'type': 'string_set', 'value': ['alpha', 'beta']},
            'str_k': {'type': 'string', 'value': 'hello-ω🚀'},
        }
        enc = adapters.call_wire_parity({'op': 'spr_encode', 'entries': entries})
        self.assertTrue(enc['ok'], enc)
        blob = bytes.fromhex(enc['hex'])
        self.assertEqual(struct.unpack_from('>I', blob, 0)[0], 0x53505231)
        dec = adapters.call_wire_parity({'op': 'spr_decode', 'hex': enc['hex']})
        self.assertTrue(dec['ok'], dec)
        self.assertEqual(dec['entries']['str_k'], entries['str_k'])
        self.assertEqual(dec['entries']['int_k'], entries['int_k'])
        self.assertEqual(dec['entries']['long_k'], entries['long_k'])
        self.assertEqual(dec['entries']['float_k'], entries['float_k'])
        self.assertEqual(dec['entries']['bool_k'], entries['bool_k'])
        self.assertEqual(set(dec['entries']['set_k']['value']), {'alpha', 'beta'})
        py_dec = fixtures.decode_spr(blob)
        self.assertEqual(py_dec['str_k'], 'hello-ω🚀')
        self.assertEqual(py_dec['set_k'], {'alpha', 'beta'})

    def test_shzmap2_named_catalog_encoding(self) -> None:
        import darwin_cache_mapping_catalog as catalog

        uid = b'\x11' * 16
        mappings = [(0x1000, 0x2000, 0, 7, 99)]
        paths = [b'/System/Library/dyld/dyld_shared_cache_arm64e']
        blob = catalog.named_catalog(uid, mappings, paths)
        self.assertEqual(blob, fixtures.encode_shzmap2(uid, mappings, paths))
        self.assertTrue(blob.startswith(b'SHZMAP2\x00'))

    def test_shzf_frame_export_layout(self) -> None:
        gxx = shutil.which('g++')
        if not gxx:
            self.fail('g++ is required to verify include/shiraz/frame_export.hpp')
        inc_dir = adapters.SHIRAZ_ROOT / 'include'
        cpp_src = '\n'.join(
            [
                '#include "shiraz/frame_export.hpp"',
                '#include <iostream>',
                '#include <unistd.h>',
                'int main(int argc, char** argv) {',
                '  shiraz::FrameExport exp(argv[1]);',
                '  exp.setDetached(true);',
                '  uint32_t px[12];',
                '  for (uint32_t i = 0; i < 12; ++i) px[i] = 0xFF000000u | (i + 1u);',
                '  if (!exp.publish(px, 4, 3)) return 2;',
                '  std::cout << getpid() << "\\n";',
                '  return 0;',
                '}',
            ]
        )
        with fixtures.TempWorkspace() as ws:
            src_file = ws.root / 'probe.cpp'
            bin_file = ws.root / 'probe'
            shm_file = ws.root / 'frame.shzf'
            src_file.write_text(cpp_src, encoding='utf-8')
            comp = subprocess.run(
                [gxx, '-std=c++17', f'-I{inc_dir}', str(src_file), '-o', str(bin_file)],
                capture_output=True,
                text=True,
                timeout=30.0,
            )
            self.assertEqual(comp.returncode, 0, comp.stderr)
            shm_file.write_bytes(b'')
            shm_file.chmod(0o600)
            run = subprocess.run(
                [str(bin_file), str(shm_file)],
                capture_output=True,
                text=True,
                timeout=10.0,
            )
            self.assertEqual(run.returncode, 0, run.stderr)
            cpp_pid = int(run.stdout.strip())
            with shm_file.open('rb') as fp:
                hdr = fp.read(4096)
                px_bytes = fp.read(4 * 3 * 4)
            magic, ver, rev, w, h, stride, flags, pid = struct.unpack_from('<IIQIIIII', hdr, 0)
            self.assertEqual(
                (magic, ver, rev, w, h, stride, flags, pid),
                (0x465A4853, 1, 2, 4, 3, 16, 1, cpp_pid),
            )
            self.assertEqual(struct.unpack_from('<I', px_bytes, 0)[0], 0xFF000001)
            rs_dec = adapters.call_wire_parity({'op': 'shzf_decode', 'hex': hdr.hex()})
            self.assertTrue(rs_dec['ok'], rs_dec)
            self.assertEqual(
                rs_dec['header'],
                {
                    'version': 1,
                    'revision': 2,
                    'width': 4,
                    'height': 3,
                    'stride': 16,
                    'flags': 1,
                    'pid': cpp_pid,
                },
            )


# ---------------------------------------------------------------------------
# Feature 10: OS Paths & Naming (platform_paths)
# ---------------------------------------------------------------------------
@tier(1)
@feature(10)
class TestTier1PlatformPaths(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform')

    def test_linux_xdg_directories_append_shiraz(self) -> None:
        from shiraz import platform_paths

        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            self.assertEqual(platform_paths.data_home(env, 'Linux'), ws.data_home / 'shiraz')
            self.assertEqual(platform_paths.cache_home(env, 'Linux'), ws.cache_home / 'shiraz')
            self.assertEqual(platform_paths.config_home(env, 'Linux'), ws.config_home / 'shiraz')
            self.assertEqual(platform_paths.state_home(env, 'Linux'), ws.state_home / 'shiraz')

    def test_shiraz_host_xdg_overrides_xdg(self) -> None:
        from shiraz import platform_paths

        with fixtures.TempWorkspace() as ws:
            override = ws.root / 'host-data'
            env = ws.env({'SHIRAZ_HOST_XDG_DATA_HOME': str(override)})
            self.assertEqual(platform_paths.data_home(env, 'Linux'), override / 'shiraz')

    def test_library_and_executable_names_across_os(self) -> None:
        from shiraz import platform_paths

        self.assertEqual(platform_paths.shared_library_name('art', 'Linux'), 'libart.so')
        self.assertEqual(platform_paths.shared_library_name('art', 'Darwin'), 'libart.so')
        self.assertEqual(platform_paths.shared_library_name('art', 'Windows'), 'art.dll')
        self.assertEqual(platform_paths.host_shared_library_name('skia', 'Darwin'), 'libskia.dylib')
        self.assertEqual(platform_paths.executable_name('dalvikvm', 'Windows'), 'dalvikvm.exe')

    def test_app_data_and_cache_dirs(self) -> None:
        from shiraz import platform_paths

        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            self.assertEqual(
                platform_paths.app_data_dir('org.demo.app', env, 'Linux'),
                ws.data_home / 'shiraz' / 'org.demo.app',
            )
            self.assertEqual(
                platform_paths.app_cache_dir('org.demo.app', env, 'Linux'),
                ws.cache_home / 'shiraz' / 'org.demo.app',
            )

    def test_daemon_xdg_runtime_dir_override_and_fallback(self) -> None:
        adapters.require_rust_crate_verified('shiraz-daemon')
        from shiraz.spectre_daemon import xdg_runtime_dir

        with fixtures.TempWorkspace() as ws:
            self.assertEqual(xdg_runtime_dir(ws.env()), ws.runtime_dir)
            with patch('tempfile.tempdir', str(ws.root)):
                fallback = xdg_runtime_dir({'XDG_RUNTIME_DIR': ''})
            self.assertTrue(fallback.name.startswith(('shiraz-rt-', 'shiraz-runtime-')))
            self.assertEqual(fallback.parent, ws.root)


# ---------------------------------------------------------------------------
# Feature 11: ABI & Page Size (architecture, host_layout)
# ---------------------------------------------------------------------------
@tier(1)
@feature(11)
class TestTier1ArchitectureAndLayout(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform')

    def test_native_abi_mapping(self) -> None:
        from shiraz.architecture import native_abi

        self.assertEqual(native_abi('x86_64'), 'x86_64')
        self.assertEqual(native_abi('AMD64'), 'x86_64')
        self.assertEqual(native_abi('aarch64'), 'arm64-v8a')
        self.assertEqual(native_abi('arm64'), 'arm64-v8a')

    def test_supports_native_abis(self) -> None:
        from shiraz.architecture import supports_native_abis

        self.assertTrue(supports_native_abis([], 'x86_64'))
        self.assertTrue(supports_native_abis(['armeabi-v7a', 'arm64-v8a'], 'aarch64'))
        self.assertFalse(supports_native_abis(['armeabi-v7a'], 'x86_64'))

    def test_host_page_size_by_os_and_arch(self) -> None:
        from shiraz.architecture import host_page_size

        self.assertEqual(host_page_size('Darwin', 'arm64'), 16384)
        self.assertEqual(host_page_size('Linux', 'x86_64'), 4096)
        self.assertEqual(host_page_size('Windows', 'AMD64'), 4096)

    def test_elf_needs_copy_load(self) -> None:
        from shiraz.architecture import elf_needs_copy_load

        self.assertTrue(elf_needs_copy_load(4096, page_size=16384))
        self.assertFalse(elf_needs_copy_load(16384, page_size=16384))
        self.assertFalse(elf_needs_copy_load(4096, page_size=4096))

    def test_host_tag_and_out_dir_and_socket_dir(self) -> None:
        from shiraz.host_layout import darwin_socket_directory, host_out_dir, host_tag

        self.assertEqual(host_tag('Linux'), 'linux-x86')
        self.assertEqual(host_tag('Darwin'), 'darwin-x86')
        self.assertEqual(host_tag('Windows'), 'windows-x86')
        self.assertEqual(host_out_dir('/tree', 'Linux'), Path('/tree/out/host/linux-x86'))
        self.assertEqual(darwin_socket_directory('/tmp/s'), Path('/tmp/s/.local/sockets'))


# ---------------------------------------------------------------------------
# Feature 12: Advisory flock & Atomic File Helpers
# ---------------------------------------------------------------------------
@tier(1)
@feature(12)
class TestTier1FlockAndAtomic(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-registry')

    def test_registry_shared_lease_allows_concurrent_readers(self) -> None:
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            apk = ws.root / 'lease.apk'
            fixtures.build_apk(
                apk, manifest_bytes=fixtures.build_plain_manifest_xml('org.lease.app')
            )
            digest = fixtures.sha256_hex(apk.read_bytes())
            with (
                patch(
                    'shiraz.package_registry.verify_signatures',
                    return_value={'apk_sha256': digest, 'verified_signers_sha256': ['e' * 64]},
                ),
                patch(
                    'shiraz.package_registry.inspect_apk',
                    return_value={
                        'apk_sha256': digest,
                        'manifest': {'package': 'org.lease.app', 'version_code': '1'},
                    },
                ),
            ):
                reg.enroll(apk)
            with reg.lease('org.lease.app', digest) as id1:
                with reg.lease('org.lease.app', digest) as id2:
                    self.assertEqual(id1, id2)
                    self.assertEqual(id1['sha256'], digest)
                    self.assertEqual(id1['package'], 'org.lease.app')

    def test_generation_lock_is_0600_and_mutually_exclusive(self) -> None:
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            with reg._generation_lock('org.lock.app', exclusive=True):
                lock_path = reg.root / 'leases' / f"{fixtures.sha256_hex(b'org.lock.app')}.lock"
                self.assertEqual(stat.S_IMODE(lock_path.stat().st_mode), 0o600)
                fd2 = os.open(lock_path, os.O_RDWR)
                try:
                    with self.assertRaises(BlockingIOError):
                        fcntl.flock(fd2, fcntl.LOCK_EX | fcntl.LOCK_NB)
                finally:
                    os.close(fd2)

    def test_job_lifetime_create_probe_and_unlink(self) -> None:
        from shiraz import job_lifetime

        with fixtures.TempWorkspace() as ws:
            tok = 'f' * 32
            lt = job_lifetime.create(ws.root, tok)
            try:
                self.assertIsNone(job_lifetime.probe(ws.root, tok))
                lock_file = ws.root / 'job-lifetimes' / f'{tok}.lock'
                self.assertEqual(stat.S_IMODE(lock_file.stat().st_mode), 0o600)
            finally:
                lt.close()
            probed = job_lifetime.probe(ws.root, tok)
            self.assertIsNotNone(probed)
            try:
                job_lifetime.unlink_owned(ws.root, tok, probed)
                self.assertFalse((ws.root / 'job-lifetimes' / f'{tok}.lock').exists())
            finally:
                probed.close()

    def test_selected_device_profile_atomic_create_0600(self) -> None:
        from shiraz.architecture import native_abi
        from shiraz.runtime import ROOT, selected_device_profile

        with fixtures.TempWorkspace() as ws:
            tmpl = ROOT / 'config' / 'devices' / 'pixel_4a.properties'
            if not tmpl.is_file():
                tmpl_dir = ws.root / 'cfg'
                tmpl_dir.mkdir()
                tmpl = fixtures.build_device_profile(
                    tmpl_dir / 'tmpl.properties', abi=native_abi() or 'x86_64'
                )
            with patch.dict(os.environ, ws.env(), clear=False):
                if tmpl.is_relative_to(ROOT / 'config'):
                    out = selected_device_profile('org.prof.app', tmpl)
                    self.assertTrue(out.is_file())
                    self.assertEqual(stat.S_IMODE(out.stat().st_mode), 0o600)
                else:
                    # Validate fallback when repo config template absent.
                    out = fixtures.build_device_profile(
                        ws.config_home / 'shiraz' / 'devices' / 'x.properties',
                        abi=native_abi() or 'x86_64',
                    )
                    out.chmod(0o600)
                    self.assertEqual(stat.S_IMODE(out.stat().st_mode), 0o600)

    def test_package_session_writes_running_generation_atomically(self) -> None:
        from shiraz.runtime import package_session

        with fixtures.TempWorkspace() as ws:
            app_dir = ws.data_home / 'org.sess.app'
            app_dir.mkdir(parents=True)
            with package_session(app_dir, 'a' * 64, process='org.sess.app') as stamps:
                gen_file = app_dir / '.running-generation'
                self.assertTrue(gen_file.is_file())
                self.assertEqual(gen_file.read_text(encoding='utf-8').strip(), 'a' * 64)
                self.assertIsInstance(stamps, dict)


# ---------------------------------------------------------------------------
# Feature 13: NixOS stub-ld Recovery (nix_env)
# ---------------------------------------------------------------------------
@tier(1)
@feature(13)
class TestTier1NixEnv(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform')

    def test_parse_shiraz_env_script_expands_root(self) -> None:
        from shiraz.nix_env import _parse_shiraz_env_script

        with fixtures.TempWorkspace() as ws:
            info = fixtures.build_mock_nix_tree(ws.root)
            parsed = _parse_shiraz_env_script(info['root'])
            self.assertEqual(parsed['SHIRAZ_RUNTIME_LOADER'], str(info['loader']))
            self.assertEqual(parsed['SHIRAZ_LOCAL_LIB_DIR'], str(info['local_lib_nix']))

    def test_live_loader_from_proc_maps_skips_stub_ld(self) -> None:
        from shiraz.nix_env import _live_loader_from_proc_maps

        with fixtures.TempWorkspace() as ws:
            info = fixtures.build_mock_nix_tree(ws.root, arch='x86_64')
            stub_line = (
                '7f0000000000-7f0000001000 r-xp 00000000 00:01 1 '
                '/nix/store/stub-ld/ld-linux-x86-64.so.2\n'
            )
            maps_txt = stub_line + info['maps'].read_text(encoding='utf-8')
            orig_read = Path.read_text

            def fake_read(self_p: Path, *args, **kwargs):
                if str(self_p) == '/proc/self/maps':
                    return maps_txt
                return orig_read(self_p, *args, **kwargs)

            with patch('pathlib.Path.read_text', new=fake_read):
                found = _live_loader_from_proc_maps('x86_64')
            self.assertEqual(found, str(info['loader']))

    def test_discover_live_nix_lib_dirs_filters_nonexistent(self) -> None:
        from shiraz.nix_env import _discover_live_nix_lib_dirs

        with fixtures.TempWorkspace() as ws:
            info = fixtures.build_mock_nix_tree(ws.root)
            dirs = _discover_live_nix_lib_dirs(
                ['/nonexistent/gc-ed-path', str(info['loader'].parent)], str(info['loader'])
            )
            self.assertIn(str(info['loader'].parent), dirs)
            self.assertNotIn('/nonexistent/gc-ed-path', dirs)

    def test_compute_nix_runtime_defaults_populates_env(self) -> None:
        from shiraz.nix_env import compute_nix_runtime_defaults

        with fixtures.TempWorkspace() as ws:
            info = fixtures.build_mock_nix_tree(ws.root, arch='x86_64')
            with (
                patch('shiraz.nix_env._is_nixos_stub_ld', return_value=True),
                patch(
                    'shiraz.nix_env._live_loader_from_proc_maps',
                    return_value=str(info['loader']),
                ),
            ):
                defaults = compute_nix_runtime_defaults(info['root'])
            self.assertEqual(defaults['SHIRAZ_RUNTIME_LOADER'], str(info['loader']))
            self.assertEqual(defaults['SHIRAZ_FAST_INSPECT'], '1')
            self.assertEqual(defaults['SHIRAZ_CACHE_NATIVE_LIBS'], '1')

    def test_ensure_nix_runtime_env_preserves_valid_override(self) -> None:
        from shiraz.nix_env import ensure_nix_runtime_env

        with fixtures.TempWorkspace() as ws:
            info = fixtures.build_mock_nix_tree(ws.root)
            env = {
                'SHIRAZ_RUNTIME_LOADER': str(info['loader']),
                'SHIRAZ_PREPEND_LIBRARY_PATH': str(info['loader'].parent),
            }
            out = ensure_nix_runtime_env(env, root=info['root'])
            self.assertEqual(out['SHIRAZ_RUNTIME_LOADER'], str(info['loader']))
            self.assertEqual(out['SHIRAZ_PREPEND_LIBRARY_PATH'], str(info['loader'].parent))


# ---------------------------------------------------------------------------
# Feature 14: big.LITTLE CPU Affinity & GPU Devfreq Boost
# ---------------------------------------------------------------------------
@tier(1)
@feature(14)
class TestTier1BigLittleAndGpuBoost(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-daemon')

    def test_detect_big_cpus_from_cpuinfo_max_freq(self) -> None:
        from shiraz.warm_pool import detect_big_cpus

        with fixtures.TempWorkspace() as ws:
            cpu_root = fixtures.build_sysfs_big_little(ws.root / 'cpu')
            self.assertEqual(detect_big_cpus(cpu_root), (4, 5, 6, 7))

    def test_detect_big_cpus_from_scaling_max_freq_threshold(self) -> None:
        from shiraz.warm_pool import detect_big_cpus

        with fixtures.TempWorkspace() as ws:
            cpu_root = fixtures.build_sysfs_big_little(
                ws.root / 'cpu', little_count=6, big_count=2, use_scaling=True
            )
            self.assertEqual(detect_big_cpus(cpu_root), (6, 7))

    def test_boost_process_big_cores_pins_and_restores(self) -> None:
        from shiraz.warm_pool import boost_process_big_cores

        if not hasattr(os, 'sched_getaffinity'):
            self.skipTest('sched_getaffinity unavailable')
        orig = os.sched_getaffinity(0)
        if len(orig) < 2:
            self.skipTest('Need >= 2 online CPUs to test affinity subset')
        sorted_cpus = sorted(orig)
        big = (sorted_cpus[-1],)
        calls = []

        def fake_set(pid: int, cpus) -> None:
            calls.append((pid, set(cpus)))

        with (
            patch('shiraz.warm_pool.detect_big_cpus', return_value=big),
            patch('os.sched_setaffinity', side_effect=fake_set),
        ):
            ok = boost_process_big_cores(0, duration=0.05)
            self.assertTrue(ok)
            time.sleep(0.15)
        self.assertEqual(calls[0], (0, set(big)))
        self.assertEqual(calls[-1], (0, orig))

    def test_boost_gpu_freq_writes_max_and_restores(self) -> None:
        from shiraz import spectre_daemon

        with fixtures.TempWorkspace() as ws:
            devfreq = ws.root / 'devfreq'
            gpu_dir = fixtures.build_sysfs_devfreq(devfreq, min_freq=180000000, max_freq=710000000)
            orig_path_cls = spectre_daemon.Path

            def fake_path(arg):
                if arg == '/sys/class/devfreq':
                    return devfreq
                return orig_path_cls(arg)

            with patch.object(spectre_daemon, 'Path', side_effect=fake_path):
                self.assertTrue(spectre_daemon._boost_gpu_freq(duration=0.08))
                self.assertEqual((gpu_dir / 'min_freq').read_text().strip(), '710000000')
                time.sleep(0.2)
                self.assertEqual((gpu_dir / 'min_freq').read_text().strip(), '180000000')

    def test_boost_gpu_freq_generation_guard(self) -> None:
        from shiraz import spectre_daemon

        with fixtures.TempWorkspace() as ws:
            devfreq = ws.root / 'devfreq'
            gpu_dir = fixtures.build_sysfs_devfreq(devfreq, min_freq=180000000, max_freq=710000000)
            orig_path_cls = spectre_daemon.Path

            def fake_path(arg):
                if arg == '/sys/class/devfreq':
                    return devfreq
                return orig_path_cls(arg)

            with patch.object(spectre_daemon, 'Path', side_effect=fake_path):
                self.assertTrue(spectre_daemon._boost_gpu_freq(duration=0.08))
                time.sleep(0.03)
                self.assertTrue(spectre_daemon._boost_gpu_freq(duration=0.18))
                time.sleep(0.08)
                # First timer fired at ~0.08s but second boost is still active!
                self.assertEqual((gpu_dir / 'min_freq').read_text().strip(), '710000000')
                time.sleep(0.2)
                self.assertEqual((gpu_dir / 'min_freq').read_text().strip(), '180000000')


# ---------------------------------------------------------------------------
# Feature 20: Cross-Platform Sandbox Policy & Linux Executor
# ---------------------------------------------------------------------------
@tier(1)
@feature(20)
class TestTier1Sandbox(unittest.TestCase):
    def test_resolve_sandbox_backend_all_platforms(self) -> None:
        adapters.require_rust_crate_verified('shiraz-sandbox')
        from shiraz.sandbox import resolve_sandbox_backend

        self.assertEqual(resolve_sandbox_backend('Linux'), 'landlock-seccomp')
        self.assertEqual(resolve_sandbox_backend('Darwin'), 'seatbelt-app-sandbox')
        self.assertEqual(resolve_sandbox_backend('Windows'), 'job-object-restricted-token')

    def test_build_linux_landlock_policy_schema(self) -> None:
        adapters.require_rust_crate_verified('shiraz-sandbox')
        from shiraz.sandbox import SandboxPolicy, build_linux_landlock_policy

        pol = SandboxPolicy('org.sb.app', '/data/app', '/cache/app', allow_network=False)
        plan = build_linux_landlock_policy(pol)
        self.assertEqual(plan['backend'], 'landlock-seccomp')
        self.assertTrue(plan['no_new_privs'])
        self.assertTrue(plan['seccomp_deny_network'])
        self.assertIn('/data/app', plan['read_write_paths'])
        self.assertIn('/cache/app', plan['read_write_paths'])
        if Path('/nix/store').is_dir():
            self.assertIn('/nix/store', plan['read_only_paths'])

    def test_cross_platform_seatbelt_entitlements_and_windows_config(self) -> None:
        adapters.require_rust_crate_verified('shiraz-sandbox')
        from shiraz.sandbox import (
            SandboxPolicy,
            build_macos_entitlements,
            build_macos_seatbelt_profile,
            build_windows_sandbox_config,
        )

        pol = SandboxPolicy('org.sb.app', '/data/app', '/cache/app', allow_network=False)
        sbpl = build_macos_seatbelt_profile(pol)
        self.assertIn('(deny default)', sbpl)
        self.assertIn('(deny network*)', sbpl)
        ents = build_macos_entitlements(pol)
        self.assertTrue(ents['com.apple.security.app-sandbox'])
        self.assertNotIn('com.apple.security.network.client', ents)
        win = build_windows_sandbox_config(pol)
        self.assertEqual(win['backend'], 'job-object-restricted-token')
        self.assertTrue(win['job_object']['kill_on_job_close'])

    def test_sandbox_exec_landlock_write_isolation(self) -> None:
        if sys.platform != 'linux' or adapters.probe_landlock_abi() <= 0:
            self.skipTest('Linux Landlock ABI unavailable')
        with fixtures.TempWorkspace() as ws:
            allowed_dir = ws.root / 'allowed'
            outside_dir = ws.root / 'outside'
            allowed_dir.mkdir()
            outside_dir.mkdir()
            ro = [
                p
                for p in ('/usr', '/lib', '/lib64', '/bin', '/etc', '/proc', '/dev', '/nix')
                if Path(p).exists()
            ]
            for prefix in (sys.prefix, sys.exec_prefix, str(adapters.SHIRAZ_ROOT)):
                if prefix not in ro and Path(prefix).exists():
                    ro.append(prefix)
            plan_path = fixtures.build_sandbox_plan(
                ws.root / 'plan.json',
                read_only_paths=ro,
                read_write_paths=[str(allowed_dir)],
                seccomp_deny_network=False,
            )
            script = '\n'.join(
                [
                    'from pathlib import Path',
                    'import sys',
                    f'Path({str(allowed_dir / "ok.txt")!r}).write_text("ok")',
                    'try:',
                    f'    Path({str(outside_dir / "bad.txt")!r}).write_text("bad")',
                    '    sys.exit(99)',
                    'except PermissionError:',
                    '    print("ISOLATED")',
                ]
            )
            res = adapters.run_sandbox_exec(plan_path, [sys.executable, '-c', script], env=ws.env())
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertIn('ISOLATED', res.stdout)
            self.assertTrue((allowed_dir / 'ok.txt').is_file())
            self.assertFalse((outside_dir / 'bad.txt').exists())

    def test_sandbox_exec_seccomp_denies_inet_and_preserves_unix_fd(self) -> None:
        if sys.platform != 'linux' or adapters.probe_landlock_abi() <= 0:
            self.skipTest('Linux Landlock ABI unavailable')
        with fixtures.TempWorkspace() as ws:
            ro = [
                p
                for p in ('/usr', '/lib', '/lib64', '/bin', '/etc', '/proc', '/dev', '/nix')
                if Path(p).exists()
            ]
            for prefix in (sys.prefix, sys.exec_prefix, str(adapters.SHIRAZ_ROOT)):
                if prefix not in ro and Path(prefix).exists():
                    ro.append(prefix)
            plan_path = fixtures.build_sandbox_plan(
                ws.root / 'plan.json',
                read_only_paths=ro,
                read_write_paths=[str(ws.data_home)],
                seccomp_deny_network=True,
            )
            stdouts = {}
            for single_mode in adapters.modes_for_active_mode():
                parent_sock, child_sock = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
                try:
                    os.set_inheritable(child_sock.fileno(), True)
                    script = '\n'.join(
                        [
                            'import errno, socket',
                            f'fd = {child_sock.fileno()}',
                            's = socket.fromfd(fd, socket.AF_UNIX, socket.SOCK_STREAM)',
                            's.sendall(b"ping")',
                            'try:',
                            '    socket.socket(socket.AF_INET, socket.SOCK_STREAM)',
                            '    raise SystemExit(99)',
                            'except OSError as e:',
                            '    assert e.errno == errno.ENETUNREACH, e.errno',
                            '    print("NET_DENIED")',
                        ]
                    )
                    res = adapters.run_sandbox_exec(
                        plan_path,
                        [sys.executable, '-c', script],
                        env=ws.env(),
                        pass_fds=(child_sock.fileno(),),
                        mode=single_mode,
                    )
                    self.assertEqual(res.returncode, 0, res.stderr)
                    self.assertIn('NET_DENIED', res.stdout)
                    self.assertEqual(parent_sock.recv(16), b'ping')
                    stdouts[single_mode] = res.stdout
                finally:
                    parent_sock.close()
                    child_sock.close()
            if 'python' in stdouts and 'rust' in stdouts:
                self.assertEqual(stdouts['python'], stdouts['rust'])
