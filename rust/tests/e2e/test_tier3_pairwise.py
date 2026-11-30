# SPDX-License-Identifier: GPL-3.0-only
"""Tier 3 Pairwise Cross-Feature E2E Tests (>=30 feature-pair interactions)."""

from __future__ import annotations

import array
import json
import os
from pathlib import Path
import shutil
import socket
import stat
import struct
import subprocess
import sys
import threading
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


def _enroll_apk_with_mock_sig(reg, apk: Path, *, signer: str = 'a'):
    digest = fixtures.sha256_hex(apk.read_bytes())
    with patch(
        'shiraz.package_registry.verify_signatures',
        return_value={'apk_sha256': digest, 'verified_signers_sha256': [signer * 64]},
    ):
        return reg.enroll(apk), digest


def _enroll_manifest_dict(
    reg, ws_root: Path, pkg: str, *, version: int = 1, signer: str = 'a', **extra
):
    apk = ws_root / f'{pkg}-{version}.apk'
    fixtures.build_apk(
        apk, manifest_bytes=fixtures.build_plain_manifest_xml(pkg, version_code=version)
    )
    digest = fixtures.sha256_hex(apk.read_bytes())
    manifest = {
        'package': pkg,
        'version_code': str(version),
        'version_name': f'{version}.0',
        'launcher_activities': [{'name': '.Main'}],
        'application_label': f'App {pkg}',
        **extra,
    }
    with (
        patch(
            'shiraz.package_registry.verify_signatures',
            return_value={'apk_sha256': digest, 'verified_signers_sha256': [signer * 64]},
        ),
        patch(
            'shiraz.package_registry.inspect_apk',
            return_value={'apk_sha256': digest, 'manifest': manifest},
        ),
    ):
        return reg.enroll(apk), apk, digest


def _sandbox_ro_paths() -> list[str]:
    ro = [
        p
        for p in ('/usr', '/lib', '/lib64', '/bin', '/etc', '/proc', '/dev', '/nix')
        if Path(p).exists()
    ]
    for prefix in (sys.prefix, sys.exec_prefix, str(adapters.SHIRAZ_ROOT)):
        if prefix not in ro and Path(prefix).exists():
            ro.append(prefix)
    return ro


def _build_account_sync_apk(dest: Path, pkg: str = 'org.sync.pair') -> Path:
    manifest = (
        '<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
        f'package="{pkg}" android:versionCode="1" android:versionName="1.0">\n'
        '  <uses-sdk android:minSdkVersion="24"/>\n'
        f'  <application android:label="Sync Pair">\n'
        '    <activity android:name=".Main" android:exported="true">\n'
        '      <intent-filter><action android:name="android.intent.action.MAIN"/>\n'
        '      <category android:name="android.intent.category.LAUNCHER"/></intent-filter>\n'
        '    </activity>\n'
        '    <service android:name=".AuthSvc" android:exported="true">\n'
        '      <intent-filter>\n'
        '        <action android:name="android.accounts.AccountAuthenticator"/>\n'
        '      </intent-filter>\n'
        '      <meta-data android:name="android.accounts.AccountAuthenticator" '
        'android:resource="@xml/auth"/>\n'
        '    </service>\n'
        '    <service android:name=".SyncSvc" android:exported="true">\n'
        '      <intent-filter>\n'
        '        <action android:name="android.content.SyncAdapter"/>\n'
        '      </intent-filter>\n'
        '      <meta-data android:name="android.content.SyncAdapter" '
        'android:resource="@xml/sync"/>\n'
        '    </service>\n'
        '  </application>\n'
        '</manifest>\n'
    ).encode('utf-8')
    auth_xml = (
        '<account-authenticator xmlns:android="http://schemas.android.com/apk/res/android" '
        f'android:accountType="{pkg}.acct"/>\n'
    ).encode('utf-8')
    sync_xml = (
        '<sync-adapter xmlns:android="http://schemas.android.com/apk/res/android" '
        f'android:contentAuthority="{pkg}.prov" android:accountType="{pkg}.acct"/>\n'
    ).encode('utf-8')
    return fixtures.build_apk(
        dest,
        manifest_bytes=manifest,
        extra_files={'res/xml/auth.xml': auth_xml, 'res/xml/sync.xml': sync_xml},
    )


