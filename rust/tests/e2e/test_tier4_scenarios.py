# SPDX-License-Identifier: GPL-3.0-only
"""Tier 4 Real-World Multi-Feature End-to-End Application Scenarios."""

from __future__ import annotations

import array
import json
import os
from pathlib import Path
import re
import shutil
import socket
import stat
import struct
import subprocess
import sys
import time
import unittest
from unittest.mock import patch
import zipfile

E2E_DIR = Path(__file__).resolve().parent
if str(E2E_DIR) not in sys.path:
    sys.path.insert(0, str(E2E_DIR))

import adapters  # noqa: E402
from adapters import feature, tier  # noqa: E402
import fixtures  # noqa: E402

adapters.ensure_python_path()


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


def _enroll_apk_mock_sig(reg, apk: Path, *, signer: str = 'a'):
    digest = fixtures.sha256_hex(apk.read_bytes())
    with patch(
        'shiraz.package_registry.verify_signatures',
        return_value={'apk_sha256': digest, 'verified_signers_sha256': [signer * 64]},
    ):
        return reg.enroll(apk), digest


def _has_disallowed_glibc(symbols: list[str]) -> bool:
    for sym in symbols:
        m = re.fullmatch(r'GLIBC_(\d+)\.(\d+)(?:\.(\d+))?', sym)
        if m and (int(m.group(1)), int(m.group(2))) > (2, 42):
            return True
    return False


