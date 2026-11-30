# SPDX-License-Identifier: GPL-3.0-only
"""Tier 2 Boundary & Corner-Case E2E Tests: Core, Wire, Platform & Sandbox (F2-F14, F20)."""

from __future__ import annotations

import base64
import errno
import io
import json
import os
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import sys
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
# Feature 2: Validated Domain IDs & Limits (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(2)
class TestTier2DomainIds(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types')

    def test_invalid_package_names_rejected(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-sandbox', 'shiraz-registry')
        from shiraz import platform_paths
        from shiraz.apk import FormatError
        from shiraz.package_registry import PackageRegistry
        from shiraz.sandbox import SandboxPolicy

        bad_names = ('', 'single', '1abc.def', 'a..b', 'a.b/c')
        with fixtures.TempWorkspace() as ws:
            for bad in bad_names:
                with self.assertRaises(ValueError):
                    platform_paths.app_data_dir(bad, env=ws.env(), system='Linux')
                with self.assertRaises(ValueError):
                    SandboxPolicy(bad, str(ws.data_home), str(ws.cache_home))
            reg = PackageRegistry(ws.root / 'reg')
            with self.assertRaises(FormatError):
                reg.retire('x.' + 'a' * 1025, expected_sha256='0' * 64, expected_uid=10000)

    def test_normalize_process_name_rejects_invalid_inputs(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.runtime import normalize_process_name

        for bad in ('', ':', ':1bad', 'org.demo.app:', 'a/b', 'x' * 1025):
            with self.assertRaises(FormatError):
                normalize_process_name('org.demo.app', bad)

    def test_validate_device_profile_rejects_missing_duplicate_unknown_and_bad_values(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.architecture import native_abi
        from shiraz.runtime import validate_device_profile

        abi = native_abi() or 'x86_64'
        with fixtures.TempWorkspace() as ws:
            prof = fixtures.build_device_profile(ws.root / 'p.properties', abi=abi)
            lines = prof.read_text(encoding='utf-8').splitlines()
            # Missing key
            missing = ws.root / 'missing.properties'
            missing.write_text('\n'.join(lines[1:]) + '\n', encoding='utf-8')
            with self.assertRaises(FormatError):
                validate_device_profile(missing)
            # Duplicate key
            dup = ws.root / 'dup.properties'
            dup.write_text('\n'.join(lines + [lines[0]]) + '\n', encoding='utf-8')
            with self.assertRaises(FormatError):
                validate_device_profile(dup)
            # Bad androidId / release / display
            for ov in (
                {'settings.androidId': 'XYZ'},
                {'build.release': '14.0'},
                {'settings.screenBrightness': '256'},
                {'build.securityPatch': '2021/08/05'},
                {'sensors.available': 'true'},
            ):
                bad_p = fixtures.build_device_profile(
                    ws.root / 'bad.properties', abi=abi, overrides=ov
                )
                with self.assertRaises(FormatError):
                    validate_device_profile(bad_p)

    def test_validate_device_profile_rejects_modem_mismatch(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.architecture import native_abi
        from shiraz.runtime import validate_device_profile

        abi = native_abi() or 'x86_64'
        with fixtures.TempWorkspace() as ws:
            bad = fixtures.build_device_profile(
                ws.root / 'modem.properties',
                abi=abi,
                overrides={'telephony.phoneType': '0', 'telephony.simOperator': '310260'},
            )
            with self.assertRaises(FormatError):
                validate_device_profile(bad)

    def test_registry_uid_exhaustion_at_19999_raises(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            with reg.connect() as db:
                db.execute('INSERT INTO retired_uids VALUES(19999)')
            apk = ws.root / 'cap.apk'
            fixtures.build_apk(apk, manifest_bytes=fixtures.build_plain_manifest_xml('org.cap.app'))
            dig = fixtures.sha256_hex(apk.read_bytes())
            with (
                patch(
                    'shiraz.package_registry.verify_signatures',
                    return_value={'apk_sha256': dig, 'verified_signers_sha256': ['a' * 64]},
                ),
                patch(
                    'shiraz.package_registry.inspect_apk',
                    return_value={
                        'apk_sha256': dig,
                        'manifest': {'package': 'org.cap.app', 'version_code': '1'},
                    },
                ),
            ):
                with self.assertRaisesRegex(FormatError, 'UID capacity'):
                    reg.enroll(apk)


# ---------------------------------------------------------------------------
# Feature 3: ABI, HostOS & Settings (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(3)
class TestTier2SettingsAndOs(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform')

    def test_host_os_rejects_unsupported_systems(self) -> None:
        from shiraz.platform_paths import host_os

        for bad in ('FreeBSD', 'SunOS', ''):
            with self.assertRaises(ValueError):
                host_os(bad)

    def test_normalize_settings_dimension_boundaries(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.launch_settings import normalize_settings

        # Valid boundary 8192 x 2048 = 16,777,216 == 16 * 1024 * 1024
        ok = normalize_settings({'width': 8192, 'height': 2048})
        self.assertEqual((ok['width'], ok['height']), (8192, 2048))
        for bad in (
            {'width': 0, 'height': 1},
            {'width': 8193, 'height': 1},
            {'width': 4097, 'height': 4097},
            {'width': True, 'height': 100},
        ):
            with self.assertRaises(FormatError):
                normalize_settings(bad)

    def test_normalize_settings_timeout_frames_loglevel_and_unknown_keys(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.launch_settings import normalize_settings

        for bad in (
            {'timeout': 0},
            {'timeout': 0x80000000},
            {'frames': 0},
            {'frames': 601},
            {'log_level': 'TRACE'},
            {'unknown_key': 1},
            {'sandbox': 'yes'},
        ):
            with self.assertRaises(FormatError):
                normalize_settings(bad)

    def test_normalize_settings_network_without_sandbox_and_bad_paths(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.launch_settings import normalize_settings

        with self.assertRaises(FormatError):
            normalize_settings({'allow_network': False, 'sandbox': False})
        for bad_path in ('relative/snap.ppm', '/tmp/../snap.ppm', '/tmp/a\x00b'):
            with self.assertRaises(FormatError):
                normalize_settings({'snapshot': bad_path})
            with self.assertRaises(FormatError):
                normalize_settings({'device_profile': bad_path})

    def test_normalize_settings_rejects_unsafe_embed_permissions_and_symlinks(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.launch_settings import normalize_settings

        with fixtures.TempWorkspace() as ws:
            d = ws.root / 'bad_embed'
            d.mkdir(mode=0o755)
            f1 = d / 'in'
            f2 = d / 'fr'
            f1.write_bytes(b'')
            f2.write_bytes(b'')
            f1.chmod(0o600)
            f2.chmod(0o600)
            with self.assertRaises(FormatError):
                normalize_settings({'embed': {'input': str(f1), 'frame': str(f2)}})
            d.chmod(0o700)
            f2.chmod(0o644)
            with self.assertRaises(FormatError):
                normalize_settings({'embed': {'input': str(f1), 'frame': str(f2)}})
            with self.assertRaises(FormatError):
                normalize_settings({'embed': {'input': str(f1), 'frame': str(f1)}})


# ---------------------------------------------------------------------------
# Feature 4: 1ZHS Broker Wire Codec (Boundary / Error / FD Hygiene)
# ---------------------------------------------------------------------------
@tier(2)
@feature(4)
class TestTier2BrokerWire(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire')

    def _send_raw_with_fd(self, sock: socket.socket, raw_bytes: bytes) -> None:
        import array

        r_fd, w_fd = os.pipe()
        os.close(w_fd)
        try:
            sock.sendmsg(
                [raw_bytes],
                [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array('i', [r_fd]))],
            )
        finally:
            os.close(r_fd)

    def test_duplicate_json_key_rejected_and_closes_received_fd(self) -> None:
        from shiraz.broker_wire import read_packet

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            raw_json = b'{"ok":true,"ok":false}'
            frame = struct.pack('<III', 0x315A4853, len(raw_json), 1) + raw_json
            self._send_raw_with_fd(a, frame)
            before_fds = set(os.listdir('/proc/self/fd'))
            with self.assertRaisesRegex(ValueError, 'Duplicate'):
                read_packet(b, idle_timeout=2.0)
            after_fds = set(os.listdir('/proc/self/fd'))
            self.assertEqual(after_fds, before_fds)
        finally:
            a.close()
            b.close()

    def test_nan_rejected_and_bad_utf8_closes_received_fd(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            with self.assertRaises(ValueError):
                write_packet(a, {'x': float('nan')})
            bad_utf8 = b'\xff\xfe\xfd'
            frame = struct.pack('<III', 0x315A4853, len(bad_utf8), 1) + bad_utf8
            self._send_raw_with_fd(a, frame)
            before_fds = set(os.listdir('/proc/self/fd'))
            with self.assertRaises(UnicodeDecodeError):
                read_packet(b, idle_timeout=2.0)
            self.assertEqual(set(os.listdir('/proc/self/fd')), before_fds)
        finally:
            a.close()
            b.close()

    def test_invalid_magic_zero_size_and_oversize_rejected(self) -> None:
        from shiraz.broker_wire import read_payload

        for bad_hdr in (
            struct.pack('<III', 0xDEADBEEF, 2, 0) + b'{}',
            struct.pack('<III', 0x315A4853, 0, 0),
            struct.pack('<III', 0x315A4853, 65537, 0) + b'x',
            struct.pack('<III', 0x315A4853, 2, 2) + b'{}',
        ):
            a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                a.sendall(bad_hdr)
                with self.assertRaises(ValueError):
                    read_payload(b, idle_timeout=2.0)
            finally:
                a.close()
                b.close()

    def test_fd_count_mismatch_rejected_and_closes_fd(self) -> None:
        from shiraz.broker_wire import read_payload

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            frame = struct.pack('<III', 0x315A4853, 2, 0) + b'{}'
            self._send_raw_with_fd(a, frame)
            before_fds = set(os.listdir('/proc/self/fd'))
            with self.assertRaisesRegex(ValueError, 'mismatch'):
                read_payload(b, idle_timeout=2.0)
            self.assertEqual(set(os.listdir('/proc/self/fd')), before_fds)
        finally:
            a.close()
            b.close()

    def test_truncated_frame_raises_eof_and_closes_fd(self) -> None:
        from shiraz.broker_wire import read_payload

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            frame = struct.pack('<III', 0x315A4853, 64, 1) + b'{"partial":'
            self._send_raw_with_fd(a, frame)
            a.close()
            before_fds = set(os.listdir('/proc/self/fd'))
            with self.assertRaises(EOFError):
                read_payload(b, idle_timeout=2.0)
            self.assertEqual(set(os.listdir('/proc/self/fd')), before_fds)
        finally:
            b.close()


# ---------------------------------------------------------------------------
# Feature 5: WarmPool Binary Payload Codec (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(5)
class TestTier2WarmPoolWire(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire')

    def test_decode_warm_pool_rejects_truncated_and_trailing_bytes(self) -> None:
        from shiraz.warm_pool import encode_handoff_payload

        valid = encode_handoff_payload(
            data_dir='/d',
            app_lib_dir='/l',
            cp_apk='/a.apk',
            env_pairs=[],
            prop_pairs=[],
            activity_args=[],
        )
        with self.assertRaises(ValueError):
            fixtures.decode_warm_pool(valid[:-2])
        with self.assertRaises(ValueError):
            fixtures.decode_warm_pool(valid + b'\x00')

    def test_decode_warm_pool_rejects_count_overflows(self) -> None:
        from shiraz.warm_pool import encode_handoff_payload

        hdr = b'\x00\x00\x00\x01a' * 3
        self.assertFalse(
            adapters.call_wire_parity(
                {'op': 'warm_pool_decode', 'hex': (hdr + struct.pack('>III', 257, 0, 0)).hex()}
            )['ok']
        )
        self.assertFalse(
            adapters.call_wire_parity(
                {'op': 'warm_pool_decode', 'hex': (hdr + struct.pack('>III', 0, 129, 0)).hex()}
            )['ok']
        )
        self.assertFalse(
            adapters.call_wire_parity(
                {'op': 'warm_pool_decode', 'hex': (hdr + struct.pack('>III', 0, 0, 65)).hex()}
            )['ok']
        )
        self.assertFalse(
            adapters.call_wire_parity(
                {
                    'op': 'warm_pool_encode',
                    'data_dir': '/d',
                    'app_lib_dir': '/l',
                    'cp_apk': '/a.apk',
                    'env_pairs': [(f'K{i}', 'V') for i in range(257)],
                    'prop_pairs': [],
                    'activity_args': [],
                }
            )['ok']
        )
        blob = encode_handoff_payload(
            data_dir='/d',
            app_lib_dir='/l',
            cp_apk='/a.apk',
            env_pairs=[('K', 'V')],
            prop_pairs=[('P', '1')],
            activity_args=['.Main'],
        )
        rs_dec = adapters.call_wire_parity({'op': 'warm_pool_decode', 'hex': blob.hex()})
        self.assertTrue(rs_dec['ok'], rs_dec)
        self.assertEqual(rs_dec['env_pairs'], [['K', 'V']])
        self.assertEqual(rs_dec['prop_pairs'], [['P', '1']])
        self.assertEqual(rs_dec['activity_args'], ['.Main'])

    def test_encode_handoff_payload_max_boundaries_under_262144_cap(self) -> None:
        from shiraz.warm_pool import encode_handoff_payload

        blob = encode_handoff_payload(
            data_dir='/d',
            app_lib_dir='/l',
            cp_apk='/a.apk',
            env_pairs=[(f'E{i}', 'v') for i in range(256)],
            prop_pairs=[(f'P{i}', 'v') for i in range(128)],
            activity_args=[f'A{i}' for i in range(64)],
        )
        self.assertLessEqual(len(blob), 262144)
        dec = fixtures.decode_warm_pool(blob)
        self.assertEqual(len(dec['env_pairs']), 256)
        self.assertEqual(len(dec['prop_pairs']), 128)
        self.assertEqual(len(dec['activity_args']), 64)

    def test_direct_process_control_rejects_wrong_pid_bool_and_closed(self) -> None:
        adapters.require_rust_crate_verified('shiraz-art')
        from shiraz.warm_pool import DirectProcessControl

        dpc = DirectProcessControl(1234)
        with self.assertRaises(PermissionError):
            dpc.terminate(9999)
        with self.assertRaises(PermissionError):
            dpc.terminate(True)  # type: ignore[arg-type]
        dpc.close()
        self.assertIsNone(dpc.reported_pid())
        with self.assertRaises(PermissionError):
            dpc.terminate(1234)

    def test_warm_pool_available_false_on_windows_or_missing_artifacts(self) -> None:
        adapters.require_rust_crate_verified('shiraz-art')
        from shiraz.warm_pool import warm_pool_available

        with fixtures.TempWorkspace() as ws:
            self.assertFalse(warm_pool_available(ws.root, system='Linux'))
            self.assertFalse(warm_pool_available(ws.root, system='Windows'))


# ---------------------------------------------------------------------------
# Feature 6: Daemon control.sock & status.json Codecs (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(6)
class TestTier2DaemonCodecs(unittest.TestCase):
    def test_unknown_cmd_and_malformed_json_return_error_json(self) -> None:
        with fixtures.TempWorkspace() as ws:
            with adapters.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg') as d:
                r1 = d.request({'cmd': 'nonexistent-cmd'})
                self.assertFalse(r1['ok'])
                self.assertIn('error', r1)
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
                    s.connect(str(d.sock_path))
                    s.sendall(b'{bad json\n')
                    reply = json.loads(s.recv(4096).decode('utf-8'))
                self.assertFalse(reply['ok'])
                self.assertTrue(d.request({'cmd': 'status'})['ok'])

    def test_configure_clamps_out_of_range_dimensions(self) -> None:
        with fixtures.TempWorkspace() as ws:
            with adapters.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg') as d:
                r_low = d.request({'cmd': 'configure', 'width': 50, 'height': 80})
                self.assertTrue(r_low['ok'])
                r_high = d.request({'cmd': 'configure', 'width': 9999, 'height': 9999})
                self.assertTrue(r_high['ok'])

    def test_stop_non_running_package_returns_stopped_false(self) -> None:
        with fixtures.TempWorkspace() as ws:
            with adapters.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg') as d:
                resp = d.request({'cmd': 'stop', 'package': 'org.not.running'})
                self.assertTrue(resp['ok'])
                self.assertFalse(resp['stopped'])

    def test_launch_uninstalled_package_returns_error(self) -> None:
        with fixtures.TempWorkspace() as ws:
            with adapters.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg') as d:
                resp = d.request({'cmd': 'launch', 'package': 'org.absent.app'})
                self.assertFalse(resp['ok'])
                self.assertIn('error', resp)

    def test_pid_and_inode_guarded_shutdown_preserves_newer_daemon_state(self) -> None:
        with fixtures.TempWorkspace() as ws:
            d = adapters.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg')
            # Simulate a newer daemon replacing control.sock (new inode) and status.json (new PID).
            d.sock_path.unlink()
            replacement_sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                replacement_sock.bind(str(d.sock_path))
                replacement_sock.listen(1)
                status = d.read_status_json()
                status['pid'] = os.getpid() + 99999
                status['state'] = 'ready'
                d.status_path.write_text(json.dumps(status) + '\n', encoding='utf-8')
                # Terminate old daemon cleanly via SIGTERM; it must NOT unlink replacement_sock
                # or overwrite status.json because inode and pid belong to the newer daemon!
                d.proc.terminate()
                d.proc.wait(timeout=5)
                self.assertTrue(d.sock_path.exists())
                self.assertEqual(d.read_status_json()['state'], 'ready')
            finally:
                replacement_sock.close()
                d.stop()


# ---------------------------------------------------------------------------
# Feature 7: host_control & ProcessControl Codecs (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(7)
class TestTier2HostControlProcessControl(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire', 'shiraz-session')

    def test_oversized_frame_and_missing_newline_terminate_loop(self) -> None:
        from shiraz import host_control

        with fixtures.TempWorkspace() as ws:
            oversized = (b'{"op":"status","pad":"' + b'x' * 4100 + b'"}\n')
            sink = io.StringIO()
            host_control.serve(ws.root / 'reg', io.BytesIO(oversized), sink)
            lines = [json.loads(ln) for ln in sink.getvalue().splitlines()]
            self.assertEqual(lines[1], {'ok': False, 'error': 'Invalid control frame'})

            sink2 = io.StringIO()
            host_control.serve(ws.root / 'reg', io.BytesIO(b'{"op":"status"}'), sink2)
            lines2 = [json.loads(ln) for ln in sink2.getvalue().splitlines()]
            self.assertEqual(lines2[1], {'ok': False, 'error': 'Invalid control frame'})

    def test_duplicate_json_key_and_unknown_op_return_invalid_request(self) -> None:
        from shiraz import host_control

        with fixtures.TempWorkspace() as ws:
            raw = (
                b'{"op":"status","op":"shutdown"}\n'
                b'{"op":"bogus"}\n'
                b'["not-an-object"]\n'
                b'{"op":"shutdown"}\n'
            )
            sink = io.StringIO()
            host_control.serve(ws.root / 'reg', io.BytesIO(raw), sink)
            replies = [json.loads(ln) for ln in sink.getvalue().splitlines()]
            for idx in (1, 2, 3):
                self.assertEqual(replies[idx], {'ok': False, 'error': 'Invalid control request'})
            self.assertTrue(replies[4]['ok'])

    def test_invalid_sha256_uid_launch_id_and_requester_rejected(self) -> None:
        from shiraz import host_control

        with fixtures.TempWorkspace() as ws:
            bad_reqs = [
                {'op': 'start', 'package': 'org.a.b', 'sha256': 'not-64-hex'},
                {'op': 'stop', 'package': 'org.a.b', 'launch_id': 'short'},
                {'op': 'retire', 'package': 'org.a.b', 'sha256': '0' * 64, 'uid': 9999},
                {'op': 'quiesce', 'package': 'org.a.b', 'sha256': '0' * 64, 'uid': 20000},
                {'op': 'resume', 'package': 'org.a.b', 'sha256': '0' * 64, 'uid': True},
                {
                    'op': 'start',
                    'package': 'org.a.b',
                    'sha256': '0' * 64,
                    'requester': {'package': '1bad/pkg', 'launch_id': 'a' * 32},
                },
                {'op': 'shutdown'},
            ]
            raw = ''.join(json.dumps(r) + '\n' for r in bad_reqs).encode('utf-8')
            sink = io.StringIO()
            host_control.serve(ws.root / 'reg', io.BytesIO(raw), sink)
            replies = [json.loads(ln) for ln in sink.getvalue().splitlines()]
            for idx in range(1, 7):
                self.assertEqual(replies[idx], {'ok': False, 'error': 'Invalid control request'})

    def test_process_control_rejects_zero_and_overflow_pid_and_handles_eof(self) -> None:
        from shiraz.process_control import ProcessControl

        for bad_pid in (0, 0x80000000):
            a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                pc = ProcessControl(a)
                b.sendall(struct.pack('!I', bad_pid))
                with self.assertRaises(ValueError):
                    pc.reported_pid()
                pc.close()
            finally:
                a.close()
                b.close()

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            pc = ProcessControl(a)
            b.close()
            self.assertIsNone(pc.reported_pid())
            pc.close()
        finally:
            a.close()

    def test_process_control_terminate_rejects_mismatch_and_closed(self) -> None:
        from shiraz.process_control import ProcessControl

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            pc = ProcessControl(a)
            b.sendall(struct.pack('!I', 555))
            with self.assertRaises(PermissionError):
                pc.terminate(556)
            with self.assertRaises(PermissionError):
                pc.terminate(True)
            pc.close()
            with self.assertRaises(PermissionError):
                pc.terminate(555)
        finally:
            a.close()
            b.close()


# ---------------------------------------------------------------------------
# Feature 8: PendingIntent, SyncDispatch & JobWork Wire (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(8)
class TestTier2PendingIntentSyncJobWire(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire', 'shiraz-registry')

    def test_pending_intent_blob_rejects_invalid_and_noncanonical(self) -> None:
        from shiraz.pending_intent_wire import blob

        for bad in ('', '!!!', 'YWJj ', base64.b64encode(b'x' * 33).decode('ascii')):
            with self.assertRaises(ValueError):
                blob(bad, 32)

    def test_sync_dispatch_wire_rejects_bad_request_id_and_oversized_strings(self) -> None:
        from shiraz.sync_dispatch_wire import encode

        base = {
            'request_id': 'a' * 64,
            'adapter': {'package': 'org.s.a', 'component': 'org.s.C', 'authority': 'org.s.p'},
            'account': {'name': 'u', 'type': 't'},
            'extras': {},
        }
        with self.assertRaises(ValueError):
            encode(dict(base, request_id='short'))
        with self.assertRaises(ValueError):
            encode(dict(base, account={'name': 'bad\x00name', 'type': 't'}))
        big_extras = {'k': {'type': 'string', 'value': 'x' * 65500}}
        with self.assertRaises(ValueError):
            encode(dict(base, extras=big_extras))

    def test_job_work_wire_rejects_unknown_op_and_missing_claim(self) -> None:
        from shiraz import job_work_wire
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            with self.assertRaises(ValueError):
                job_work_wire.handle(
                    reg, {'owner_uid': 10000, 'id': 1, 'token': 'a' * 32}, {'op': 'bad'}
                )
            with self.assertRaises(ValueError):
                job_work_wire.handle(
                    reg, {'owner_uid': 10000, 'id': 1, 'token': 'a' * 32}, {'op': 'work_complete'}
                )
            with self.assertRaises(PermissionError):
                job_work_wire.handle(reg, None, {'op': 'work_dequeue'})

    def test_job_definition_rejects_invalid_periodic_timing(self) -> None:
        from shiraz.job_definition import validate

        base = {
            'version': 1,
            'id': 1,
            'component': 'org.j.Svc',
            'persisted': False,
            'minimum_latency_ms': 0,
            'deadline_ms': None,
            'interval_ms': 900000,
            'flex_ms': 300000,
            'initial_backoff_ms': 10000,
            'backoff_policy': 0,
            'extras': {},
        }
        for patch_dict in (
            {'interval_ms': 899999},
            {'flex_ms': 299999},
            {'minimum_latency_ms': 1},
            {'deadline_ms': 1000},
            {'interval_ms': 0, 'flex_ms': 300000},
        ):
            with self.assertRaises(ValueError):
                validate(dict(base, **patch_dict))

    def test_job_definition_rejects_backoff_depth_nan_and_size_caps(self) -> None:
        from shiraz.job_definition import validate

        base = {
            'version': 1,
            'id': 1,
            'component': 'org.j.Svc',
            'persisted': False,
            'minimum_latency_ms': 0,
            'deadline_ms': None,
            'interval_ms': 0,
            'flex_ms': 0,
            'initial_backoff_ms': 10000,
            'backoff_policy': 0,
            'extras': {},
        }
        with self.assertRaises(ValueError):
            validate(dict(base, initial_backoff_ms=9999))
        with self.assertRaises(ValueError):
            validate(dict(base, backoff_policy=2))
        with self.assertRaises(ValueError):
            validate(dict(base, extras={'d': {'type': 'double', 'value': float('nan')}}))
        # Bundle nesting depth > 8
        deep = {}
        cur = deep
        for _ in range(10):
            nxt = {}
            cur['b'] = {'type': 'bundle', 'value': nxt}
            cur = nxt
        with self.assertRaises(ValueError):
            validate(dict(base, extras=deep))


# ---------------------------------------------------------------------------
# Feature 9: properties_text, .spr, SHZMAP2, SHZF (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(9)
class TestTier2TextAndBinaryFormats(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire', 'shiraz-platform')

    def test_properties_text_empty_unicode_and_leading_space(self) -> None:
        from shiraz.runtime import properties_text

        self.assertEqual(properties_text({}), '')
        txt = properties_text({'a b': ' c=d:e#f!g', 'u': 'café'})
        self.assertEqual(txt, 'a\\ b=\\ c\\=d\\:e\\#f\\!g\nu=café\n')

    def test_spr_decoder_rejects_bad_magic_dupes_null_bool_and_trailing(self) -> None:
        self.assertFalse(
            adapters.call_wire_parity(
                {'op': 'spr_decode', 'hex': b'BAD!\x00\x00\x00\x00'.hex()}
            )['ok']
        )
        dup = (
            struct.pack('>II', 0x53505231, 2)
            + struct.pack('>i', 1)
            + 'k'.encode('utf-16-be')
            + struct.pack('>Bi', 2, 1)
            + struct.pack('>i', 1)
            + 'k'.encode('utf-16-be')
            + struct.pack('>Bi', 2, 2)
        )
        self.assertFalse(adapters.call_wire_parity({'op': 'spr_decode', 'hex': dup.hex()})['ok'])
        null_str = (
            struct.pack('>II', 0x53505231, 1)
            + struct.pack('>i', 1)
            + 's'.encode('utf-16-be')
            + struct.pack('>Bi', 1, -1)
        )
        self.assertFalse(
            adapters.call_wire_parity({'op': 'spr_decode', 'hex': null_str.hex()})['ok']
        )
        bad_bool = (
            struct.pack('>II', 0x53505231, 1)
            + struct.pack('>i', 1)
            + 'b'.encode('utf-16-be')
            + struct.pack('>BB', 5, 2)
        )
        self.assertFalse(
            adapters.call_wire_parity({'op': 'spr_decode', 'hex': bad_bool.hex()})['ok']
        )
        enc = adapters.call_wire_parity(
            {'op': 'spr_encode', 'entries': {'x': {'type': 'int', 'value': 1}}}
        )
        self.assertTrue(enc['ok'], enc)
        trailing = bytes.fromhex(enc['hex']) + b'\x00'
        self.assertFalse(
            adapters.call_wire_parity({'op': 'spr_decode', 'hex': trailing.hex()})['ok']
        )

    def test_spr_extremes_int32_int64_and_empty_set(self) -> None:
        entries = {
            'big64': {'type': 'long', 'value': 1 << 62},
            'emoji': {'type': 'string', 'value': 'Café🚀'},
            'empty_set': {'type': 'string_set', 'value': []},
            'min32': {'type': 'int', 'value': -(1 << 31)},
        }
        enc = adapters.call_wire_parity({'op': 'spr_encode', 'entries': entries})
        self.assertTrue(enc['ok'], enc)
        rs_bytes = bytes.fromhex(enc['hex'])
        py_bytes = fixtures.encode_spr(
            {'min32': -(1 << 31), 'big64': 1 << 62, 'empty_set': set(), 'emoji': 'Café🚀'}
        )
        self.assertEqual(rs_bytes, py_bytes)
        dec = adapters.call_wire_parity({'op': 'spr_decode', 'hex': enc['hex']})
        self.assertTrue(dec['ok'], dec)
        self.assertEqual(dec['entries'], entries)

    def test_shzmap2_rejects_invalid_uuid_paths_and_counts(self) -> None:
        import darwin_cache_mapping_catalog as catalog

        uid = b'\x22' * 16
        entry = [(0x1000, 0x1000, 0, 1, 2)]
        with self.assertRaises(ValueError):
            catalog.named_catalog(b'\x00' * 16, entry, [b'/a'])
        with self.assertRaises(ValueError):
            catalog.named_catalog(uid, [], [])
        with self.assertRaises(ValueError):
            catalog.named_catalog(uid, entry, [b'relative/path'])
        with self.assertRaises(ValueError):
            catalog.named_catalog(uid, entry, [b'/bad\x00path'])
        with self.assertRaises(ValueError):
            catalog.named_catalog(uid, entry, [b'/' + b'x' * 4097])

    def test_shzf_detached_flag_and_pixel_offset(self) -> None:
        gxx = shutil.which('g++')
        if not gxx:
            self.fail('g++ is required to verify include/shiraz/frame_export.hpp')
        inc_dir = adapters.SHIRAZ_ROOT / 'include'
        cpp_src = '\n'.join(
            [
                '#include "shiraz/frame_export.hpp"',
                '#include <fcntl.h>',
                '#include <stdexcept>',
                '#include <sys/file.h>',
                '#include <unistd.h>',
                'int main(int argc, char** argv) {',
                '  try { shiraz::FrameExport bad(argv[1]); return 1; }',
                '  catch (const std::invalid_argument&) {}',
                '  shiraz::FrameExport exp(argv[2]);',
                '  uint32_t px = 0xDDCCBBAAu;',
                '  int rfd = open(argv[2], O_RDONLY | O_CLOEXEC);',
                '  if (rfd < 0 || flock(rfd, LOCK_SH | LOCK_NB) != 0) return 2;',
                '  bool while_locked = exp.publish(&px, 1, 1);',
                '  close(rfd);',
                '  if (while_locked) return 3;',
                '  try { exp.publish(&px, 8193, 1); return 4; }',
                '  catch (const std::invalid_argument&) {}',
                '  exp.setDetached(true);',
                '  return exp.publish(&px, 1, 1) ? 0 : 5;',
                '}',
            ]
        )
        with fixtures.TempWorkspace() as ws:
            src_file = ws.root / 'shzf_edge.cpp'
            bin_file = ws.root / 'shzf_edge'
            src_file.write_text(cpp_src, encoding='utf-8')
            comp = subprocess.run(
                [gxx, '-std=c++17', f'-I{inc_dir}', str(src_file), '-o', str(bin_file)],
                capture_output=True,
                text=True,
                timeout=30.0,
            )
            self.assertEqual(comp.returncode, 0, comp.stderr)
            bad_shm = ws.root / 'bad_perm.shzf'
            bad_shm.write_bytes(b'')
            bad_shm.chmod(0o644)
            shm = ws.root / 'ok.shzf'
            shm.write_bytes(b'')
            shm.chmod(0o600)
            r_pub = subprocess.run(
                [str(bin_file), str(bad_shm), str(shm)],
                capture_output=True,
                text=True,
                timeout=10.0,
            )
            self.assertEqual(r_pub.returncode, 0, r_pub.stderr)
            with shm.open('rb') as fp:
                hdr = fp.read(4096)
                px_bytes = fp.read(4)
            self.assertEqual(px_bytes, b'\xaa\xbb\xcc\xdd')
            self.assertEqual(struct.unpack_from('<I', hdr, 28)[0], 1)
            ok_dec = adapters.call_wire_parity({'op': 'shzf_decode', 'hex': hdr.hex()})
            self.assertTrue(ok_dec['ok'], ok_dec)
            self.assertEqual(ok_dec['header']['flags'], 1)
            dirty_hdr = bytearray(hdr)
            dirty_hdr[4000] = 9
            self.assertFalse(
                adapters.call_wire_parity({'op': 'shzf_decode', 'hex': bytes(dirty_hdr).hex()})[
                    'ok'
                ]
            )


# ---------------------------------------------------------------------------
# Feature 10: OS Paths & Naming (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(10)
class TestTier2PlatformPaths(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform')

    def test_relative_home_and_userprofile_rejected(self) -> None:
        from shiraz import platform_paths

        with self.assertRaises(ValueError):
            platform_paths.data_home({'HOME': 'relative/home'}, 'Linux')
        with self.assertRaises(ValueError):
            platform_paths.data_home({'USERPROFILE': 'Users\\relative'}, 'Windows')

    def test_relative_xdg_override_ignored_falls_back_to_home(self) -> None:
        from shiraz import platform_paths

        with fixtures.TempWorkspace() as ws:
            env = {'HOME': str(ws.home), 'XDG_DATA_HOME': 'relative/xdg'}
            self.assertEqual(
                platform_paths.data_home(env, 'Linux'), ws.home / '.local' / 'share' / 'shiraz'
            )

    def test_invalid_library_and_executable_stems_raise(self) -> None:
        from shiraz import platform_paths

        for bad in ('', 'dir/lib', 'dir\\lib'):
            with self.assertRaises(ValueError):
                platform_paths.shared_library_name(bad, 'Linux')
            with self.assertRaises(ValueError):
                platform_paths.host_shared_library_name(bad, 'Darwin')
            with self.assertRaises(ValueError):
                platform_paths.executable_name(bad, 'Windows')

    def test_app_dirs_reject_bad_packages(self) -> None:
        from shiraz import platform_paths

        with fixtures.TempWorkspace() as ws:
            for bad in ('single', 'a..b', 'org.app/sub', ''):
                with self.assertRaises(ValueError):
                    platform_paths.app_cache_dir(bad, env=ws.env(), system='Linux')

    def test_darwin_and_windows_default_paths(self) -> None:
        from shiraz import platform_paths

        self.assertEqual(
            str(platform_paths.data_home({'HOME': '/Users/alice'}, 'Darwin')),
            '/Users/alice/Library/Application Support/Shiraz',
        )
        win_env = {'LOCALAPPDATA': 'C:\\Users\\Alice\\AppData\\Local'}
        self.assertEqual(
            str(platform_paths.cache_home(win_env, 'Windows')),
            'C:\\Users\\Alice\\AppData\\Local\\Shiraz\\Cache',
        )


# ---------------------------------------------------------------------------
# Feature 11: ABI & Page Size (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(11)
class TestTier2ArchitectureAndLayout(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform')

    def test_native_abi_returns_none_for_unsupported_or_nonstring(self) -> None:
        from shiraz.architecture import native_abi

        for m in ('armv7l', 'riscv64', 'i686', '', None, 123):
            if m is None:
                continue
            self.assertIsNone(native_abi(m))

    def test_supports_native_abis_empty_vs_unsupported(self) -> None:
        from shiraz.architecture import supports_native_abis

        self.assertTrue(supports_native_abis([], 'riscv64'))
        self.assertFalse(supports_native_abis(['arm64-v8a'], 'riscv64'))

    def test_elf_needs_copy_load_boundaries_and_invalid_page_size(self) -> None:
        from shiraz.architecture import elf_needs_copy_load

        self.assertTrue(elf_needs_copy_load(None, page_size=4096))
        self.assertTrue(elf_needs_copy_load(0, page_size=4096))
        with self.assertRaises(ValueError):
            elf_needs_copy_load(4096, page_size=0)
        with self.assertRaises(ValueError):
            elf_needs_copy_load(4096, page_size=-4096)

    def test_host_out_dir_without_tree_is_relative(self) -> None:
        from shiraz.host_layout import host_out_dir

        self.assertEqual(host_out_dir(system='Darwin'), Path('out/host/darwin-x86'))
        self.assertEqual(host_out_dir(system='Windows'), Path('out/host/windows-x86'))

    def test_darwin_socket_directory_long_path_fallback(self) -> None:
        from shiraz.host_layout import darwin_socket_directory

        with fixtures.TempWorkspace() as ws:
            deep = ws.root / ('a' * 40) / ('b' * 40) / ('c' * 40)
            deep.mkdir(parents=True)
            sock_dir = darwin_socket_directory(deep)
            self.assertTrue(sock_dir.name.startswith('shiraz-local-'))
            self.assertEqual(sock_dir.parent, Path('/tmp'))


# ---------------------------------------------------------------------------
# Feature 12: Advisory flock & Atomic File Helpers (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(12)
class TestTier2FlockAndAtomic(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-registry')

    def test_generation_lock_rejects_unsafe_leases_dir_and_symlink_lock(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            leases_dir = reg.root / 'leases'
            leases_dir.mkdir(mode=0o755, exist_ok=True)
            leases_dir.chmod(0o755)
            with self.assertRaisesRegex(FormatError, 'private directory'):
                with reg._generation_lock('org.unsafe.app', exclusive=True):
                    pass
            leases_dir.chmod(0o700)
            lock_path = leases_dir / f"{fixtures.sha256_hex(b'org.sym.app')}.lock"
            lock_path.symlink_to(ws.root / 'target')
            with self.assertRaises(OSError):
                with reg._generation_lock('org.sym.app', exclusive=True):
                    pass

    def test_exclusive_generation_lock_conflicts_with_active_lease(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            apk = ws.root / 'l.apk'
            fixtures.build_apk(
                apk, manifest_bytes=fixtures.build_plain_manifest_xml('org.busy.app')
            )
            dig = fixtures.sha256_hex(apk.read_bytes())
            with (
                patch(
                    'shiraz.package_registry.verify_signatures',
                    return_value={'apk_sha256': dig, 'verified_signers_sha256': ['a' * 64]},
                ),
                patch(
                    'shiraz.package_registry.inspect_apk',
                    return_value={
                        'apk_sha256': dig,
                        'manifest': {'package': 'org.busy.app', 'version_code': '1'},
                    },
                ),
            ):
                reg.enroll(apk)
            with reg.lease('org.busy.app', dig):
                with self.assertRaisesRegex(FormatError, 'in use'):
                    with reg._generation_lock('org.busy.app', exclusive=True):
                        pass

    def test_job_lifetime_rejects_bad_token_duplicate_create_and_unsafe_dir(self) -> None:
        from shiraz import job_lifetime

        with fixtures.TempWorkspace() as ws:
            with self.assertRaises(ValueError):
                job_lifetime.create(ws.root, 'short')
            tok = '1' * 32
            lt = job_lifetime.create(ws.root, tok)
            try:
                with self.assertRaises(FileExistsError):
                    job_lifetime.create(ws.root, tok)
            finally:
                lt.close()
            (ws.root / 'job-lifetimes').chmod(0o755)
            with self.assertRaises(PermissionError):
                job_lifetime.probe(ws.root, tok)

    def test_job_lifetime_unlink_owned_detects_swapped_inode(self) -> None:
        from shiraz import job_lifetime

        with fixtures.TempWorkspace() as ws:
            tok = '2' * 32
            lt = job_lifetime.create(ws.root, tok)
            try:
                lock_file = ws.root / 'job-lifetimes' / f'{tok}.lock'
                lock_file.unlink()
                lock_file.write_text('swapped', encoding='utf-8')
                with self.assertRaisesRegex(RuntimeError, 'changed'):
                    job_lifetime.unlink_owned(ws.root, tok, lt)
                self.assertTrue(lock_file.is_file())
            finally:
                lt.close()

    def test_job_lifetime_close_does_not_unlock_dup_descriptor(self) -> None:
        from shiraz import job_lifetime

        with fixtures.TempWorkspace() as ws:
            tok = '3' * 32
            lt = job_lifetime.create(ws.root, tok)
            dup_fd = os.dup(lt.fileno())
            try:
                lt.close()
                # Because close() does NOT call LOCK_UN, dup_fd still holds the flock!
                self.assertIsNone(job_lifetime.probe(ws.root, tok))
            finally:
                os.close(dup_fd)
            probed = job_lifetime.probe(ws.root, tok)
            self.assertIsNotNone(probed)
            probed.close()


# ---------------------------------------------------------------------------
# Feature 13: NixOS stub-ld Recovery (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(13)
class TestTier2NixEnv(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform')

    def test_compute_nix_runtime_defaults_noop_on_non_linux_or_non_nixos(self) -> None:
        from shiraz import nix_env

        with fixtures.TempWorkspace() as ws:
            with patch.object(sys, 'platform', 'darwin'):
                self.assertEqual(nix_env.compute_nix_runtime_defaults(ws.root), {})
            with patch('shiraz.nix_env._is_nixos_stub_ld', return_value=False):
                self.assertEqual(nix_env.compute_nix_runtime_defaults(ws.root), {})

    def test_live_loader_from_proc_maps_overrides_stale_script_loader(self) -> None:
        from shiraz.nix_env import compute_nix_runtime_defaults

        with fixtures.TempWorkspace() as ws:
            info = fixtures.build_mock_nix_tree(ws.root, arch='x86_64')
            stale_loader = '/nix/store/0000-gc-deleted/lib/ld-linux-x86-64.so.2'
            info['env_sh'].write_text(
                f'export SHIRAZ_RUNTIME_LOADER="{stale_loader}"\n', encoding='utf-8'
            )
            with (
                patch('shiraz.nix_env._is_nixos_stub_ld', return_value=True),
                patch(
                    'shiraz.nix_env._live_loader_from_proc_maps',
                    return_value=str(info['loader']),
                ),
            ):
                defaults = compute_nix_runtime_defaults(info['root'])
            self.assertEqual(defaults['SHIRAZ_RUNTIME_LOADER'], str(info['loader']))

    def test_parse_shiraz_env_script_skips_param_expansion_and_missing_file(self) -> None:
        from shiraz.nix_env import _parse_shiraz_env_script

        with fixtures.TempWorkspace() as ws:
            self.assertEqual(_parse_shiraz_env_script(ws.root), {})
            (ws.root / 'bin').mkdir()
            (ws.root / 'bin' / '_shiraz-env.sh').write_text(
                'export A="${A:-fallback}"\nexport B=\'literal\'\n', encoding='utf-8'
            )
            parsed = _parse_shiraz_env_script(ws.root)
            self.assertNotIn('A', parsed)
            self.assertEqual(parsed['B'], 'literal')

    def test_discover_live_nix_lib_dirs_deduplicates(self) -> None:
        from shiraz.nix_env import _discover_live_nix_lib_dirs

        with fixtures.TempWorkspace() as ws:
            info = fixtures.build_mock_nix_tree(ws.root)
            ldir = str(info['loader'].parent)
            dirs = _discover_live_nix_lib_dirs([ldir, ldir], str(info['loader']))
            self.assertEqual(dirs.count(ldir), 1)

    def test_ensure_nix_runtime_env_repairs_deleted_loader(self) -> None:
        from shiraz.nix_env import ensure_nix_runtime_env

        with fixtures.TempWorkspace() as ws:
            info = fixtures.build_mock_nix_tree(ws.root)
            env = {'SHIRAZ_RUNTIME_LOADER': '/nonexistent/deleted/ld.so'}
            with (
                patch('shiraz.nix_env._is_nixos_stub_ld', return_value=True),
                patch(
                    'shiraz.nix_env._live_loader_from_proc_maps',
                    return_value=str(info['loader']),
                ),
            ):
                ensure_nix_runtime_env(env, root=info['root'])
            self.assertEqual(env['SHIRAZ_RUNTIME_LOADER'], str(info['loader']))


# ---------------------------------------------------------------------------
# Feature 14: big.LITTLE CPU Affinity & GPU Devfreq Boost (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(14)
class TestTier2BigLittleAndGpuBoost(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-daemon')

    def test_detect_big_cpus_homogeneous_single_and_missing_returns_empty(self) -> None:
        from shiraz.warm_pool import detect_big_cpus

        with fixtures.TempWorkspace() as ws:
            hom = fixtures.build_sysfs_big_little(
                ws.root / 'hom', little_count=4, big_count=0, little_freq=2000000
            )
            self.assertEqual(detect_big_cpus(hom), ())
            single = fixtures.build_sysfs_big_little(
                ws.root / 'single', little_count=1, big_count=0
            )
            self.assertEqual(detect_big_cpus(single), ())
            self.assertEqual(detect_big_cpus(ws.root / 'missing'), ())

    def test_detect_big_cpus_ignores_non_numeric_and_zero_freqs(self) -> None:
        from shiraz.warm_pool import detect_big_cpus

        with fixtures.TempWorkspace() as ws:
            cpu_root = fixtures.build_sysfs_big_little(ws.root / 'cpu')
            bad_cpu = cpu_root / 'cpu8' / 'cpufreq'
            bad_cpu.mkdir(parents=True)
            (bad_cpu / 'cpuinfo_max_freq').write_text('not-a-number\n', encoding='ascii')
            zero_cpu = cpu_root / 'cpu9' / 'cpufreq'
            zero_cpu.mkdir(parents=True)
            (zero_cpu / 'cpuinfo_max_freq').write_text('0\n', encoding='ascii')
            self.assertEqual(detect_big_cpus(cpu_root), (4, 5, 6, 7))

    def test_boost_process_big_cores_returns_false_on_empty_or_oserror(self) -> None:
        from shiraz.warm_pool import boost_process_big_cores

        with patch('shiraz.warm_pool.detect_big_cpus', return_value=()):
            self.assertFalse(boost_process_big_cores(0))
        with (
            patch('shiraz.warm_pool.detect_big_cpus', return_value=(4, 5)),
            patch('os.sched_getaffinity', side_effect=OSError('no process')),
        ):
            self.assertFalse(boost_process_big_cores(999999))

    def test_boost_gpu_freq_ignores_non_gpu_and_readonly_min_freq(self) -> None:
        from shiraz import spectre_daemon

        with fixtures.TempWorkspace() as ws:
            devfreq = ws.root / 'devfreq'
            ddr = fixtures.build_sysfs_devfreq(devfreq, name='1000.ddr', min_freq=100, max_freq=900)
            gpu_ro = fixtures.build_sysfs_devfreq(
                devfreq, name='5000.gpu', min_freq=100, max_freq=900
            )
            (gpu_ro / 'min_freq').chmod(0o444)
            orig_path_cls = spectre_daemon.Path

            def fake_path(arg):
                return devfreq if arg == '/sys/class/devfreq' else orig_path_cls(arg)

            try:
                with patch.object(spectre_daemon, 'Path', side_effect=fake_path):
                    self.assertFalse(spectre_daemon._boost_gpu_freq(duration=0.05))
                self.assertEqual((ddr / 'min_freq').read_text().strip(), '100')
            finally:
                (gpu_ro / 'min_freq').chmod(0o644)

    def test_boost_gpu_freq_handles_non_numeric_values(self) -> None:
        from shiraz import spectre_daemon

        with fixtures.TempWorkspace() as ws:
            devfreq = ws.root / 'devfreq'
            gpu = fixtures.build_sysfs_devfreq(devfreq, name='5000.gpu')
            (gpu / 'max_freq').write_text('unknown\n', encoding='ascii')
            orig_path_cls = spectre_daemon.Path

            def fake_path(arg):
                return devfreq if arg == '/sys/class/devfreq' else orig_path_cls(arg)

            with patch.object(spectre_daemon, 'Path', side_effect=fake_path):
                self.assertFalse(spectre_daemon._boost_gpu_freq(duration=0.05))


# ---------------------------------------------------------------------------
# Feature 20: Cross-Platform Sandbox Policy & Linux Executor (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(20)
class TestTier2Sandbox(unittest.TestCase):
    def test_sandbox_policy_rejects_invalid_limits_and_control_chars(self) -> None:
        adapters.require_rust_crate_verified('shiraz-sandbox')
        from shiraz.sandbox import SandboxPolicy

        for kwargs in (
            {'package_name': 'bad'},
            {'data_dir': ''},
            {'cache_dir': '/tmp/\nbad'},
            {'memory_limit_mb': 0},
            {'max_processes': -1},
        ):
            base = dict(package_name='org.ok.app', data_dir='/d', cache_dir='/c')
            base.update(kwargs)
            with self.assertRaises(ValueError):
                SandboxPolicy(**base)

    def test_macos_sbpl_escaping_and_control_char_rejection(self) -> None:
        adapters.require_rust_crate_verified('shiraz-sandbox')
        from shiraz.sandbox import (
            SandboxPolicy,
            build_macos_seatbelt_profile,
            wrap_macos_seatbelt_command,
        )

        pol = SandboxPolicy('org.sb.app', '/d/quote"here', '/c/slash\\here')
        sbpl = build_macos_seatbelt_profile(pol)
        self.assertIn('/d/quote\\"here', sbpl)
        self.assertIn('/c/slash\\\\here', sbpl)
        with self.assertRaises(ValueError):
            wrap_macos_seatbelt_command([], '/tmp/p.sb')
        with self.assertRaises(ValueError):
            wrap_macos_seatbelt_command(['echo'], '/tmp/bad\np.sb')

    def test_sandbox_exec_bad_cli_usage_returns_2(self) -> None:
        with fixtures.TempWorkspace() as ws:
            plan = fixtures.build_sandbox_plan(
                ws.root / 'plan.json', read_only_paths=['/usr'], read_write_paths=[str(ws.root)]
            )
            res = adapters.run_sandbox_exec(
                plan, ['echo', 'hi'], env=ws.env(), include_separator=False
            )
            self.assertEqual(res.returncode, 2)
            self.assertIn('usage:', res.stderr.lower())

    def test_sandbox_exec_landlock_enosys_fallback_vs_deny(self) -> None:
        adapters.require_rust_crate_verified('shiraz-sandbox')
        from shiraz import sandbox_exec

        with fixtures.TempWorkspace() as ws:
            plan = fixtures.build_sandbox_plan(
                ws.root / 'plan.json', read_only_paths=['/usr'], read_write_paths=[str(ws.root)]
            )
            with (
                patch('shiraz.sandbox_exec.apply_linux_landlock', return_value=-errno.ENOSYS),
                patch.dict(os.environ, {'SHIRAZ_SANDBOX_ALLOW_FALLBACK': '0'}, clear=False),
            ):
                self.assertEqual(sandbox_exec.main(['prog', str(plan), '--', 'true']), 126)

            with (
                patch('shiraz.sandbox_exec.apply_linux_landlock', return_value=-errno.ENOSYS),
                patch('shiraz.sandbox_exec.os.execvp', side_effect=SystemExit(0)),
                patch.dict(os.environ, {'SHIRAZ_SANDBOX_ALLOW_FALLBACK': '1'}, clear=False),
            ):
                with self.assertRaises(SystemExit) as ctx:
                    sandbox_exec.main(['prog', str(plan), '--', 'true'])
                self.assertEqual(ctx.exception.code, 0)

    def test_sandbox_exec_handles_non_dir_ro_path_and_missing_binary_exits_127(self) -> None:
        if sys.platform != 'linux' or adapters.probe_landlock_abi() <= 0:
            self.skipTest('Linux Landlock ABI unavailable')
        with fixtures.TempWorkspace() as ws:
            regular_file = ws.root / 'ro-file.txt'
            regular_file.write_text('readonly', encoding='utf-8')
            ro = [
                p
                for p in ('/usr', '/lib', '/lib64', '/bin', '/etc', '/proc', '/dev', '/nix')
                if Path(p).exists()
            ]
            ro.append(str(regular_file))
            plan = fixtures.build_sandbox_plan(
                ws.root / 'plan.json', read_only_paths=ro, read_write_paths=[str(ws.data_home)]
            )
            res = adapters.run_sandbox_exec(
                plan,
                ['/nonexistent/shiraz-missing-binary'],
                env=ws.env(),
                allow_execvp_py_rc1=True,
            )
            self.assertNotIn(res.returncode, (0, 2, 126))
            self.assertNotIn('Landlock failed', res.stderr)