@tier(3)
class TestTier3PairwiseCoreAndHost(unittest.TestCase):
    @feature(2)
    def test_p01_domain_ids_settings_device_profile_to_launch_command(self) -> None:
        """F2 + F3 + F26: Domain IDs + normalize_settings + DeviceProfile -> launch_command."""
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform', 'shiraz-art')
        from shiraz.architecture import native_abi
        from shiraz.launch_settings import normalize_settings
        from shiraz.runtime import (
            activity_process_name,
            launch_command,
            normalize_process_name,
            selected_device_profile,
            validate_device_profile,
        )

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            tmpl = fixtures.build_device_profile(
                ws.root / 'config' / 'devices' / 'poco.properties',
                abi=native_abi() or 'x86_64',
            )
            with (
                patch('shiraz.runtime.ROOT', root),
                patch.dict(os.environ, ws.env(), clear=False),
            ):
                prof_path = selected_device_profile('org.pair.ids', tmpl)
            prof_vals = validate_device_profile(prof_path)
            settings = normalize_settings({'width': 400, 'height': 765, 'log_level': 'DEBUG'})
            proc = normalize_process_name('org.pair.ids', ':ui')
            self.assertEqual(proc, 'org.pair.ids:ui')
            act_proc = activity_process_name(
                {'package': 'org.pair.ids', 'activities': [{'name': '.Main', 'process': ':ui'}]},
                '.Main',
            )
            self.assertEqual(act_proc, proc)

            work = ws.root / 'work'
            data = ws.data_home / 'org.pair.ids'
            app_lib = work / 'lib'
            meta = work / 'app.properties'
            for d in (work, data, app_lib):
                d.mkdir(parents=True, exist_ok=True)
            meta.write_text('package=org.pair.ids\n', encoding='utf-8')
            argv, env = launch_command(
                'Linux',
                root=root,
                host=host,
                environ=ws.env(),
                vm=host / 'bin' / 'dalvikvm64',
                classpath=str(root / 'build' / 'shiraz-framework.jar'),
                framework_resources=root / 'build' / 'framework-res' / 'framework-res.apk',
                work=work,
                data=data,
                app_lib=app_lib,
                metadata=meta,
                package='org.pair.ids',
                app='android.app.Application',
                activity='org.pair.ids.Main',
                width=settings['width'],
                height=settings['height'],
                frames=None,
                snapshot=None,
                log_level=settings['log_level'],
                execution_options=['-Xint'],
                device_profile=prof_path,
                profile_values=prof_vals,
                digitalis=None,
                version='0.363.2',
            )
            self.assertIn('400', argv)
            self.assertIn('765', argv)
            self.assertIn('-Dlog.tag=DEBUG', argv)
            self.assertIn(f'-Dshiraz.deviceProfile={prof_path}', argv)

    @feature(3)
    def test_p02_settings_sandbox_policy_and_cli_network_flag_guard(self) -> None:
        """F3 + F20 + F29: normalize_settings + SandboxPolicy + CLI run flag guard."""
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-sandbox')
        from shiraz.apk import FormatError
        from shiraz.launch_settings import normalize_settings
        from shiraz.sandbox import SandboxPolicy, build_linux_landlock_policy

        with self.assertRaises(FormatError):
            normalize_settings({'sandbox': False, 'allow_network': False})
        norm = normalize_settings({'sandbox': True, 'allow_network': False})
        pol = SandboxPolicy(
            'org.sb.pair',
            '/data/org.sb.pair',
            '/cache/org.sb.pair',
            allow_network=norm['allow_network'],
        )
        plan = build_linux_landlock_policy(pol)
        self.assertTrue(plan['seccomp_deny_network'])
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'net.apk')
            res = adapters.run_cli(
                ['run', str(apk), '--no-sandbox', '--no-network'], env=ws.env()
            )
            self.assertEqual(res.returncode, 1)
            self.assertIn('shiraz:', res.stderr)

    @feature(4)
    def test_p03_1zhs_scm_rights_duplicate_key_closure_and_broker_lease(self) -> None:
        """F4 + F24 + F2: 1ZHS SCM_RIGHTS + duplicate key FD closure + ServiceBroker lease."""
        adapters.require_rust_crate_verified(
            'shiraz-wire', 'shiraz-broker', 'shiraz-registry', 'shiraz-types'
        )
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            act = {'name': 'org.wire.Main', 'exported': 'true'}
            rec, _, dig = _enroll_manifest_dict(reg, ws.root, 'org.wire.app', activities=[act])
            created_socks = []

            def launcher(_identity, _activity):
                s1, s2 = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
                created_socks.append(s2)
                return s1

            try:
                with ServiceBroker(reg, activity_launcher=launcher) as broker:
                    with broker.open_session('org.wire.app', dig) as sock:
                        write_packet(
                            sock,
                            {
                                'op': 'open_activity',
                                'package': 'org.wire.app',
                                'component': 'org.wire.Main',
                                'expected_uid': rec['uid'],
                                'expected_sha256': dig,
                            },
                        )
                        resp, fds = read_packet(sock, idle_timeout=2.0)
                        self.assertTrue(resp['ok'], resp)
                        self.assertEqual(len(fds), 1)
                        os.close(fds[0])
                        write_packet(sock, {'op': 'release_activity', 'lease': resp['lease']})
                        self.assertTrue(read_packet(sock, idle_timeout=2.0)[0]['ok'])
            finally:
                for cs in created_socks:
                    cs.close()

            a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            rfd, wfd = os.pipe()
            try:
                bad_json = b'{"ok":true,"ok":false}'
                hdr = struct.pack('<III', 0x315A4853, len(bad_json), 1)
                b.sendmsg(
                    [hdr + bad_json],
                    [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array('i', [rfd]))],
                )
                os.close(rfd)
                rfd = -1
                with self.assertRaises(ValueError):
                    read_packet(a, idle_timeout=2.0)
            finally:
                if rfd >= 0:
                    os.close(rfd)
                os.close(wfd)
                a.close()
                b.close()

    @feature(5)
    def test_p04_warm_pool_payload_preserves_properties_text_escaping(self) -> None:
        """F5 + F9 + F26: WarmPool BE payload + properties_text Java escaping."""
        adapters.require_rust_crate_verified('shiraz-wire', 'shiraz-art')
        from shiraz.runtime import properties_text
        from shiraz.warm_pool import encode_handoff_payload

        props = {
            'app.label': 'Alpha = Beta: #1!',
            'ctrl': 'line1\nline2\x1b',
            'omit': None,
        }
        prop_blob = properties_text(props)
        self.assertNotIn('omit=', prop_blob)
        self.assertIn('Alpha\\ \\=\\ Beta\\:\\ \\#1\\!', prop_blob)
        self.assertIn('\\u001b', prop_blob)

        payload = encode_handoff_payload(
            data_dir='/data/org.wp',
            app_lib_dir='/lib/org.wp',
            cp_apk='/apks/org.wp.apk',
            env_pairs=[('SHIRAZ_PROPS', prop_blob)],
            prop_pairs=[('shiraz.meta', prop_blob)],
            activity_args=['org.wp.Main', '400', '765'],
        )
        decoded = adapters.call_wire_parity({'op': 'warm_pool_decode', 'hex': payload.hex()})
        self.assertTrue(decoded['ok'], decoded)
        self.assertEqual(decoded['env_pairs'], [['SHIRAZ_PROPS', prop_blob]])
        self.assertEqual(decoded['prop_pairs'], [['shiraz.meta', prop_blob]])
        self.assertEqual(decoded['activity_args'], ['org.wp.Main', '400', '765'])

    @feature(6)
    def test_p05_daemon_control_sock_status_and_platform_paths_isolation(self) -> None:
        """F6 + F28 + F10: Daemon control.sock/status.json + XDG_RUNTIME_DIR isolation."""
        adapters.require_rust_crate_verified('shiraz-platform')
        from shiraz.spectre_daemon import control_socket_path, status_json_path, xdg_runtime_dir

        with fixtures.TempWorkspace() as ws1, fixtures.TempWorkspace() as ws2:
            e1, e2 = ws1.env(), ws2.env()
            self.assertEqual(xdg_runtime_dir(e1), ws1.runtime_dir)
            self.assertEqual(control_socket_path(e1), ws1.runtime_dir / 'shiraz' / 'control.sock')
            self.assertEqual(status_json_path(e2), ws2.runtime_dir / 'shiraz' / 'status.json')
            with (
                adapters.start_daemon(env=e1, registry_dir=ws1.root / 'reg') as d1,
                adapters.start_daemon(env=e2, registry_dir=ws2.root / 'reg') as d2,
            ):
                self.assertEqual(stat.S_IMODE(d1.sock_path.stat().st_mode), 0o600)
                self.assertEqual(stat.S_IMODE(d2.sock_path.stat().st_mode), 0o600)
                s1 = d1.read_status_json()
                s2 = d2.read_status_json()
                self.assertNotEqual(s1['pid'], s2['pid'])
                self.assertEqual(s1['state'], 'ready')
                self.assertEqual(s2['state'], 'ready')

    @feature(7)
    def test_p06_host_control_quiesce_resume_with_registry_flock_lease(self) -> None:
        """F7 + F27 + F12: host_control stdio protocol + HostSession + flock lease."""
        adapters.require_rust_crate_verified(
            'shiraz-wire', 'shiraz-session', 'shiraz-registry', 'shiraz-platform'
        )
        from shiraz.host_control import serve
        from shiraz.package_registry import PackageRegistry
        import io

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            rec, _, dig = _enroll_manifest_dict(reg, ws.root, 'org.hc.pair')
            # Acquire a shared lease, then release before retiring via host_control.
            with reg.lease('org.hc.pair', dig) as leased:
                self.assertEqual(leased['uid'], rec['uid'])
                cmds = '\n'.join(
                    [
                        json.dumps({'op': 'identity', 'package': 'org.hc.pair'}),
                        json.dumps(
                            {
                                'op': 'quiesce',
                                'package': 'org.hc.pair',
                                'sha256': dig,
                                'uid': rec['uid'],
                            }
                        ),
                        json.dumps(
                            {
                                'op': 'resume',
                                'package': 'org.hc.pair',
                                'sha256': dig,
                                'uid': rec['uid'],
                            }
                        ),
                        json.dumps({'op': 'shutdown'}),
                    ]
                )
                sink = io.StringIO()
                serve(reg_dir, io.BytesIO((cmds + '\n').encode('utf-8')), sink)
                lines = [json.loads(ln) for ln in sink.getvalue().splitlines() if ln.strip()]
                self.assertEqual(lines[0], {'ready': True, 'protocol': 1})
                self.assertEqual(lines[1]['identity']['uid'], rec['uid'])
                self.assertTrue(lines[2]['quiesced'])
                self.assertTrue(lines[3]['resumed'])
                self.assertTrue(lines[4]['ok'])

    @feature(8)
    def test_p07_pending_intent_wire_broker_account_and_sync_dispatch(self) -> None:
        """F8 + F25 + F24: PendingIntent canonical b64 + Broker + AccountStore + SyncDispatch."""
        adapters.require_rust_crate_verified('shiraz-wire', 'shiraz-registry', 'shiraz-broker')
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker
        from shiraz.sync_dispatch_wire import encode as encode_sync
        import base64

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            apk = _build_account_sync_apk(ws.root / 'acctsync.apk', pkg='org.pi.sync')
            rec, dig = _enroll_apk_with_mock_sig(reg, apk)
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.pi.sync', dig) as sock:
                    ident_b64 = base64.b64encode(b'act:main').decode('ascii')
                    pay_b64 = base64.b64encode(b'extra=1').decode('ascii')
                    write_packet(
                        sock,
                        {
                            'op': 'pending_intent_obtain',
                            'kind': 0,
                            'request_code': 7,
                            'identity': ident_b64,
                            'payload': pay_b64,
                            'flags': 1 << 26,
                        },
                    )
                    pi_resp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(pi_resp['ok'], pi_resp)
                    tok = pi_resp['pending_intent']['token']

                    write_packet(
                        sock,
                        {
                            'op': 'account_operation',
                            'request': {
                                'action': 'add',
                                'name': 'alice@example.org',
                                'type': 'org.pi.sync.acct',
                                'password': 'pw',
                                'extras': {'role': 'primary'},
                            },
                        },
                    )
                    acct_resp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(acct_resp['ok'], acct_resp)

                    write_packet(
                        sock,
                        {
                            'op': 'request_sync',
                            'request': {
                                'account': {
                                    'name': 'alice@example.org',
                                    'type': 'org.pi.sync.acct',
                                },
                                'authority': 'org.pi.sync.prov',
                                'extras': {'force': {'type': 'boolean', 'value': True}},
                            },
                        },
                    )
                    sync_resp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(sync_resp['ok'], sync_resp)
                    self.assertEqual(sync_resp['queued'], 1)

                    pending = reg.pending_sync_requests()
                    self.assertEqual(len(pending), 1)
                    wire_blob = encode_sync(pending[0])
                    self.assertTrue(wire_blob.startswith(b'\x00\x00\x00\x03'))

                    write_packet(sock, {'op': 'pending_intent_cancel', 'token': tok})
                    self.assertTrue(read_packet(sock, idle_timeout=2.0)[0]['ok'])

    @feature(9)
    def test_p08_shzmap2_spr_shzf_and_host_page_size_alignment(self) -> None:
        """F9 + F22 + F11: SHZMAP2 + .spr + SHZF aligned to host_page_size."""
        adapters.require_rust_crate_verified('shiraz-wire', 'shiraz-types', 'shiraz-aot')
        import darwin_cache_mapping_catalog as catalog
        from shiraz.architecture import host_page_size

        page = host_page_size('Linux', 'x86_64')
        self.assertEqual(page, 4096)
        shzmap2 = catalog.named_catalog(
            b'\x01' * 16,
            [(0x10000000, page, 0, 1, 99)],
            [b'/nix/store/demo/boot.art'],
        )
        self.assertTrue(shzmap2.startswith(b'SHZMAP2\x00'))
        self.assertTrue(
            adapters.call_wire_parity({'op': 'shzmap_decode', 'hex': shzmap2.hex()})['ok']
        )
        spr_entries = {
            'flag': {'type': 'boolean', 'value': True},
            'flt': {'type': 'float_bits', 'value': 0x3FC00000},
            'int32': {'type': 'int', 'value': -12},
            'int64': {'type': 'long', 'value': 1 << 40},
            'str': {'type': 'string', 'value': 'hello'},
            'tags': {'type': 'string_set', 'value': ['a', 'b']},
        }
        spr_enc = adapters.call_wire_parity({'op': 'spr_encode', 'entries': spr_entries})
        self.assertTrue(spr_enc['ok'], spr_enc)
        decoded_spr = fixtures.decode_spr(bytes.fromhex(spr_enc['hex']))
        self.assertEqual(decoded_spr['str'], 'hello')
        self.assertEqual(decoded_spr['tags'], {'a', 'b'})
        shzf = fixtures.encode_shzf(width=4, height=4, revision=9, pid=4242)
        self.assertEqual(len(shzf), page + 4 * 4 * 4)
        rs_shzf = adapters.call_wire_parity({'op': 'shzf_decode', 'hex': shzf[:page].hex()})
        self.assertTrue(rs_shzf['ok'], rs_shzf)
        self.assertEqual(rs_shzf['header']['revision'], 9)

    @feature(10)
    def test_p09_platform_paths_override_with_registry_and_desktop_install(self) -> None:
        """F10 + F21 + F23: SHIRAZ_HOST_XDG_* precedence + PackageRegistry + desktop install."""
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-registry', 'shiraz-desktop')
        from shiraz import platform_paths
        from shiraz.desktop_install import install_desktop_app
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            host_data = ws.root / 'host-override-data'
            env = ws.env({'SHIRAZ_HOST_XDG_DATA_HOME': str(host_data)})
            resolved = platform_paths.app_data_dir('org.paths.app', env=env, system='Linux')
            self.assertEqual(Path(resolved), host_data / 'shiraz' / 'org.paths.app')

            reg = PackageRegistry(ws.root / 'reg')
            rec, apk, _ = _enroll_manifest_dict(reg, ws.root, 'org.paths.app')
            self.assertEqual(rec['uid'], 10000)
            apps_dir = platform_paths.data_home(env=env, system='Linux') / 'applications'
            inst = install_desktop_app(
                apk, 'org.paths.app', 'Paths App', applications_dir=apps_dir, system='Linux'
            )
            self.assertTrue(inst.launcher_path.is_file())
            self.assertTrue(inst.launcher_path.is_relative_to(host_data))

    @feature(11)
    def test_p10_multi_abi_apk_elf_inspection_and_supports_native_abis(self) -> None:
        """F11 + F15 + F19: inspect_apk multi-ABI + inspect_elf + supports_native_abis."""
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-apk')
        from shiraz.apk import inspect_apk
        from shiraz.architecture import supports_native_abis
        from shiraz.elf import inspect_elf

        with fixtures.TempWorkspace() as ws:
            arm_elf = fixtures.build_elf(bits=64, machine=183, needed='libGLESv2.so')
            x86_elf = fixtures.build_elf(bits=64, machine=62, needed='libGLESv2.so')
            apk = fixtures.build_apk(
                ws.root / 'multiabi.apk',
                extra_files={
                    'lib/arm64-v8a/libgame.so': arm_elf,
                    'lib/x86_64/libgame.so': x86_elf,
                },
            )
            rep = inspect_apk(apk)
            self.assertEqual(rep['native_abis'], ['arm64-v8a', 'x86_64'])
            self.assertTrue(supports_native_abis(rep['native_abis'], 'aarch64'))
            self.assertTrue(supports_native_abis(rep['native_abis'], 'x86_64'))
            self.assertFalse(supports_native_abis(['armeabi-v7a'], 'aarch64'))
            self.assertEqual(inspect_elf(arm_elf)['machine'], 183)
            self.assertEqual(inspect_elf(x86_elf)['machine'], 62)

    @feature(12)
    def test_p11_registry_generation_lock_and_package_session_atomic_state(self) -> None:
        """F12 + F21 + F26: PackageRegistry lease/generation_lock + package_session."""
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-registry', 'shiraz-art')
        from shiraz.package_registry import PackageRegistry
        from shiraz.runtime import package_session

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            rec, _, dig = _enroll_manifest_dict(reg, ws.root, 'org.flock.pair')
            app_dir = ws.data_home / 'org.flock.pair'
            app_dir.mkdir(parents=True)
            with (
                reg.lease('org.flock.pair', dig) as leased,
                package_session(app_dir, dig, process='org.flock.pair'),
            ):
                self.assertEqual(leased['uid'], rec['uid'])
                gen_path = app_dir / '.running-generation'
                self.assertEqual(gen_path.read_text(encoding='utf-8').strip(), dig)
                lease_lock = reg.root / 'leases' / f"{fixtures.sha256_hex(b'org.flock.pair')}.lock"
                self.assertEqual(stat.S_IMODE(lease_lock.stat().st_mode), 0o600)

    @feature(13)
    def test_p12_nixos_stub_ld_recovery_aot_lock_and_warm_pool_3fd_handoff(self) -> None:
        """F13 + F22 + F5 + F26: NixOS stub-ld + .aot.lock + MemoryWarmer + WarmPool 3-FD."""
        adapters.require_rust_crate_verified(
            'shiraz-platform', 'shiraz-aot', 'shiraz-wire', 'shiraz-art'
        )
        from shiraz.aot_cache import ensure_app_aot
        from shiraz.nix_env import ensure_nix_runtime_env
        from shiraz.spectre_daemon import MemoryWarmer

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            info = fixtures.build_mock_nix_tree(root, arch='x86_64')
            with (
                patch('shiraz.nix_env._is_nixos_stub_ld', return_value=True),
                patch(
                    'shiraz.nix_env._live_loader_from_proc_maps',
                    return_value=str(info['loader']),
                ),
            ):
                nix_env = ensure_nix_runtime_env(ws.env(), root=root)
            self.assertEqual(nix_env['SHIRAZ_RUNTIME_LOADER'], str(info['loader']))

            cache = ws.cache_home / 'aot'
            (cache / 'stage').mkdir(parents=True, exist_ok=True)
            (cache / 'stage' / 'framework.fingerprint.json').write_text('{}', encoding='utf-8')
            apk = fixtures.build_apk(ws.root / 'nixwarm.apk')
            sha = fixtures.sha256_hex(apk.read_bytes())

            def fake_dex2oat(cmd, env=None, stdout=None, stderr=None, timeout=None):
                for arg in cmd:
                    if arg.startswith('--oat-file='):
                        Path(arg.split('=', 1)[1]).write_bytes(b'\x7fELF' + bytes(60))
                return type('R', (), {'returncode': 0})()

            with (
                patch('shiraz.aot_cache.ensure_boot_and_framework_aot'),
                patch('shiraz.aot_cache.subprocess.run', side_effect=fake_dex2oat),
            ):
                aot_res = ensure_app_aot(apk, sha, cache, root=root, host=host)
            self.assertTrue(aot_res['compiled'])
            self.assertTrue((cache / '.aot.lock').exists())

            warmer = MemoryWarmer()
            odex = Path(aot_res['odex'])
            count, total = warmer.warm([odex])
            self.assertEqual(count, 1)
            self.assertGreaterEqual(total, 64)
            warmer.release()

            # Simulate SOCK_SEQPACKET (fallback SOCK_STREAM) READY\n + 3-FD SCM_RIGHTS handoff.
            try:
                s_host, s_standby = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
            except OSError:
                s_host, s_standby = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            b_a, b_b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            r_out, w_out = os.pipe()
            r_err, w_err = os.pipe()
            try:
                s_standby.sendall(b'READY\n')
                self.assertEqual(s_host.recv(16), b'READY\n')
                payload = fixtures.encode_warm_pool(
                    data_dir=str(ws.data_home / 'app'),
                    app_lib_dir=str(ws.root / 'lib'),
                    cp_apk=str(apk),
                    env_pairs=[('SHIRAZ_RUNTIME_LOADER', nix_env['SHIRAZ_RUNTIME_LOADER'])],
                )
                s_host.sendmsg(
                    [payload],
                    [
                        (
                            socket.SOL_SOCKET,
                            socket.SCM_RIGHTS,
                            array.array('i', [b_b.fileno(), w_out, w_err]),
                        )
                    ],
                )
                msg, anc, _, _ = s_standby.recvmsg(4096, socket.CMSG_SPACE(3 * 4))
                got_fds: list[int] = []
                for lvl, typ, cdata in anc:
                    if lvl == socket.SOL_SOCKET and typ == socket.SCM_RIGHTS:
                        arr = array.array('i')
                        arr.frombytes(cdata[: len(cdata) - (len(cdata) % arr.itemsize)])
                        got_fds.extend(arr)
                self.assertEqual(len(got_fds), 3)
                decoded = fixtures.decode_warm_pool(msg)
                self.assertEqual(
                    decoded['env_pairs'],
                    [('SHIRAZ_RUNTIME_LOADER', nix_env['SHIRAZ_RUNTIME_LOADER'])],
                )
                os.write(got_fds[1], b'warm-ok')
                self.assertEqual(os.read(r_out, 16), b'warm-ok')
                for fd in got_fds:
                    os.close(fd)
            finally:
                for fd in (r_out, w_out, r_err, w_err):
                    os.close(fd)
                for sock in (s_host, s_standby, b_a, b_b):
                    sock.close()

    @feature(14)
    def test_p13_big_little_affinity_devfreq_generation_guard_and_daemon(self) -> None:
        """F14 + F28 + F26: big.LITTLE CPU affinity + devfreq GPU boost generation guard."""
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-daemon', 'shiraz-art')
        from shiraz import spectre_daemon
        from shiraz.warm_pool import boost_process_big_cores, detect_big_cpus

        if not hasattr(os, 'sched_getaffinity'):
            self.skipTest('sched_getaffinity unavailable')
        orig_cpus = os.sched_getaffinity(0)
        if len(orig_cpus) < 2:
            self.skipTest('Need >=2 CPUs')

        with fixtures.TempWorkspace() as ws:
            cpu_root = fixtures.build_sysfs_big_little(ws.root / 'cpu', little_count=4, big_count=4)
            self.assertEqual(detect_big_cpus(cpu_root), (4, 5, 6, 7))
            calls = []
            with (
                patch('shiraz.warm_pool.detect_big_cpus', return_value=(sorted(orig_cpus)[-1],)),
                patch('os.sched_setaffinity', side_effect=lambda p, c: calls.append(set(c))),
            ):
                self.assertTrue(boost_process_big_cores(0, duration=0.05))
                time.sleep(0.15)
            self.assertEqual(calls[-1], orig_cpus)

            devfreq = ws.root / 'devfreq'
            gpu_dir = fixtures.build_sysfs_devfreq(devfreq, min_freq=180000000, max_freq=710000000)
            orig_path = spectre_daemon.Path

            def fake_path(arg):
                return devfreq if arg == '/sys/class/devfreq' else orig_path(arg)

            with patch.object(spectre_daemon, 'Path', side_effect=fake_path):
                self.assertTrue(spectre_daemon._boost_gpu_freq(duration=0.08))
                time.sleep(0.03)
                self.assertTrue(spectre_daemon._boost_gpu_freq(duration=0.18))
                time.sleep(0.08)
                self.assertEqual((gpu_dir / 'min_freq').read_text().strip(), '710000000')
                time.sleep(0.2)
                self.assertEqual((gpu_dir / 'min_freq').read_text().strip(), '180000000')

    @feature(20)
    def test_p14_sandbox_exec_landlock_no_network_preserves_1zhs_broker_fd(self) -> None:
        """F20 + F4 + F24: shiraz-sandbox-exec Landlock + --no-network + 1ZHS ServiceBroker."""
        if sys.platform != 'linux' or adapters.probe_landlock_abi() <= 0:
            self.skipTest('Linux Landlock ABI unavailable')
        adapters.require_rust_crate_verified('shiraz-broker', 'shiraz-registry')
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            _, _, dig = _enroll_manifest_dict(reg, ws.root, 'org.sbbrk.app')
            allowed = ws.root / 'allowed'
            outside = ws.root / 'outside'
            allowed.mkdir()
            outside.mkdir()
            plan_path = fixtures.build_sandbox_plan(
                ws.root / 'plan.json',
                read_only_paths=_sandbox_ro_paths(),
                read_write_paths=[str(allowed)],
                seccomp_deny_network=True,
            )
            stdouts = {}
            for single_mode in adapters.modes_for_active_mode():
                with ServiceBroker(reg) as broker:
                    with broker.open_session('org.sbbrk.app', dig) as sock:
                        os.set_inheritable(sock.fileno(), True)
                        script = '\n'.join(
                            [
                                'import errno, json, socket, sys',
                                'from pathlib import Path',
                                'from shiraz.broker_wire import read_packet, write_packet',
                                f's = socket.fromfd({sock.fileno()}, 1, 1)',
                                'try:',
                                '    socket.socket(socket.AF_INET, socket.SOCK_STREAM)',
                                '    sys.exit(91)',
                                'except OSError as exc:',
                                '    assert exc.errno == errno.ENETUNREACH',
                                'try:',
                                f'    Path({str(outside / "deny.txt")!r}).write_text("x")',
                                '    sys.exit(92)',
                                'except PermissionError:',
                                '    pass',
                                'write_packet(s, {"op": "list_packages"})',
                                'r1, _ = read_packet(s, idle_timeout=2.0)',
                                'write_packet(',
                                '    s, {"op": "package_metadata", "package": "org.sbbrk.app"}',
                                ')',
                                'r2, _ = read_packet(s, idle_timeout=2.0)',
                                'print(json.dumps({"list_ok": r1["ok"], '
                                '"meta_pkg": r2["metadata"]["package"]}))',
                            ]
                        )
                        res = adapters.run_sandbox_exec(
                            plan_path,
                            [sys.executable, '-c', script],
                            env=ws.env(),
                            pass_fds=(sock.fileno(),),
                            mode=single_mode,
                        )
                        self.assertEqual(res.returncode, 0, res.stderr)
                        out = json.loads(res.stdout.strip().splitlines()[-1])
                        self.assertTrue(out['list_ok'])
                        self.assertEqual(out['meta_pkg'], 'org.sbbrk.app')
                        stdouts[single_mode] = res.stdout
            if 'python' in stdouts and 'rust' in stdouts:
                self.assertEqual(stdouts['python'], stdouts['rust'])