@tier(4)
class TestTier4RealWorldScenarios(unittest.TestCase):
    @feature(17)
    def test_scenario1_deltachat_synthetic_pipeline(self) -> None:
        """Scenario 1: Delta Chat-like multi-ABI APK inspect, <5ms label, icon, metadata, XDG."""
        adapters.require_rust_crate_verified('shiraz-apk', 'shiraz-desktop', 'shiraz-wire')
        from shiraz.apk import inspect_apk
        from shiraz.app_icon import extract_icon, resolve_label
        from shiraz.runtime import application_metadata, properties_text, registry_metadata
        from shiraz.spectre_daemon import (
            ensure_mime_apk_handler,
            extract_launcher_icon_png,
            write_desktop_entry,
        )

        icon_png = fixtures.build_png(4, 4, (54, 120, 210, 255))
        arsc = fixtures.build_arsc_table(
            ['Delta Chat', 'Chat Delta', 'res/ic_launcher.png'],
            [
                fixtures.build_arsc_type_chunk(
                    1, {0: (3, 0, False), 1: (3, 2, False)}, language=b'\x00\x00\x00\x00'
                ),
                fixtures.build_arsc_type_chunk(
                    1, {0: (3, 1, False)}, language=b'fr\x00\x00'
                ),
            ],
        )
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'deltachat-synth.apk',
                manifest_bytes=fixtures.build_axml_manifest(
                    package='com.b44t.messenger',
                    label_res_id=0x7F010000,
                    icon_res_id=0x7F010001,
                    with_res_map=True,
                ),
                arsc_bytes=arsc,
                extra_files={
                    'res/ic_launcher.png': icon_png,
                    'lib/arm64-v8a/libnative.so': fixtures.build_elf(bits=64, machine=183),
                    'lib/x86_64/libnative.so': fixtures.build_elf(bits=64, machine=62),
                },
            )
            env = ws.env()
            report = inspect_apk(apk)
            self.assertEqual(report['manifest']['package'], 'com.b44t.messenger')
            self.assertEqual(report['native_abis'], ['arm64-v8a', 'x86_64'])

            resolve_label(apk)
            t0 = time.perf_counter()
            label = resolve_label(apk)
            elapsed_ms = (time.perf_counter() - t0) * 1000.0
            self.assertEqual(label, 'Delta Chat')
            self.assertLess(elapsed_ms, 5.0)

            icon_dir = ws.root / 'icon'
            icon_meta = extract_icon(apk, icon_dir)
            self.assertEqual(icon_meta['kind'], 'bitmap')
            self.assertEqual((icon_dir / icon_meta['image']).read_bytes(), icon_png)

            app_meta = application_metadata(
                report['manifest'], apk, ws.data_home / 'com.b44t.messenger'
            )
            reg_meta = registry_metadata(apk, report, installer='org.fdroid.fdroid')
            props_str = properties_text(app_meta)
            self.assertIn('package=com.b44t.messenger', props_str)
            self.assertEqual(str(reg_meta['metadataVersion']), '2')

            desk = write_desktop_entry(
                'com.b44t.messenger', label, version_name='2.62.0', env=env
            )
            png_out = ws.data_home / 'icons/hicolor/256x256/apps/com.b44t.messenger.Shiraz.png'
            extract_launcher_icon_png(apk, png_out, label=label)
            mime_out = ensure_mime_apk_handler(env)

            desk_txt = desk.read_text(encoding='utf-8')
            self.assertIn('Name=Delta Chat', desk_txt)
            self.assertIn('Network;InstantMessaging;', desk_txt)
            self.assertTrue(png_out.read_bytes().startswith(b'\x89PNG\r\n\x1a\n'))
            self.assertIn(
                'org.spectreos.ShirazInstaller.desktop',
                Path(mime_out['mimeapps']).read_text(encoding='utf-8'),
            )

    @feature(17)
    @unittest.skipUnless(fixtures.DELTACHAT_APK.is_file(), 'Delta Chat real APK not present')
    def test_scenario1b_deltachat_real_apk_pipeline(self) -> None:
        """Scenario 1b (external): Real Delta Chat APK inspect, label, icon, metadata, XDG."""
        from shiraz.app_icon import resolve_label
        from shiraz.spectre_daemon import (
            ensure_mime_apk_handler,
            extract_launcher_icon_png,
            write_desktop_entry,
        )

        apk = fixtures.DELTACHAT_APK
        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            insp = adapters.run_cli(['inspect', str(apk)], env=env)
            self.assertEqual(insp.returncode, 0, insp.stderr)
            report = json.loads(insp.stdout)
            pkg = report['manifest']['package']
            self.assertEqual(pkg, 'chat.delta')

            if adapters.get_active_mode() in ('rust', 'parity'):
                adapters.run_cli(['label', str(apk)], env=env)
                lbl_res = adapters.run_cli(['label', str(apk)], env=env)
                self.assertEqual(lbl_res.returncode, 0, lbl_res.stderr)
                label = json.loads(lbl_res.stdout)['label']
                self.assertTrue(bool(label))
                if adapters.rust_profile() == 'release':
                    self.assertLess(lbl_res.elapsed_ms, 5.0)
                else:
                    self.assertLess(lbl_res.elapsed_ms, 50.0)
            else:
                label = resolve_label(apk)
                self.assertTrue(bool(label))

            icon_dir = ws.root / 'dc-icon'
            ico = adapters.run_cli(['icon', str(apk), '--output-dir', str(icon_dir)], env=env)
            self.assertEqual(ico.returncode, 0, ico.stderr)
            self.assertTrue((icon_dir / 'icon.json').is_file())

            meta = adapters.run_cli(['metadata', str(apk)], env=env)
            self.assertEqual(meta.returncode, 0, meta.stderr)
            self.assertIn('package=chat.delta', meta.stdout)

            adapters.require_rust_crate_verified('shiraz-desktop')
            desk = write_desktop_entry(pkg, label, env=env)
            png_out = ws.data_home / f'icons/hicolor/256x256/apps/{pkg}.Shiraz.png'
            extract_launcher_icon_png(apk, png_out, label=label)
            mime_out = ensure_mime_apk_handler(env)
            self.assertTrue(desk.is_file())
            self.assertTrue(png_out.read_bytes().startswith(b'\x89PNG\r\n\x1a\n'))
            self.assertTrue(Path(mime_out['mimeapps']).is_file())

    @feature(26)
    def test_scenario2_osmand_synthetic_pipeline(self) -> None:
        """Scenario 2: OsmAnd-like multi-ABI APK inspect, label, ELF, flags, ART command plan."""
        adapters.require_rust_crate_verified('shiraz-apk', 'shiraz-art')
        from shiraz.apk import inspect_apk
        from shiraz.app_icon import resolve_label
        from shiraz.architecture import native_abi
        from shiraz.elf import inspect_elf
        from shiraz.manifest_flags import normalize
        from shiraz.runtime import launch_command, selected_device_profile, validate_device_profile

        arsc = fixtures.build_arsc_table(
            ['OsmAnd', ':nav_worker'],
            [
                fixtures.build_arsc_type_chunk(
                    1, {0: (3, 0, False), 1: (18, 1, False), 2: (3, 1, False)}
                )
            ],
        )
        manifest = (
            '<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
            'package="net.osmand" android:versionCode="551" android:versionName="5.5.1">\n'
            '  <uses-sdk android:minSdkVersion="24"/>\n'
            '  <application android:label="OsmAnd">\n'
            '    <activity android:name=".activities.MapActivity" android:exported="true">\n'
            '      <intent-filter><action android:name="android.intent.action.MAIN"/>\n'
            '      <category android:name="android.intent.category.LAUNCHER"/></intent-filter>\n'
            '    </activity>\n'
            '    <service android:name=".plus.NavigationService" '
            'android:enabled="@0x7f010001" android:process="@0x7f010002"/>\n'
            '  </application>\n'
            '</manifest>\n'
        ).encode('utf-8')
        arm_so = fixtures.build_elf(
            bits=64, machine=183, needed='libGLESv2.so', undefined_sym='glDrawArrays'
        )
        x86_so = fixtures.build_elf(
            bits=64, machine=62, needed='libGLESv2.so', undefined_sym='glDrawArrays'
        )
        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            apk = fixtures.build_apk(
                ws.root / 'osmand-synth.apk',
                manifest_bytes=manifest,
                arsc_bytes=arsc,
                extra_files={
                    'lib/arm64-v8a/libOsmAndCore.so': arm_so,
                    'lib/x86_64/libOsmAndCore.so': x86_so,
                },
            )
            rep = inspect_apk(apk)
            self.assertEqual(rep['manifest']['package'], 'net.osmand')
            self.assertEqual(rep['native_abis'], ['arm64-v8a', 'x86_64'])
            self.assertEqual(resolve_label(apk), 'OsmAnd')

            arm_elf = inspect_elf(arm_so)
            self.assertEqual(arm_elf['needed'], ['libGLESv2.so'])
            self.assertEqual(arm_elf['undefined_symbols'], ['glDrawArrays'])

            norm = normalize(apk, rep['manifest'])
            self.assertEqual(norm['services'][0]['enabled'], 'true')
            self.assertEqual(norm['services'][0]['process'], ':nav_worker')

            tmpl = fixtures.build_device_profile(
                ws.root / 'config' / 'devices' / 'poco_f1.properties',
                abi=native_abi() or 'x86_64',
            )
            with (
                patch('shiraz.runtime.ROOT', root),
                patch.dict(os.environ, ws.env(), clear=False),
            ):
                prof_path = selected_device_profile('net.osmand', tmpl)
            prof_vals = validate_device_profile(prof_path)
            work = ws.root / 'work'
            data = ws.data_home / 'net.osmand'
            app_lib = work / 'lib'
            meta = work / 'app.properties'
            for d in (work, data, app_lib):
                d.mkdir(parents=True, exist_ok=True)
            meta.write_text('package=net.osmand\n', encoding='utf-8')
            argv, env = launch_command(
                'Linux',
                root=root,
                host=host,
                environ=ws.env(),
                vm=host / 'bin' / 'dalvikvm64',
                classpath=str(root / 'build' / 'shiraz-framework.jar') + ':' + str(apk),
                framework_resources=root / 'build' / 'framework-res' / 'framework-res.apk',
                work=work,
                data=data,
                app_lib=app_lib,
                metadata=meta,
                package='net.osmand',
                app='android.app.Application',
                activity='net.osmand.activities.MapActivity',
                width=400,
                height=765,
                frames=None,
                snapshot=None,
                log_level='INFO',
                execution_options=['-Xint'],
                device_profile=prof_path,
                profile_values=prof_vals,
                digitalis=None,
                version='0.363.2',
            )
            self.assertIn('shiraz.runtime.ActivityRunner', argv)
            self.assertIn(f'-Dshiraz.deviceProfile={prof_path}', argv)

    @feature(26)
    @unittest.skipUnless(fixtures.OSMAND_APK.is_file(), 'OsmAnd real APK not present')
    def test_scenario2b_osmand_real_apk_pipeline(self) -> None:
        """Scenario 2b (external): Real OsmAnd APK inspect, label, native ELF, manifest_flags."""
        from shiraz.app_icon import resolve_label
        from shiraz.elf import inspect_elf
        from shiraz.manifest_flags import normalize

        apk = fixtures.OSMAND_APK
        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            insp = adapters.run_cli(['inspect', str(apk)], env=env)
            self.assertEqual(insp.returncode, 0, insp.stderr)
            report = json.loads(insp.stdout)
            self.assertEqual(report['manifest']['package'], 'net.osmand')
            self.assertIn('arm64-v8a', report['native_abis'])

            if adapters.get_active_mode() in ('rust', 'parity'):
                adapters.run_cli(['label', str(apk)], env=env)
                lbl_res = adapters.run_cli(['label', str(apk)], env=env)
                self.assertEqual(lbl_res.returncode, 0, lbl_res.stderr)
                label = json.loads(lbl_res.stdout)['label']
                self.assertTrue(bool(label))
                if adapters.rust_profile() == 'release':
                    self.assertLess(lbl_res.elapsed_ms, 5.0)
                else:
                    self.assertLess(lbl_res.elapsed_ms, 50.0)
            else:
                label = resolve_label(apk)
                self.assertTrue(bool(label))

            adapters.require_rust_crate_verified('shiraz-apk')
            norm = normalize(apk, report['manifest'])
            self.assertEqual(norm['package'], 'net.osmand')

            arm_libs = [
                entry['name']
                for entry in report['native_libraries']
                if entry['name'].startswith('lib/arm64-v8a/')
            ]
            self.assertTrue(arm_libs)
            with zipfile.ZipFile(apk) as zf:
                elf_rep = inspect_elf(zf.read(arm_libs[0]))
            self.assertEqual(elf_rep['bits'], 64)
            self.assertEqual(elf_rep['machine'], 183)

    @feature(20)
    def test_scenario3_sandboxed_multiprocess_broker_and_host_session(self) -> None:
        """Scenario 3: Landlock + --no-network preserving 1ZHS FD + ServiceBroker + host_control."""
        if sys.platform != 'linux' or adapters.probe_landlock_abi() <= 0:
            self.skipTest('Linux Landlock ABI unavailable')
        adapters.require_rust_crate_verified('shiraz-broker', 'shiraz-registry', 'shiraz-session')
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            manifest_xml = (
                '<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
                'package="org.sbmix.app" android:versionCode="1" android:versionName="1.0">\n'
                '  <uses-sdk android:minSdkVersion="24"/>\n'
                '  <application android:label="Sandbox Broker">\n'
                '    <activity android:name=".MainActivity" android:exported="true">\n'
                '      <intent-filter><action android:name="android.intent.action.MAIN"/>\n'
                '      <category android:name="android.intent.category.LAUNCHER"/>'
                '</intent-filter>\n'
                '    </activity>\n'
                '    <service android:name="org.sbmix.app.BgService" '
                'android:exported="true"/>\n'
                '    <receiver android:name="org.sbmix.app.EventRcv" android:exported="true">\n'
                '      <intent-filter><action android:name="org.sbmix.PING"/></intent-filter>\n'
                '    </receiver>\n'
                '  </application>\n'
                '</manifest>\n'
            ).encode('utf-8')
            apk = fixtures.build_apk(ws.root / 'sbmix.apk', manifest_bytes=manifest_xml)
            rec, dig = _enroll_apk_mock_sig(reg, apk)

            allowed_dir = ws.root / 'allowed'
            outside_dir = ws.root / 'outside'
            allowed_dir.mkdir()
            outside_dir.mkdir()
            plan_path = fixtures.build_sandbox_plan(
                ws.root / 'plan.json',
                read_only_paths=_sandbox_ro_paths(),
                read_write_paths=[str(allowed_dir)],
                seccomp_deny_network=True,
            )

            created_fds = []

            def fake_launcher(_identity, _activity):
                s1, s2 = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
                created_fds.append(s2)
                return s1

            stdouts = {}
            try:
                for single_mode in adapters.modes_for_active_mode():
                    with ServiceBroker(reg, activity_launcher=fake_launcher) as broker:
                        with broker.open_session('org.sbmix.app', dig) as sock:
                            os.set_inheritable(sock.fileno(), True)
                            esc_p = repr(str(outside_dir / 'escape.txt'))
                            child_script = '\n'.join(
                                [
                                    'import base64, errno, json, os, socket, sys',
                                    'from pathlib import Path',
                                    'from shiraz.broker_wire import read_packet, write_packet',
                                    f's = socket.fromfd({sock.fileno()}, 1, 1)',
                                    'try:',
                                    '    socket.socket(socket.AF_INET, socket.SOCK_STREAM)',
                                    '    sys.exit(91)',
                                    'except OSError as exc:',
                                    '    assert exc.errno == errno.ENETUNREACH',
                                    'try:',
                                    f'    Path({esc_p}).write_text("no")',
                                    '    sys.exit(92)',
                                    'except PermissionError:',
                                    '    pass',
                                    'write_packet(s, {"op": "resolve_service", '
                                    '"package": "org.sbmix.app", '
                                    '"component": "org.sbmix.app.BgService"})',
                                    'svc_r, _ = read_packet(s, idle_timeout=3.0)',
                                    'assert svc_r["ok"]',
                                    'write_packet(s, {"op": "open_existing_service", '
                                    '"package": "org.sbmix.app", '
                                    '"component": "org.sbmix.app.BgService"})',
                                    'ex_r, _ = read_packet(s, idle_timeout=3.0)',
                                    'assert ex_r["ok"] and ex_r["absent"]',
                                    'write_packet(s, {"op": "open_activity", '
                                    '"package": "org.sbmix.app", '
                                    '"component": "org.sbmix.app.MainActivity", '
                                    f'"expected_uid": {rec["uid"]}, '
                                    f'"expected_sha256": {dig!r}}})',
                                    'act_r, act_fds = read_packet(s, idle_timeout=3.0)',
                                    'assert act_r["ok"] and len(act_fds) == 1',
                                    'os.close(act_fds[0])',
                                    'write_packet(s, {"op": "pending_intent_obtain", '
                                    '"kind": 0, "request_code": 11, '
                                    '"identity": base64.b64encode(b"main").decode("ascii"), '
                                    '"payload": base64.b64encode(b"p").decode("ascii"), '
                                    '"flags": 1 << 26})',
                                    'pi_r, _ = read_packet(s, idle_timeout=3.0)',
                                    'write_packet(s, {"op": "query_receivers", '
                                    '"package": "org.sbmix.app", "action": "org.sbmix.PING"})',
                                    'rcv_r, _ = read_packet(s, idle_timeout=3.0)',
                                    'print(json.dumps({"svc": svc_r["ok"], "ex": ex_r["absent"], '
                                    '"act": act_r["ok"], "pi": pi_r["ok"], '
                                    '"rcv_ok": rcv_r["ok"] and len(rcv_r["receivers"]) == 1}))',
                                ]
                            )
                            sb_res = adapters.run_sandbox_exec(
                                plan_path,
                                [sys.executable, '-c', child_script],
                                env=ws.env(),
                                pass_fds=(sock.fileno(),),
                                mode=single_mode,
                            )
                            self.assertEqual(sb_res.returncode, 0, sb_res.stderr)
                            out = json.loads(sb_res.stdout.strip().splitlines()[-1])
                            self.assertTrue(all(out.values()), out)
                            stdouts[single_mode] = sb_res.stdout
                if 'python' in stdouts and 'rust' in stdouts:
                    self.assertEqual(stdouts['python'], stdouts['rust'])
            finally:
                for fd_sock in created_fds:
                    fd_sock.close()

            # Also verify HostSession/host_control protocol=1 subprocess over stdio.
            with adapters.popen_cli(
                ['serve-session', '--registry', str(reg_dir)], env=ws.env()
            ) as hc:
                banner = json.loads(hc.stdout.readline())
                self.assertEqual(banner, {'ready': True, 'protocol': 1})
                hc.stdin.write(json.dumps({'op': 'identity', 'package': 'org.sbmix.app'}) + '\n')
                hc.stdin.flush()
                id_rep = json.loads(hc.stdout.readline())
                self.assertTrue(id_rep['ok'])
                self.assertEqual(id_rep['identity']['uid'], rec['uid'])
                hc.stdin.write(json.dumps({'op': 'shutdown'}) + '\n')
                hc.stdin.flush()
                self.assertTrue(json.loads(hc.stdout.readline())['ok'])
                self.assertEqual(hc.wait(timeout=5.0), 0)

    @feature(25)
    def test_scenario4_job_sync_account_pending_intent_across_simulated_reboot(self) -> None:
        """Scenario 4: PackageRegistry v20 job_work, sync, account, PendingIntent across reboot."""
        adapters.require_rust_crate_verified('shiraz-registry', 'shiraz-broker', 'shiraz-wire')
        from shiraz import job_lifetime, job_recovery, job_store, job_work, sync_requests
        from shiraz.package_registry import PackageRegistry
        from shiraz.pending_intent_store import IMMUTABLE, PendingIntentStore

        manifest = (
            '<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
            'package="org.reboot.app" android:versionCode="1" android:versionName="1.0">\n'
            '  <uses-sdk android:minSdkVersion="24"/>\n'
            '  <uses-permission android:name="android.permission.RECEIVE_BOOT_COMPLETED"/>\n'
            '  <application android:label="RebootApp">\n'
            '    <activity android:name=".Main" android:exported="true">\n'
            '      <intent-filter><action android:name="android.intent.action.MAIN"/>\n'
            '      <category android:name="android.intent.category.LAUNCHER"/></intent-filter>\n'
            '    </activity>\n'
            '    <service android:name="org.reboot.JobSvc" android:exported="false" '
            'android:permission="android.permission.BIND_JOB_SERVICE"/>\n'
            '    <service android:name="org.reboot.AuthSvc" android:exported="true">\n'
            '      <intent-filter>'
            '<action android:name="android.accounts.AccountAuthenticator"/>'
            '</intent-filter>\n'
            '      <meta-data android:name="android.accounts.AccountAuthenticator" '
            'android:resource="@xml/auth"/>\n'
            '    </service>\n'
            '    <service android:name="org.reboot.SyncSvc" android:exported="true">\n'
            '      <intent-filter>'
            '<action android:name="android.content.SyncAdapter"/>'
            '</intent-filter>\n'
            '      <meta-data android:name="android.content.SyncAdapter" '
            'android:resource="@xml/sync"/>\n'
            '    </service>\n'
            '  </application>\n'
            '</manifest>\n'
        ).encode('utf-8')
        auth_xml = (
            '<account-authenticator xmlns:android="http://schemas.android.com/apk/res/android" '
            'android:accountType="org.reboot.acct"/>\n'
        ).encode('utf-8')
        sync_xml = (
            '<sync-adapter xmlns:android="http://schemas.android.com/apk/res/android" '
            'android:contentAuthority="org.reboot.prov" android:accountType="org.reboot.acct"/>\n'
        ).encode('utf-8')

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            apk = fixtures.build_apk(
                ws.root / 'reboot.apk',
                manifest_bytes=manifest,
                extra_files={'res/xml/auth.xml': auth_xml, 'res/xml/sync.xml': sync_xml},
            )
            rec, dig = _enroll_apk_mock_sig(reg, apk)
            uid = rec['uid']

            # 1. Enqueue non-persisted job_work + persisted job + claim + recovery lock.
            oneoff_def = {
                'version': 2,
                'id': 101,
                'component': 'org.reboot.JobSvc',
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
            persisted_def = dict(oneoff_def, id=202, persisted=True)
            job_work.enqueue(reg, uid, dig, oneoff_def, b'transient-work')
            p_stored = job_store.put(reg, uid, dig, persisted_def)
            claim = job_store.claim(reg, uid, dig, 202, p_stored['revision'], require_due=True)
            self.assertIsNotNone(claim)
            lt = job_lifetime.create(reg.root, claim['token'])
            job_recovery.register(reg, claim, lt)
            lt.close()

            # 2. Add account, enqueue sync request, and obtain PendingIntent.
            reg.account_operation(
                uid,
                dig,
                {
                    'action': 'add',
                    'name': 'user@reboot.org',
                    'type': 'org.reboot.acct',
                    'password': 'secret',
                    'extras': {},
                },
            )
            queued = reg.request_sync(
                uid,
                dig,
                {
                    'account': {'name': 'user@reboot.org', 'type': 'org.reboot.acct'},
                    'authority': 'org.reboot.prov',
                    'extras': {'expedited': {'type': 'boolean', 'value': True}},
                },
            )
            self.assertEqual(len(queued), 1)
            pi_store = PendingIntentStore(reg)
            pi = pi_store.obtain(
                uid,
                dig,
                kind=0,
                request_code=9,
                identity=b'reboot.pi',
                payload=b'state=1',
                flags=IMMUTABLE,
            )

            # 3. Simulate kernel reboot by mutating recorded job_boot_state.identity.
            with reg.connect() as db:
                db.execute(
                    "UPDATE job_boot_state SET identity='11111111-1111-4111-8111-111111111111' "
                    'WHERE singleton=1'
                )

            # Reopening PackageRegistry runs job_store.reconcile_boot(db).
            reg_after = PackageRegistry(reg_dir)
            with reg_after.connect() as db:
                jobs = db.execute('SELECT job_id FROM persisted_jobs').fetchall()
                work_cnt = db.execute('SELECT count(*) FROM job_work_items').fetchone()[0]
                claims_cnt = db.execute('SELECT count(*) FROM persisted_job_claims').fetchone()[0]
                recov_cnt = db.execute('SELECT count(*) FROM job_recovery').fetchone()[0]
            self.assertEqual([r['job_id'] for r in jobs], [202])
            self.assertEqual(work_cnt, 0)  # job_work_delete trigger cleared transient job's items!
            self.assertEqual(claims_cnt, 0)
            self.assertEqual(recov_cnt, 0)

            # Orphaned lock file is retired cleanly by LockCollector.
            collector = job_recovery.LockCollector(reg_after)
            collector.tick()
            collector.close()
            self.assertFalse((reg_dir / 'job-lifetimes' / f"{claim['token']}.lock").exists())

            # Persisted job, account, sync request, and PendingIntent survive reboot.
            self.assertEqual(len(job_store.due(reg_after)), 1)
            acct_snap = reg_after.account_operation(uid, dig, {'action': 'snapshot'})
            self.assertEqual(len(acct_snap['accounts']), 1)
            self.assertEqual(len(reg_after.pending_sync_requests()), 1)
            pi_after = PendingIntentStore(reg_after).inspect(uid, dig, pi['token'])
            self.assertEqual(pi_after['token'], pi['token'])
            sync_wire = sync_requests.validate  # sanity check symbol still accessible
            self.assertTrue(callable(sync_wire))

    @feature(28)
    def test_scenario5_daemon_lifecycle_multicall_cli_and_fast_ipc_latency(self) -> None:
        """Scenario 5: Daemon lifecycle, 0o600 sock, <5ms status, install/list/uninstall, guard."""
        from shiraz.package_registry import PackageRegistry
        from shiraz.spectre_daemon import (
            ensure_mime_apk_handler,
            extract_launcher_icon_png,
            write_desktop_entry,
        )

        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            reg_dir = ws.root / 'reg'
            apk = fixtures.build_apk(
                ws.root / 'app.apk',
                manifest_bytes=fixtures.build_plain_manifest_xml(
                    'org.scen5.app', label='Scenario5'
                ),
            )
            with adapters.start_daemon(env=env, registry_dir=reg_dir) as d:
                self.assertEqual(stat.S_IMODE(d.sock_path.stat().st_mode), 0o600)
                snap = d.read_status_json()
                self.assertEqual(snap['state'], 'ready')
                self.assertEqual(snap['pid'], d.proc.pid)

                # Fast-IPC latency check on control.sock + multicall shiraz-ctl status.
                t0 = time.perf_counter()
                st_resp = adapters.ctl_socket_request(d.sock_path, {'cmd': 'status'})
                sock_ms = (time.perf_counter() - t0) * 1000.0
                self.assertTrue(st_resp['ok'])
                self.assertLess(sock_ms, 5.0)

                py_env = getattr(d, 'py_env', None)
                py_reg = getattr(d, 'py_reg_dir', None)
                ctl_res = adapters.run_cli(
                    ['status'], argv0_name='shiraz-ctl', env=env, parity_py_env=py_env
                )
                self.assertEqual(ctl_res.returncode, 0, ctl_res.stderr)
                self.assertTrue(json.loads(ctl_res.stdout)['ok'])
                if adapters.get_active_mode() in ('rust', 'parity'):
                    self.assertLess(ctl_res.elapsed_ms, 5.0)

                cfg = d.request({'cmd': 'configure', 'width': 400, 'height': 765})
                self.assertTrue(cfg['ok'])

                # Verify unsigned APK is cleanly rejected by shiraz-install-apk.
                py_inst_args = [str(apk), '--registry', str(py_reg), '--no-aot'] if py_reg else None
                rej = adapters.run_cli(
                    [str(apk), '--registry', str(reg_dir), '--no-aot'],
                    argv0_name='shiraz-install-apk',
                    env=env,
                    parity_py_args=py_inst_args,
                    parity_py_env=py_env,
                )
                self.assertNotEqual(rej.returncode, 0)

                # Enroll synthetic package + desktop/icon/MIME for refresh/list/uninstall flow.
                adapters.require_rust_crate_verified('shiraz-registry', 'shiraz-desktop')
                _enroll_apk_mock_sig(PackageRegistry(reg_dir), apk)
                write_desktop_entry('org.scen5.app', 'Scenario5', env=env)
                ico = ws.data_home / 'icons/hicolor/256x256/apps/org.scen5.app.Shiraz.png'
                extract_launcher_icon_png(apk, ico, label='Scenario5')
                ensure_mime_apk_handler(env)
                if py_reg is not None and py_env is not None:
                    _enroll_apk_mock_sig(PackageRegistry(py_reg), apk)
                    write_desktop_entry('org.scen5.app', 'Scenario5', env=py_env)
                    py_ico = (
                        Path(py_env['XDG_DATA_HOME'])
                        / 'icons/hicolor/256x256/apps/org.scen5.app.Shiraz.png'
                    )
                    extract_launcher_icon_png(apk, py_ico, label='Scenario5')
                    ensure_mime_apk_handler(py_env)

                ref_res = adapters.run_cli(
                    ['refresh'], argv0_name='shiraz-ctl', env=env, parity_py_env=py_env
                )
                self.assertEqual(ref_res.returncode, 0, ref_res.stderr)
                py_list_args = ['list-apps', '--registry', str(py_reg)] if py_reg else None
                apps_res = adapters.run_cli(
                    ['list-apps', '--registry', str(reg_dir)],
                    env=env,
                    parity_py_args=py_list_args,
                    parity_py_env=py_env,
                )
                self.assertEqual(apps_res.returncode, 0, apps_res.stderr)
                apps = json.loads(apps_res.stdout)
                self.assertEqual([a['package'] for a in apps], ['org.scen5.app'])

                py_uninst_args = (
                    ['uninstall-app', 'org.scen5.app', '--registry', str(py_reg)]
                    if py_reg
                    else None
                )
                uninst = adapters.run_cli(
                    ['uninstall-app', 'org.scen5.app', '--registry', str(reg_dir)],
                    env=env,
                    parity_py_args=py_uninst_args,
                    parity_py_env=py_env,
                )
                self.assertEqual(uninst.returncode, 0, uninst.stderr)
                self.assertTrue(json.loads(uninst.stdout)['retired'])

                # Verify PID/inode-guarded shutdown leaves state=="disabled" and unlinks socket.
                d.stop()
                self.assertFalse(d.sock_path.exists())
                self.assertEqual(d.read_status_json()['state'], 'disabled')

                # Verify newer daemon's control.sock & status.json survive an older daemon exit.
                with adapters.start_daemon(env=env, registry_dir=reg_dir) as d_old:
                    old_ino = d_old.sock_path.stat().st_ino
                    keep_sock = ws.root / 'keep.sock'
                    os.link(d_old.sock_path, keep_sock)
                    with adapters.start_daemon(env=env, registry_dir=reg_dir) as d_new:
                        deadline = time.monotonic() + 10.0
                        while time.monotonic() < deadline:
                            snap_new = d_new.read_status_json()
                            if snap_new.get('pid') == d_new.proc.pid:
                                break
                            time.sleep(0.05)
                        self.assertEqual(d_new.read_status_json()['pid'], d_new.proc.pid)
                        new_ino = d_new.sock_path.stat().st_ino
                        self.assertNotEqual(old_ino, new_ino)
                        d_old.proc.terminate()
                        d_old.proc.wait(timeout=5.0)
                        self.assertTrue(d_new.sock_path.exists())
                        self.assertEqual(d_new.sock_path.stat().st_ino, new_ino)
                        self.assertEqual(d_new.read_status_json()['pid'], d_new.proc.pid)
                        self.assertEqual(d_new.read_status_json()['state'], 'ready')

    @feature(13)
    def test_scenario6_nixos_stub_ld_aot_cache_and_warm_art_pool_handoff(self) -> None:
        """Scenario 6: NixOS stub-ld + .aot.lock + MemoryWarmer + WarmPool 3-FD SCM_RIGHTS."""
        adapters.require_rust_crate_verified(
            'shiraz-platform', 'shiraz-aot', 'shiraz-art', 'shiraz-wire'
        )
        from shiraz.aot_cache import collect_warm_files, ensure_app_aot
        from shiraz.nix_env import ensure_nix_runtime_env
        from shiraz.spectre_daemon import MemoryWarmer

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            nix_info = fixtures.build_mock_nix_tree(root, arch='x86_64')
            with (
                patch('shiraz.nix_env._is_nixos_stub_ld', return_value=True),
                patch(
                    'shiraz.nix_env._live_loader_from_proc_maps',
                    return_value=str(nix_info['loader']),
                ),
            ):
                env = ensure_nix_runtime_env(ws.env(), root=root)
            self.assertEqual(env['SHIRAZ_RUNTIME_LOADER'], str(nix_info['loader']))
            self.assertEqual(env['SHIRAZ_FAST_INSPECT'], '1')

            cache = ws.cache_home / 'aot'
            (cache / 'stage').mkdir(parents=True, exist_ok=True)
            (cache / 'stage' / 'framework.fingerprint.json').write_text('{}', encoding='utf-8')
            apk = fixtures.build_apk(ws.root / 'warm.apk')
            sha = fixtures.sha256_hex(apk.read_bytes())

            def fake_dex2oat(cmd, env=None, stdout=None, stderr=None, timeout=None):
                for arg in cmd:
                    if arg.startswith('--oat-file='):
                        Path(arg.split('=', 1)[1]).write_bytes(b'\x7fELF' + bytes(128))
                return type('R', (), {'returncode': 0})()

            with (
                patch('shiraz.aot_cache.ensure_boot_and_framework_aot'),
                patch('shiraz.aot_cache.subprocess.run', side_effect=fake_dex2oat),
            ):
                aot = ensure_app_aot(apk, sha, cache, root=root, host=host)
            self.assertTrue(aot['compiled'])
            self.assertTrue((cache / '.aot.lock').exists())

            warm_list = collect_warm_files(cache, root=root, host=host)
            self.assertTrue(any(p.name.endswith('.odex') for p in warm_list))
            warmer = MemoryWarmer()
            cnt, total = warmer.warm(warm_list)
            self.assertGreater(cnt, 0)
            self.assertGreater(total, 0)
            warmer.release()

            # Full WarmPool SOCK_SEQPACKET READY\n + BE payload + 3 SCM_RIGHTS FDs handoff.
            try:
                host_sock, standby_sock = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
            except OSError:
                host_sock, standby_sock = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            brk_a, brk_b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            out_r, out_w = os.pipe()
            err_r, err_w = os.pipe()
            try:
                standby_sock.sendall(b'READY\n')
                self.assertEqual(host_sock.recv(16), b'READY\n')
                payload = fixtures.encode_warm_pool(
                    data_dir=str(ws.data_home / 'sample.app'),
                    app_lib_dir=str(ws.root / 'app_lib'),
                    cp_apk=str(apk),
                    env_pairs=[
                        ('SHIRAZ_RUNTIME_LOADER', env['SHIRAZ_RUNTIME_LOADER']),
                        ('SHIRAZ_PREPEND_LIBRARY_PATH', env['SHIRAZ_PREPEND_LIBRARY_PATH']),
                    ],
                    prop_pairs=[('shiraz.aot', 'speed')],
                    activity_args=['sample.app.MainActivity', '400', '765'],
                )
                host_sock.sendmsg(
                    [payload],
                    [
                        (
                            socket.SOL_SOCKET,
                            socket.SCM_RIGHTS,
                            array.array('i', [brk_b.fileno(), out_w, err_w]),
                        )
                    ],
                )
                rx_msg, rx_anc, _, _ = standby_sock.recvmsg(8192, socket.CMSG_SPACE(3 * 4))
                rx_fds: list[int] = []
                for lvl, typ, cdata in rx_anc:
                    if lvl == socket.SOL_SOCKET and typ == socket.SCM_RIGHTS:
                        arr = array.array('i')
                        arr.frombytes(cdata[: len(cdata) - (len(cdata) % arr.itemsize)])
                        rx_fds.extend(arr)
                self.assertEqual(len(rx_fds), 3)
                decoded = fixtures.decode_warm_pool(rx_msg)
                self.assertEqual(decoded['cp_apk'], str(apk))
                self.assertEqual(
                    decoded['activity_args'], ['sample.app.MainActivity', '400', '765']
                )
                os.write(rx_fds[1], b'handoff-stdout')
                self.assertEqual(os.read(out_r, 32), b'handoff-stdout')
                os.write(rx_fds[2], b'handoff-stderr')
                self.assertEqual(os.read(err_r, 32), b'handoff-stderr')
                s_dup = socket.fromfd(rx_fds[0], socket.AF_UNIX, socket.SOCK_STREAM)
                try:
                    s_dup.sendall(b'1ZHS-ping')
                    self.assertEqual(brk_a.recv(16), b'1ZHS-ping')
                finally:
                    s_dup.close()
                for fd in rx_fds:
                    os.close(fd)
            finally:
                for fd in (out_r, out_w, err_r, err_w):
                    os.close(fd)
                for s in (host_sock, standby_sock, brk_a, brk_b):
                    s.close()

    @feature(30)
    def test_scenario7_aarch64_cross_compile_and_poco_f1_readiness(self) -> None:
        """Scenario 7: aarch64 ELF64 (EM=183, GLIBC<=2.42) + arm64-v8a + opengles2 + 400x765."""
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform', 'shiraz-apk')
        from shiraz.architecture import native_abi, supports_native_abis
        from shiraz.elf import inspect_elf
        from shiraz.launch_settings import normalize_settings
        from shiraz.nix_env import compute_nix_runtime_defaults

        gcc = shutil.which('aarch64-linux-gnu-gcc')
        readelf = shutil.which('readelf')
        if not gcc or not readelf:
            self.fail('aarch64-linux-gnu-gcc and readelf are required for Scenario 7')

        self.assertEqual(native_abi('aarch64'), 'arm64-v8a')
        self.assertTrue(supports_native_abis(['arm64-v8a', 'armeabi-v7a'], 'aarch64'))

        with fixtures.TempWorkspace() as ws:
            c_src = ws.root / 'poco_probe.c'
            elf_bin = ws.root / 'poco_probe'
            c_src.write_text('#include <stdio.h>\nint main(void){puts("poco");return 0;}\n')
            comp = subprocess.run(
                [gcc, str(c_src), '-o', str(elf_bin)],
                capture_output=True,
                text=True,
                timeout=30.0,
            )
            self.assertEqual(comp.returncode, 0, comp.stderr)
            rep = inspect_elf(elf_bin.read_bytes())
            self.assertEqual(rep['bits'], 64)
            self.assertEqual(rep['machine'], 183)
            self.assertIn('libc.so.6', rep['needed'])
            rv = subprocess.run(
                [readelf, '-V', str(elf_bin)],
                capture_output=True,
                text=True,
                timeout=10.0,
            )
            self.assertEqual(rv.returncode, 0, rv.stderr)
            probe_syms = re.findall(r'GLIBC_\d+\.\d+(?:\.\d+)?', rv.stdout)
            self.assertTrue(probe_syms)
            self.assertFalse(_has_disallowed_glibc(probe_syms))

            nix_info = fixtures.build_mock_nix_tree(ws.root, arch='aarch64')
            with (
                patch('shiraz.nix_env._is_nixos_stub_ld', return_value=True),
                patch(
                    'shiraz.nix_env._live_loader_from_proc_maps',
                    return_value=str(nix_info['loader']),
                ),
                patch('platform.machine', return_value='aarch64'),
            ):
                defaults = compute_nix_runtime_defaults(nix_info['root'])
            self.assertEqual(defaults.get('SHIRAZ_HOST_SDL_RENDER_DRIVER'), 'opengles2')

        mobile_settings = normalize_settings({'width': 400, 'height': 765})
        self.assertEqual(mobile_settings['width'], 400)
        self.assertEqual(mobile_settings['height'], 765)

        # Inspect compiled aarch64 Rust binaries when present on the host.
        target_debug = adapters.RUST_ROOT / 'target' / 'aarch64-unknown-linux-gnu' / 'debug'
        staged = [
            target_debug / name
            for name in ('shiraz-cli', 'shiraz-daemon', 'shiraz-sandbox-exec')
            if (target_debug / name).is_file()
        ]
        for binary in staged:
            hdr = binary.read_bytes()[:20]
            self.assertTrue(hdr.startswith(b'\x7fELF'))
            self.assertEqual(struct.unpack_from('<H', hdr, 18)[0], 183)
            proc = subprocess.run(
                ['readelf', '-V', str(binary)],
                capture_output=True,
                text=True,
                timeout=10.0,
            )
            if proc.returncode == 0:
                syms = re.findall(r'GLIBC_\d+\.\d+(?:\.\d+)?', proc.stdout)
                self.assertFalse(
                    _has_disallowed_glibc(syms),
                    f'{binary.name} requires GLIBC > 2.42: {sorted(set(syms))}',
                )