@tier(3)
class TestTier3PairwiseApkServicesRuntime(unittest.TestCase):
    @feature(15)
    def test_p15_fast_inspect_marshal_cache_with_label_and_aot_fingerprint(self) -> None:
        """F15 + F17 + F22: SHIRAZ_FAST_INSPECT marshal cache + resolve_label + AOT cache."""
        adapters.require_rust_crate_verified('shiraz-apk', 'shiraz-aot')
        from shiraz.apk import inspect_apk
        from shiraz.app_icon import resolve_label

        arsc = fixtures.build_arsc_table(
            ['Fast App'], [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)})]
        )
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'fast.apk',
                manifest_bytes=fixtures.build_axml_manifest(
                    package='org.fast.app', label_res_id=0x7F010000
                ),
                arsc_bytes=arsc,
            )
            env = ws.env({'SHIRAZ_FAST_INSPECT': '1'})
            with patch.dict(os.environ, env, clear=False):
                rep1 = inspect_apk(apk)
                rep2 = inspect_apk(apk)
                self.assertEqual(rep1['apk_sha256'], rep2['apk_sha256'])
                self.assertEqual(resolve_label(apk), 'Fast App')
            cache_dir = ws.cache_home / 'shiraz' / 'inspect'
            self.assertTrue(any(cache_dir.glob('*.marshal')))

    @feature(16)
    def test_p16_axml_foreground_service_type_manifest_flags_and_broker(self) -> None:
        """F16 + F18 + F24: AXML foregroundServiceType + manifest_flags + ServiceBroker."""
        adapters.require_rust_crate_verified('shiraz-apk', 'shiraz-broker')
        from shiraz.apk import inspect_apk
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.manifest_flags import normalize
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        axml = fixtures.build_axml_manifest(
            package='org.axsvc.app',
            label_literal='AxSvc',
            foreground_service_type=8,
            service_metadata=True,
        )
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'axsvc.apk', manifest_bytes=axml)
            rep = inspect_apk(apk)
            norm = normalize(apk, rep['manifest'])
            self.assertEqual(norm['services'][0]['foregroundServiceType'], 8)
            reg = PackageRegistry(ws.root / 'reg')
            _, dig = _enroll_apk_with_mock_sig(reg, apk)
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.axsvc.app', dig) as sock:
                    write_packet(
                        sock,
                        {
                            'op': 'resolve_service',
                            'package': 'org.axsvc.app',
                            'component': 'org.axsvc.app.Worker',
                        },
                    )
                    resp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(resp['ok'], resp)
                    self.assertEqual(resp['service']['component'], 'org.axsvc.app.Worker')

    @feature(17)
    def test_p17_resolve_label_extract_icon_to_xdg_desktop_and_mime(self) -> None:
        """F17 + F16 + F23: resolve_label + extract_icon -> XDG .desktop + PNG + MIME."""
        adapters.require_rust_crate_verified('shiraz-apk', 'shiraz-desktop')
        from shiraz.app_icon import extract_icon, resolve_label
        from shiraz.spectre_daemon import (
            ensure_mime_apk_handler,
            extract_launcher_icon_png,
            write_desktop_entry,
        )

        icon_png = fixtures.build_png(4, 4, (10, 120, 220, 255))
        arsc = fixtures.build_arsc_table(
            ['Pair Messenger', 'res/ic.png'],
            [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False), 1: (3, 1, False)})],
        )
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'msg.apk',
                manifest_bytes=fixtures.build_axml_manifest(
                    package='org.pair.msg', label_res_id=0x7F010000, icon_res_id=0x7F010001
                ),
                arsc_bytes=arsc,
                extra_files={'res/ic.png': icon_png},
            )
            lbl = resolve_label(apk)
            self.assertEqual(lbl, 'Pair Messenger')
            icon_out = ws.root / 'extracted'
            meta = extract_icon(apk, icon_out)
            self.assertEqual((icon_out / meta['image']).read_bytes(), icon_png)

            env = ws.env()
            desk = write_desktop_entry('org.pair.msg', lbl, version_name='1.0', env=env)
            png_dest = ws.data_home / 'icons/hicolor/256x256/apps/org.pair.msg.Shiraz.png'
            extract_launcher_icon_png(apk, png_dest, label=lbl)
            mime_res = ensure_mime_apk_handler(env)
            self.assertIn(f'Name={lbl}', desk.read_text(encoding='utf-8'))
            self.assertTrue(png_dest.read_bytes().startswith(b'\x89PNG\r\n\x1a\n'))
            self.assertTrue(Path(mime_res['mimeapps']).is_file())

    @feature(17)
    def test_p18_cli_label_icon_metadata_pipeline_on_adaptive_apk(self) -> None:
        """F17 + F19 + F29: CLI label + icon + metadata on adaptive-icon APK."""
        fg = fixtures.build_png(2, 2, (20, 200, 90, 255))
        arsc = fixtures.build_arsc_table(
            ['Adaptive CLI', 'res/ic_adap.xml', 'res/fg.png'],
            [
                fixtures.build_arsc_type_chunk(
                    1, {0: (3, 0, False), 1: (3, 1, False), 3: (3, 2, False)}
                )
            ],
        )
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'adapcli.apk',
                manifest_bytes=fixtures.build_axml_manifest(
                    package='org.adap.cli', label_res_id=0x7F010000, icon_res_id=0x7F010001
                ),
                arsc_bytes=arsc,
                extra_files={
                    'res/ic_adap.xml': fixtures.build_adaptive_icon_xml(fg_res_id=0x7F010003),
                    'res/fg.png': fg,
                },
            )
            env = ws.env()
            r_lbl = adapters.run_cli(['label', str(apk)], env=env)
            self.assertEqual(r_lbl.returncode, 0, r_lbl.stderr)
            self.assertEqual(json.loads(r_lbl.stdout)['label'], 'Adaptive CLI')

            out_dir = ws.root / 'icon-out'
            r_ico = adapters.run_cli(['icon', str(apk), '--output-dir', str(out_dir)], env=env)
            self.assertEqual(r_ico.returncode, 0, r_ico.stderr)
            self.assertEqual(json.loads(r_ico.stdout)['kind'], 'adaptive')

            r_meta = adapters.run_cli(
                ['metadata', str(apk), '--installer', 'org.fdroid.fdroid'], env=env
            )
            self.assertEqual(r_meta.returncode, 0, r_meta.stderr)
            self.assertIn('package=org.adap.cli', r_meta.stdout)
            self.assertIn('installer=org.fdroid.fdroid', r_meta.stdout)

    @feature(18)
    def test_p19_apk_inspect_manifest_flags_arsc_metadata_and_properties_text(self) -> None:
        """F15 + F16 + F18 + F19 + F9: inspect_apk + manifest_flags + metadata + properties."""
        adapters.require_rust_crate_verified('shiraz-apk', 'shiraz-wire')
        from shiraz.apk import inspect_apk
        from shiraz.manifest_flags import normalize
        from shiraz.runtime import application_metadata, properties_text, registry_metadata

        arsc = fixtures.build_arsc_table(
            ['FlagApp', ':svc_bg'],
            [
                fixtures.build_arsc_type_chunk(
                    1,
                    {0: (3, 0, False), 1: (18, 1, False), 2: (18, 0, False), 3: (3, 1, False)},
                )
            ],
        )
        manifest = (
            '<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
            'package="org.flags.pair" android:versionCode="3" android:versionName="3.0">\n'
            '  <uses-sdk android:minSdkVersion="24"/>\n'
            '  <application android:label="@0x7f010000">\n'
            '    <activity android:name=".Main" android:exported="true">\n'
            '      <intent-filter><action android:name="android.intent.action.MAIN"/>\n'
            '      <category android:name="android.intent.category.LAUNCHER"/></intent-filter>\n'
            '    </activity>\n'
            '    <service android:name=".Worker" android:enabled="@0x7f010001" '
            'android:exported="@0x7f010002" android:process="@0x7f010003"/>\n'
            '  </application>\n'
            '</manifest>\n'
        ).encode('utf-8')
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'flags.apk',
                manifest_bytes=manifest,
                arsc_bytes=arsc,
                extra_files={'lib/x86_64/libdemo.so': fixtures.build_elf(bits=64, machine=62)},
            )
            rep = inspect_apk(apk)
            norm = normalize(apk, rep['manifest'])
            self.assertEqual(norm['services'][0]['enabled'], 'true')
            self.assertEqual(norm['services'][0]['exported'], 'false')
            self.assertEqual(norm['services'][0]['process'], ':svc_bg')

            app_meta = application_metadata(norm, apk, ws.data_home / 'org.flags.pair')
            reg_meta = registry_metadata(apk, rep, installer='org.fdroid.fdroid')
            app_txt = properties_text(app_meta)
            reg_txt = properties_text(reg_meta)
            self.assertIn('package=org.flags.pair', app_txt)
            self.assertIn('metadataVersion=2', reg_txt)
            self.assertIn('installer=org.fdroid.fdroid', reg_txt)

    @feature(19)
    def test_p20_registry_metadata_upgrade_propagates_to_broker_metadata_stream(self) -> None:
        """F19 + F21 + F24: PackageRegistry upgrade -> ServiceBroker package_metadata_stream."""
        adapters.require_rust_crate_verified('shiraz-apk', 'shiraz-registry', 'shiraz-broker')
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            _enroll_manifest_dict(reg, ws.root, 'org.upstrm.app', version=1)
            _, _, d2 = _enroll_manifest_dict(reg, ws.root, 'org.upstrm.app', version=2)
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.upstrm.app', d2) as sock:
                    write_packet(
                        sock, {'op': 'package_metadata_stream', 'package': 'org.upstrm.app'}
                    )
                    resp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(resp['ok'], resp)
                    self.assertFalse(resp['more'])
                    self.assertEqual(resp['metadata']['versionCode'], '2')
                    self.assertEqual(resp['metadata']['sha256'], d2)

    @feature(21)
    def test_p21_registry_enroll_desktop_list_apps_and_cli_uninstall_retire(self) -> None:
        """F21 + F23 + F29: PackageRegistry -> XDG desktop -> list-apps -> uninstall-app."""
        adapters.require_rust_crate_verified('shiraz-registry', 'shiraz-desktop')
        from shiraz.package_registry import PackageRegistry
        from shiraz.spectre_daemon import (
            ensure_mime_apk_handler,
            extract_launcher_icon_png,
            write_desktop_entry,
        )

        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            rec, apk, dig = _enroll_manifest_dict(
                reg, ws.root, 'org.uninst.app', application_label='Uninst App'
            )
            desk = write_desktop_entry('org.uninst.app', 'Uninst App', env=env)
            ico = ws.data_home / 'icons/hicolor/256x256/apps/org.uninst.app.Shiraz.png'
            extract_launcher_icon_png(apk, ico, label='Uninst App')
            ensure_mime_apk_handler(env)

            listed = adapters.run_cli(['list-apps', '--registry', str(reg_dir)], env=env)
            self.assertEqual(listed.returncode, 0, listed.stderr)
            self.assertEqual(json.loads(listed.stdout)[0]['package'], 'org.uninst.app')

            py_env = None
            py_uninst_args = None
            if adapters.get_active_mode() == 'parity':
                py_ws = ws.root / 'py-ws'
                py_reg = py_ws / 'reg'
                py_data = py_ws / 'xdg-data'
                py_cfg = py_ws / 'xdg-config'
                shutil.copytree(reg_dir, py_reg)
                shutil.copytree(ws.data_home, py_data)
                shutil.copytree(ws.config_home, py_cfg)
                py_env = dict(
                    env,
                    XDG_DATA_HOME=str(py_data),
                    XDG_CONFIG_HOME=str(py_cfg),
                )
                py_uninst_args = [
                    'uninstall-app',
                    'org.uninst.app',
                    '--registry',
                    str(py_reg),
                ]

            uninst = adapters.run_cli(
                ['uninstall-app', 'org.uninst.app', '--registry', str(reg_dir)],
                env=env,
                parity_py_env=py_env,
                parity_py_args=py_uninst_args,
            )
            self.assertEqual(uninst.returncode, 0, uninst.stderr)
            payload = json.loads(uninst.stdout)
            self.assertTrue(payload['retired'])
            self.assertFalse(desk.exists())
            self.assertFalse(ico.exists())
            self.assertTrue((reg.root / 'apks' / f'{dig}.apk').is_file())
            with reg.connect() as db:
                retired = [r['uid'] for r in db.execute('SELECT uid FROM retired_uids').fetchall()]
            self.assertEqual(retired, [rec['uid']])

    @feature(22)
    def test_p22_memory_warmer_collect_warm_files_and_daemon_status_fields(self) -> None:
        """F22 + F28 + F14: collect_warm_files + MemoryWarmer + daemon status.json fields."""
        adapters.require_rust_crate_verified('shiraz-aot', 'shiraz-daemon', 'shiraz-platform')
        from shiraz.aot_cache import collect_warm_files
        from shiraz.spectre_daemon import MemoryWarmer

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            cache = ws.cache_home / 'aot'
            cache.mkdir(parents=True, exist_ok=True)
            warm_files = collect_warm_files(cache, root=root, host=host)
            warmer = MemoryWarmer()
            cnt, total = warmer.warm(warm_files)
            self.assertGreater(cnt, 0)
            self.assertGreater(total, 0)
            warmer.release()
            self.assertEqual(warmer.warm_files, 0)

            with adapters.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg') as d:
                snap = d.read_status_json()
                for key in ('warm_ram_mb', 'warm_files', 'aot_enabled', 'prewarm_memory'):
                    self.assertIn(key, snap)

    @feature(23)
    def test_p23_autostart_cli_mime_handler_and_desktop_sanitization(self) -> None:
        """F23 + F28 + F29: shiraz-ctl autostart + MIME handler + .desktop sanitization."""
        adapters.require_rust_crate_verified('shiraz-desktop')
        from shiraz.spectre_daemon import ensure_mime_apk_handler, write_desktop_entry

        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            py_env = None
            if adapters.get_active_mode() == 'parity':
                py_cfg = ws.root / 'py-xdg-config'
                py_cfg.mkdir(mode=0o700, parents=True, exist_ok=True)
                py_env = dict(env, XDG_CONFIG_HOME=str(py_cfg))
            r_on = adapters.run_cli(
                ['autostart-on'], argv0_name='shiraz-ctl', env=env, parity_py_env=py_env
            )
            self.assertEqual(r_on.returncode, 0, r_on.stderr)
            auto_path = Path(json.loads(r_on.stdout)['autostart'])
            self.assertIn('OnlyShowIn=Wisp;SpectreOS;Phosh;', auto_path.read_text())

            desk = write_desktop_entry('org.san.app', 'App\nExec=bad\rTitle', env=env)
            self.assertIn('Name=App Exec=bad Title', desk.read_text())
            mime = ensure_mime_apk_handler(env)
            self.assertIn(
                'org.spectreos.ShirazInstaller.desktop', Path(mime['mimeapps']).read_text()
            )

            r_off = adapters.run_cli(
                ['autostart-off'], argv0_name='shiraz-ctl', env=env, parity_py_env=py_env
            )
            self.assertEqual(r_off.returncode, 0, r_off.stderr)
            self.assertFalse(auto_path.exists())

    @feature(24)
    def test_p24_quiesce_blocks_broker_and_job_claims_resume_restores(self) -> None:
        """F24 + F27 + F25: HostSession.quiesce blocks broker/job claim; resume restores."""
        adapters.require_rust_crate_verified('shiraz-broker', 'shiraz-session', 'shiraz-registry')
        from shiraz import job_store
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.host_session import HostSession
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            svc_pub = {'name': 'org.qjob.PubSvc', 'exported': 'true'}
            svc_job = {
                'name': 'org.qjob.Svc',
                'exported': 'false',
                'permission': 'android.permission.BIND_JOB_SERVICE',
            }
            rec, _, dig = _enroll_manifest_dict(
                reg,
                ws.root,
                'org.qjob.app',
                services=[svc_pub, svc_job],
                permissions=['android.permission.RECEIVE_BOOT_COMPLETED'],
            )
            _, _, c_dig = _enroll_manifest_dict(reg, ws.root, 'org.qcaller.app')
            jdef = {
                'version': 2,
                'id': 10,
                'component': 'org.qjob.Svc',
                'persisted': True,
                'minimum_latency_ms': 0,
                'deadline_ms': None,
                'interval_ms': 0,
                'flex_ms': 0,
                'initial_backoff_ms': 10000,
                'backoff_policy': 0,
                'requires_storage_not_low': False,
                'extras': {},
            }
            stored = job_store.put(reg, rec['uid'], dig, jdef)
            with HostSession(reg_dir) as host:
                host.quiesce('org.qjob.app', expected_sha256=dig, expected_uid=rec['uid'])
                with host.broker.open_session('org.qcaller.app', c_dig) as sock:
                    req = {
                        'op': 'resolve_service',
                        'package': 'org.qjob.app',
                        'component': 'org.qjob.PubSvc',
                    }
                    write_packet(sock, req)
                    self.assertFalse(read_packet(sock, idle_timeout=2.0)[0]['ok'])
                    host.resume('org.qjob.app', expected_sha256=dig, expected_uid=rec['uid'])
                    write_packet(sock, req)
                    self.assertTrue(read_packet(sock, idle_timeout=2.0)[0]['ok'])
                    claim = job_store.claim(reg, rec['uid'], dig, 10, stored['revision'])
                    self.assertIsNotNone(claim)

    @feature(25)
    def test_p25_job_work_triggers_recovery_lock_and_foreground_preemption(self) -> None:
        """F24 + F25 + F12 + F27: job_work triggers + job_recovery + foreground_admission."""
        adapters.require_rust_crate_verified(
            'shiraz-broker', 'shiraz-registry', 'shiraz-platform', 'shiraz-session'
        )
        from shiraz import job_lifetime, job_recovery, job_store, job_work
        from shiraz.foreground_admission import reserve
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {
                'name': 'org.jw.Svc',
                'exported': 'false',
                'permission': 'android.permission.BIND_JOB_SERVICE',
            }
            rec, _, dig = _enroll_manifest_dict(reg, ws.root, 'org.jw.app', services=[svc])
            oneoff = {
                'version': 2,
                'id': 5,
                'component': 'org.jw.Svc',
                'persisted': False,
                'minimum_latency_ms': 0,
                'deadline_ms': None,
                'interval_ms': 0,
                'flex_ms': 0,
                'initial_backoff_ms': 10000,
                'backoff_policy': 0,
                'requires_storage_not_low': False,
                'extras': {},
            }
            stored = job_work.enqueue(reg, rec['uid'], dig, oneoff, b'intent-payload-1')
            claim = job_store.claim(reg, rec['uid'], dig, 5, stored['revision'], require_due=True)
            self.assertIsNotNone(claim)
            lt = job_lifetime.create(reg.root, claim['token'])
            job_recovery.register(reg, claim, lt)
            # Simulate process crash by closing lifetime lock without completing claim.
            lt.close()
            cands = job_recovery.candidates(reg)
            self.assertEqual(len(cands), 1)
            self.assertTrue(job_recovery.recover(reg, rec['uid'], 5, claim['token']))
            # Verify job_work_release trigger cleared delivery_token on claim deletion.
            with reg.connect() as db:
                row = db.execute(
                    'SELECT delivery_token FROM job_work_items WHERE owner_uid=? AND job_id=5',
                    (rec['uid'],),
                ).fetchone()
            self.assertIsNotNone(row)
            self.assertIsNone(row['delivery_token'])

            stopped, drained = [], []
            fake_disp = type(
                'D',
                (),
                {
                    'worker': type(
                        'W',
                        (),
                        {
                            'service': {
                                'package': 'org.jw.app',
                                'apk_sha256': dig,
                                'process': 'org.jw.app',
                            }
                        },
                    )(),
                    'stop_for_foreground': lambda _s: stopped.append(True),
                    'drain': lambda _s, t: drained.append(t),
                },
            )()
            fake_brk = type(
                'B',
                (),
                {
                    'lock': threading.RLock(),
                    'closed': False,
                    'quiesced': set(),
                    'foreground_admissions': {},
                    'job_dispatches': {fake_disp},
                },
            )()
            with reserve(fake_brk, 'org.jw.app', dig, 'org.jw.app', timeout=3):
                self.assertEqual(stopped, [True])
                self.assertEqual(len(drained), 1)
                self.assertAlmostEqual(drained[0], 3.0, delta=0.5)

    @feature(25)
    def test_p26_job_work_wire_dequeue_and_replace_delete_triggers(self) -> None:
        """F12 + F25 + F8: job_work_wire work_dequeue/work_complete + SQLite triggers."""
        adapters.require_rust_crate_verified('shiraz-platform', 'shiraz-registry', 'shiraz-wire')
        from shiraz import job_store, job_work, job_work_wire
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {
                'name': 'org.jww.Svc',
                'exported': 'false',
                'permission': 'android.permission.BIND_JOB_SERVICE',
            }
            rec, _, dig = _enroll_manifest_dict(
                reg,
                ws.root,
                'org.jww.app',
                services=[svc],
                permissions=['android.permission.RECEIVE_BOOT_COMPLETED'],
            )
            oneoff = {
                'version': 2,
                'id': 9,
                'component': 'org.jww.Svc',
                'persisted': False,
                'minimum_latency_ms': 0,
                'deadline_ms': None,
                'interval_ms': 0,
                'flex_ms': 0,
                'initial_backoff_ms': 10000,
                'backoff_policy': 0,
                'requires_storage_not_low': False,
                'extras': {},
            }
            stored = job_work.enqueue(reg, rec['uid'], dig, oneoff, b'item-a')
            claim = job_store.claim(reg, rec['uid'], dig, 9, stored['revision'], require_due=True)
            deq = job_work_wire.handle(reg, claim, {'op': 'work_dequeue'})
            self.assertTrue(deq['ok'])
            wid = deq['item']['id']
            comp = job_work_wire.handle(reg, claim, {'op': 'work_complete', 'id': wid})
            self.assertTrue(comp['ok'])
            self.assertTrue(comp['drained'])
            # Replace trigger cleans up items when job_store.put replaces job definition.
            job_work.enqueue(reg, rec['uid'], dig, oneoff, b'item-b')
            job_store.put(reg, rec['uid'], dig, dict(oneoff, persisted=True))
            with reg.connect() as db:
                cnt = db.execute('SELECT count(*) FROM job_work_items').fetchone()[0]
            self.assertEqual(cnt, 0)

    @feature(26)
    def test_p27_host_session_sandbox_disables_direct_launch_and_builds_plan(self) -> None:
        """F26 + F20 + F27: sandbox=True forces app_worker + prepares sandbox-plan.json."""
        adapters.require_rust_crate_verified('shiraz-art', 'shiraz-sandbox', 'shiraz-session')
        from shiraz.host_session import HostSession
        from shiraz.package_registry import PackageRegistry
        from shiraz.sandbox import SandboxPolicy, prepare_sandbox_launch

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            rec, _, dig = _enroll_manifest_dict(reg, ws.root, 'org.hs.sb')
            with HostSession(reg_dir) as host:
                self.assertTrue(
                    host.quiesce('org.hs.sb', expected_sha256=dig, expected_uid=rec['uid'])
                )
                with self.assertRaises(RuntimeError):
                    host.start(
                        'org.hs.sb',
                        expected_sha256=dig,
                        settings={'sandbox': True, 'width': 400, 'height': 765},
                    )
            pol = SandboxPolicy('org.hs.sb', str(ws.data_home), str(ws.cache_home))
            launch = prepare_sandbox_launch(
                pol,
                ['dalvikvm64', '-version'],
                ws.root / 'work',
                system='Linux',
            )
            self.assertTrue(launch.plan_path.is_file())
            self.assertIn(str(launch.plan_path), launch.command)
            self.assertIn('--', launch.command)

    @feature(27)
    def test_p28_host_session_process_control_sigkill_and_exit_status(self) -> None:
        """F27 + F7 + F24: ProcessControl !I/b'K' SIGKILL + session_exit_status."""
        adapters.require_rust_crate_verified('shiraz-session', 'shiraz-wire')
        from shiraz.host_session import session_exit_status
        from shiraz.process_control import ProcessControl

        a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        child_code = '\n'.join(
            [
                'import os, signal, socket, struct, time',
                'os.setsid()',
                f's = socket.fromfd({b.fileno()}, 1, 1)',
                's.sendall(struct.pack("!I", os.getpid()))',
                'if s.recv(1) == b"K":',
                '    os.killpg(os.getpgrp(), signal.SIGKILL)',
                'time.sleep(30)',
            ]
        )
        child = subprocess.Popen(
            [sys.executable, '-c', child_code],
            pass_fds=(b.fileno(),),
        )
        b.close()
        try:
            pc = ProcessControl(a)
            deadline = time.monotonic() + 5.0
            pid = None
            while time.monotonic() < deadline and pid is None:
                pid = pc.reported_pid()
                if pid is None:
                    time.sleep(0.01)
            self.assertEqual(pid, child.pid)
            pc.terminate(pid)
            rc = child.wait(timeout=5.0)
            self.assertEqual(rc, -9)
            self.assertEqual(
                session_exit_status(
                    {'apps': [{'exit_status': rc, 'termination_reason': 'package_request'}]}
                ),
                0,
            )
            self.assertEqual(
                session_exit_status({'apps': [{'exit_status': rc, 'termination_reason': 'crash'}]}),
                1,
            )
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=2.0)
            a.close()

    @feature(28)
    def test_p29_daemon_multicall_ctl_launch_install_and_graceful_shutdown(self) -> None:
        """F28 + F6 + F29: shiraz-daemon + control.sock + status.json + multicall argv[0]."""
        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            with adapters.start_daemon(env=env, registry_dir=ws.root / 'reg') as d:
                py_env = getattr(d, 'py_env', None)
                r_st = adapters.run_cli(
                    ['status'], argv0_name='shiraz-ctl', env=env, parity_py_env=py_env
                )
                self.assertEqual(r_st.returncode, 0, r_st.stderr)
                self.assertTrue(json.loads(r_st.stdout)['ok'])

                r_ref = adapters.run_cli(
                    ['refresh'], argv0_name='shiraz-ctl', env=env, parity_py_env=py_env
                )
                self.assertEqual(r_ref.returncode, 0, r_ref.stderr)
                self.assertTrue(json.loads(r_ref.stdout)['ok'])

                r_sa = adapters.run_cli(
                    ['stop-all'], argv0_name='shiraz-ctl', env=env, parity_py_env=py_env
                )
                self.assertEqual(r_sa.returncode, 0, r_sa.stderr)
                self.assertEqual(json.loads(r_sa.stdout)['stopped'], [])

                r_hlp = adapters.run_cli(['--help'], argv0_name='shiraz-launch', env=env)
                self.assertEqual(r_hlp.returncode, 0)
                r_ih = adapters.run_cli(['--help'], argv0_name='shiraz-install-apk', env=env)
                self.assertEqual(r_ih.returncode, 0)

                r_off = adapters.run_cli(
                    ['shutdown'], argv0_name='shiraz-ctl', env=env, parity_py_env=py_env
                )
                self.assertEqual(r_off.returncode, 0, r_off.stderr)
                self.assertTrue(json.loads(r_off.stdout)['shutting_down'])
                d.proc.wait(timeout=5.0)
                if hasattr(d, 'py_handle'):
                    d.py_handle.proc.wait(timeout=5.0)
                    self.assertEqual(d.py_handle.read_status_json()['state'], 'disabled')
                    self.assertFalse(d.py_handle.sock_path.exists())
                self.assertEqual(d.read_status_json()['state'], 'disabled')
                self.assertFalse(d.sock_path.exists())

    @feature(29)
    def test_p30_cli_validates_domain_ids_consistently_across_subcommands(self) -> None:
        """F29 + F21 + F2: CLI run-session, metadata, uninstall-desktop domain ID checks."""
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'dom.apk')
            env = ws.env()
            r1 = adapters.run_cli(
                ['metadata', str(apk), '--installer', 'bad..installer'], env=env
            )
            self.assertEqual(r1.returncode, 1)
            r2 = adapters.run_cli(
                ['uninstall-desktop', 'bad..pkg', '--applications-dir', str(ws.data_home)], env=env
            )
            self.assertEqual(r2.returncode, 1)
            r3 = adapters.run_cli(
                ['run-session', '--registry', str(ws.root / 'reg'), 'invalid..pkg'], env=env
            )
            self.assertEqual(r3.returncode, 1)

    @feature(30)
    def test_p31_aarch64_elf_supports_native_abis_and_copy_load(self) -> None:
        """F11 + F19 + F30: aarch64 ELF + supports_native_abis + elf_needs_copy_load."""
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform', 'shiraz-apk')
        from shiraz.architecture import elf_needs_copy_load, native_abi, supports_native_abis
        from shiraz.elf import inspect_elf

        arm_elf = fixtures.build_elf(bits=64, machine=183, needed='libc.so.6', undefined_sym='mmap')
        rep = inspect_elf(arm_elf)
        self.assertEqual(rep['machine'], 183)
        self.assertEqual(native_abi('aarch64'), 'arm64-v8a')
        self.assertTrue(supports_native_abis(['arm64-v8a'], 'aarch64'))
        self.assertTrue(elf_needs_copy_load(4096, page_size=16384))
        self.assertFalse(elf_needs_copy_load(4096, page_size=4096))

    @feature(30)
    def test_p32_aarch64_nix_opengles2_art_isa_and_device_profile(self) -> None:
        """F30 + F13 + F26: aarch64 NixOS opengles2 + art_isa arm64 + DeviceProfile."""
        adapters.require_rust_crate_verified(
            'shiraz-types', 'shiraz-platform', 'shiraz-art', 'shiraz-aot'
        )
        from shiraz.aot_cache import art_isa
        from shiraz.nix_env import compute_nix_runtime_defaults
        from shiraz.runtime import validate_device_profile

        with fixtures.TempWorkspace() as ws:
            info = fixtures.build_mock_nix_tree(ws.root, arch='aarch64')
            with (
                patch('shiraz.nix_env._is_nixos_stub_ld', return_value=True),
                patch(
                    'shiraz.nix_env._live_loader_from_proc_maps',
                    return_value=str(info['loader']),
                ),
                patch('platform.machine', return_value='aarch64'),
            ):
                defaults = compute_nix_runtime_defaults(info['root'])
                self.assertEqual(art_isa(), 'arm64')
            self.assertEqual(defaults.get('SHIRAZ_HOST_SDL_RENDER_DRIVER'), 'opengles2')
            prof = fixtures.build_device_profile(ws.root / 'poco.properties', abi='arm64-v8a')
            with patch('shiraz.runtime.native_abi', return_value='arm64-v8a'):
                parsed = validate_device_profile(prof)
            self.assertEqual(parsed['build.abi'], 'arm64-v8a')
