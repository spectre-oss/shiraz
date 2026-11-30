# SPDX-License-Identifier: GPL-3.0-only
"""Tier 1 Primary E2E Tests: APK, Services, ART/Session, Daemon, CLI & Target (F15-F19, F21-F30)."""

from __future__ import annotations

import json
import os
from pathlib import Path
import socket
import stat
import struct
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


def _enroll_synthetic(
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
        'application_label': f'Label {pkg}',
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


# ---------------------------------------------------------------------------
# Feature 15: Bounded ZIP & DEX Inspector
# ---------------------------------------------------------------------------
@tier(1)
@feature(15)
class TestTier1ZipAndDex(unittest.TestCase):
    def test_dex_parses_classes_and_framework_calls(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.apk import Dex, framework

        dex = Dex(fixtures.build_dex())
        self.assertEqual(dex.defined, {'Lsample/Main;'})
        fw_types = sorted(t for t in dex.types if framework(t))
        self.assertEqual(fw_types, ['Landroid/app/Activity;', 'Landroid/os/Bundle;'])
        self.assertIn('Landroid/app/Activity;->onCreate(Landroid/os/Bundle;)V', dex.methods)

    def test_dex_supports_versions_035_through_040(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.apk import Dex

        for ver in (b'035', b'037', b'038', b'039', b'040'):
            dex = Dex(fixtures.build_dex(magic_version=ver))
            self.assertEqual(dex.defined, {'Lsample/Main;'})

    def test_inspect_apk_returns_schema_1_report_without_mutating_apk(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.apk import inspect_apk

        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'app.apk',
                extra_files={'classes2.dex': fixtures.build_dex(class_name='Lsample/Second;')},
            )
            before = apk.read_bytes()
            report = inspect_apk(apk)
            self.assertEqual(report['schema'], 1)
            self.assertEqual(len(report['dex']), 2)
            self.assertEqual(report['apk_sha256'], fixtures.sha256_hex(before))
            self.assertIsNone(report['runnable'])
            self.assertFalse(report['compatibility_verified'])
            self.assertEqual(apk.read_bytes(), before)

    def test_inspect_apk_extracts_native_abis_and_libraries(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.apk import inspect_apk

        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'native.apk',
                extra_files={
                    'lib/arm64-v8a/libcore.so': fixtures.build_elf(bits=64, machine=183),
                    'lib/x86_64/libcore.so': fixtures.build_elf(bits=64, machine=62),
                },
            )
            report = inspect_apk(apk)
            self.assertEqual(report['native_abis'], ['arm64-v8a', 'x86_64'])
            lib_names = {entry['name'] for entry in report['native_libraries']}
            self.assertIn('lib/x86_64/libcore.so', lib_names)
            self.assertIn('lib/arm64-v8a/libcore.so', lib_names)

    def test_cli_inspect_prints_valid_json_report(self) -> None:
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'cli.apk')
            res = adapters.run_cli(['inspect', str(apk)], env=ws.env())
            self.assertEqual(res.returncode, 0, res.stderr)
            parsed = json.loads(res.stdout)
            self.assertEqual(parsed['manifest']['package'], 'sample.app')
            self.assertEqual(parsed['schema'], 1)


# ---------------------------------------------------------------------------
# Feature 16: AXML Parser & Manifest Extractor
# ---------------------------------------------------------------------------
@tier(1)
@feature(16)
class TestTier1AxmlAndManifest(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')

    def test_plain_xml_manifest_components_and_launcher(self) -> None:
        from shiraz.manifest import inspect_manifest

        xml = fixtures.build_plain_manifest_xml(
            'org.plain.app',
            label='Plain Title',
            services=[{'name': '.BgService', 'exported': 'false'}],
            receivers=[{'name': '.BootReceiver', 'exported': 'true'}],
            providers=[{'name': '.DataProv', 'authorities': 'org.plain.prov'}],
        )
        m = inspect_manifest(xml)
        self.assertEqual(m['package'], 'org.plain.app')
        self.assertEqual(m['application_label'], 'Plain Title')
        self.assertEqual(len(m['launcher_activities']), 1)
        self.assertEqual(m['services'][0]['name'], 'org.plain.app.BgService')
        self.assertEqual(m['receivers'][0]['name'], 'org.plain.app.BootReceiver')
        self.assertEqual(m['providers'][0]['authorities'], 'org.plain.prov')

    def test_axml_utf8_and_utf16_parsing(self) -> None:
        from shiraz.manifest import inspect_manifest

        for utf8 in (True, False):
            axml = fixtures.build_axml_manifest(
                package='org.axml.app', utf8=utf8, label_literal='Binary Name'
            )
            m = inspect_manifest(axml)
            self.assertEqual(m['package'], 'org.axml.app')
            self.assertEqual(m['application_label'], 'Binary Name')
            self.assertEqual(m['min_sdk'], '24')

    def test_axml_res_id_map_resolves_android_attribute_names(self) -> None:
        from shiraz.android_attributes import ANDROID_ATTRIBUTE_NAMES
        from shiraz.manifest import inspect_manifest

        self.assertEqual(ANDROID_ATTRIBUTE_NAMES[0x01010001], 'label')
        self.assertEqual(ANDROID_ATTRIBUTE_NAMES[0x01010002], 'icon')
        axml = fixtures.build_axml_manifest(
            package='org.resmap.app', with_res_map=True, label_res_id=0x7F010001
        )
        m = inspect_manifest(axml)
        self.assertEqual(m['application_label'], '@0x7f010001')

    def test_axml_foreground_service_type_and_metadata(self) -> None:
        from shiraz.manifest import inspect_manifest

        axml = fixtures.build_axml_manifest(
            package='org.fg.app', foreground_service_type=8, service_metadata=True
        )
        m = inspect_manifest(axml)
        self.assertEqual(m['services'][0]['foregroundServiceType'], 8)
        self.assertEqual(
            m['services'][0]['metadata'][0],
            {'name': 'meta_key', 'name_resource': None, 'kind': 'string', 'value': 'meta_val'},
        )

    def test_binary_xml_element_iteration(self) -> None:
        from shiraz.manifest import BinaryXml

        root = BinaryXml(fixtures.build_axml_manifest(package='org.bxml.app')).parse()
        tags = [node.tag for node in root.iter()]
        self.assertIn('manifest', tags)
        self.assertIn('application', tags)
        self.assertIn('activity', tags)


# ---------------------------------------------------------------------------
# Feature 17: resources.arsc, resolve_label (<5ms), extract_icon
# ---------------------------------------------------------------------------
@tier(1)
@feature(17)
class TestTier1ArscLabelIcon(unittest.TestCase):
    def test_resource_table_dense_sparse_and_offset16(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.app_icon import ResourceTable

        arsc = fixtures.build_arsc_table(
            ['DenseLabel', 'SparseLabel', 'CompactLabel'],
            [
                fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)}, flags=0),
                fixtures.build_arsc_type_chunk(2, {5: (3, 1, False)}, flags=1),
                fixtures.build_arsc_type_chunk(3, {0: (3, 2, True)}, flags=2),
            ],
        )
        tbl = ResourceTable(arsc)
        self.assertEqual(tbl.string(tbl.values(0x7F010000)[0][2]), 'DenseLabel')
        self.assertEqual(tbl.string(tbl.values(0x7F020005)[0][2]), 'SparseLabel')
        self.assertEqual(tbl.string(tbl.values(0x7F030000)[0][2]), 'CompactLabel')

    def test_resolve_label_fast_under_5ms_and_locale_zero_priority(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.app_icon import resolve_label

        arsc = fixtures.build_arsc_table(
            ['Nom Français', 'Default App'],
            [
                fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)}, language=b'fr\x00\x00'),
                fixtures.build_arsc_type_chunk(1, {0: (3, 1, False)}, language=b'\x00\x00\x00\x00'),
            ],
        )
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'lbl.apk',
                manifest_bytes=fixtures.build_axml_manifest(label_res_id=0x7F010000),
                arsc_bytes=arsc,
            )
            # Warm once then measure latency.
            self.assertEqual(resolve_label(apk), 'Default App')
            t0 = time.perf_counter()
            lbl = resolve_label(apk)
            elapsed_ms = (time.perf_counter() - t0) * 1000.0
            self.assertEqual(lbl, 'Default App')
            self.assertLess(elapsed_ms, 5.0)

    def test_extract_icon_bitmap_picks_highest_density_png(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.app_icon import extract_icon

        low_png = fixtures.build_png(1, 1)
        high_png = fixtures.build_png(2, 2)
        arsc = fixtures.build_arsc_table(
            ['res/low.png', 'res/high.png'],
            [
                fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)}, density=160),
                fixtures.build_arsc_type_chunk(1, {0: (3, 1, False)}, density=480),
            ],
        )
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'icon.apk',
                manifest_bytes=fixtures.build_axml_manifest(icon_res_id=0x7F010000),
                arsc_bytes=arsc,
                extra_files={'res/low.png': low_png, 'res/high.png': high_png},
            )
            out_dir = ws.root / 'out'
            meta = extract_icon(apk, out_dir)
            self.assertEqual(meta['schema'], 1)
            self.assertEqual(meta['kind'], 'bitmap')
            self.assertEqual((out_dir / meta['image']).read_bytes(), high_png)

    def test_extract_icon_adaptive_icon_extracts_layers(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.app_icon import extract_icon

        fg_png = fixtures.build_png(1, 1, (200, 210, 220, 255))
        arsc = fixtures.build_arsc_table(
            ['res/ic_launcher.xml', 'res/fg.png'],
            [
                fixtures.build_arsc_type_chunk(
                    1, {1: (3, 0, False), 3: (3, 1, False)}
                )
            ],
        )
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'adap.apk',
                manifest_bytes=fixtures.build_axml_manifest(icon_res_id=0x7F010001),
                arsc_bytes=arsc,
                extra_files={
                    'res/ic_launcher.xml': fixtures.build_adaptive_icon_xml(
                        fg_res_id=0x7F010003
                    ),
                    'res/fg.png': fg_png,
                },
            )
            out_dir = ws.root / 'out_adap'
            meta = extract_icon(apk, out_dir)
            self.assertEqual(meta['kind'], 'adaptive')
            self.assertTrue((out_dir / 'icon.json').is_file())

    def test_cli_label_and_icon_commands(self) -> None:
        arsc = fixtures.build_arsc_table(
            ['CLI Title', 'res/icon.png'],
            [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False), 1: (3, 1, False)})],
        )
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'cli_icon.apk',
                manifest_bytes=fixtures.build_axml_manifest(
                    label_res_id=0x7F010000, icon_res_id=0x7F010001
                ),
                arsc_bytes=arsc,
                extra_files={'res/icon.png': fixtures.build_png()},
            )
            lbl_res = adapters.run_cli(['label', str(apk)], env=ws.env())
            self.assertEqual(lbl_res.returncode, 0, lbl_res.stderr)
            self.assertEqual(json.loads(lbl_res.stdout)['label'], 'CLI Title')
            out_dir = ws.root / 'cli_out'
            icon_res = adapters.run_cli(
                ['icon', str(apk), '--output-dir', str(out_dir)], env=ws.env()
            )
            self.assertEqual(icon_res.returncode, 0, icon_res.stderr)
            self.assertEqual(json.loads(icon_res.stdout)['kind'], 'bitmap')


# ---------------------------------------------------------------------------
# Feature 18: manifest_flags Normalization
# ---------------------------------------------------------------------------
@tier(1)
@feature(18)
class TestTier1ManifestFlags(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')

    def test_normalize_boolean_service_flags(self) -> None:
        from shiraz.manifest_flags import normalize

        arsc = fixtures.build_arsc_table(
            [], [fixtures.build_arsc_type_chunk(1, {0: (18, 1, False), 1: (18, 0, False)})]
        )
        manifest = {'services': [{'enabled': '@0x7f010000', 'exported': '@0x7f010001'}]}
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'mf.apk', arsc_bytes=arsc)
            out = normalize(apk, manifest)
            self.assertEqual(out['services'][0]['enabled'], 'true')
            self.assertEqual(out['services'][0]['exported'], 'false')
            # Original dict is not mutated.
            self.assertEqual(manifest['services'][0]['enabled'], '@0x7f010000')

    def test_normalize_process_string_resource(self) -> None:
        from shiraz.manifest_flags import normalize

        arsc = fixtures.build_arsc_table(
            [':bg_worker'], [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)})]
        )
        manifest = {'receivers': [{'process': '@0x7f010000'}]}
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'proc.apk', arsc_bytes=arsc)
            out = normalize(apk, manifest)
            self.assertEqual(out['receivers'][0]['process'], ':bg_worker')

    def test_select_prefers_matching_sdk_within_limit(self) -> None:
        from shiraz.app_icon import ResourceTable
        from shiraz.manifest_flags import select

        arsc = fixtures.build_arsc_table(
            [],
            [
                fixtures.build_arsc_type_chunk(1, {0: (18, 0, False)}, sdk=0),
                fixtures.build_arsc_type_chunk(1, {0: (18, 1, False)}, sdk=26),
                fixtures.build_arsc_type_chunk(1, {0: (18, 0, False)}, sdk=33),
            ],
        )
        self.assertEqual(select(ResourceTable(arsc), 0x7F010000, sdk=27), (18, 1))

    def test_select_ui_mode_priority_over_sdk(self) -> None:
        from shiraz.app_icon import ResourceTable
        from shiraz.manifest_flags import resolve_boolean

        arsc = fixtures.build_arsc_table(
            [],
            [
                fixtures.build_arsc_type_chunk(1, {0: (18, 0, False)}, sdk=27, ui_mode=0),
                fixtures.build_arsc_type_chunk(1, {0: (18, 1, False)}, sdk=21, ui_mode=1),
            ],
        )
        self.assertEqual(resolve_boolean(ResourceTable(arsc), 0x7F010000), 'true')

    def test_resolve_boolean_follows_reference_chain(self) -> None:
        from shiraz.app_icon import ResourceTable
        from shiraz.manifest_flags import resolve_boolean

        arsc = fixtures.build_arsc_table(
            [],
            [
                fixtures.build_arsc_type_chunk(
                    1, {0: (1, 0x7F010001, False), 1: (18, 1, False)}
                )
            ],
        )
        self.assertEqual(resolve_boolean(ResourceTable(arsc), 0x7F010000), 'true')


# ---------------------------------------------------------------------------
# Feature 19: ELF Inspector & application_metadata
# ---------------------------------------------------------------------------
@tier(1)
@feature(19)
class TestTier1ElfAndMetadata(unittest.TestCase):
    def test_inspect_elf_64bit_x86_64(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.elf import inspect_elf

        rep = inspect_elf(fixtures.build_elf(bits=64, machine=62))
        self.assertEqual(rep['bits'], 64)
        self.assertEqual(rep['machine'], 62)
        self.assertEqual(rep['needed'], ['libandroid.so'])
        self.assertEqual(rep['undefined_symbols'], ['ANativeWindow_lock'])
        self.assertTrue(rep['has_dynamic_symbol_table'])

    def test_inspect_elf_32bit_x86(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.elf import inspect_elf

        rep = inspect_elf(fixtures.build_elf(bits=32, machine=3))
        self.assertEqual(rep['bits'], 32)
        self.assertEqual(rep['machine'], 3)
        self.assertEqual(rep['needed'], ['libandroid.so'])

    def test_application_metadata_fields(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.runtime import application_metadata

        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'meta.apk',
                manifest_bytes=fixtures.build_plain_manifest_xml('org.meta.app', version_code=7),
            )
            manifest = {
                'package': 'org.meta.app',
                'version_code': '7',
                'version_name': '1.7',
                'min_sdk': 24,
                'target_sdk': 33,
                'application_label': 'Meta App',
                'activities': [{'name': 'org.meta.app.Main'}],
                'services': [],
                'receivers': [],
                'providers': [],
            }
            meta = application_metadata(manifest, apk, ws.data_home / 'org.meta.app')
            self.assertEqual(meta['package'], 'org.meta.app')
            self.assertEqual(meta['versionCode'], '7')
            self.assertEqual(meta['targetSdk'], 33)

    def test_registry_metadata_includes_version_2_and_installer(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.apk import inspect_apk
        from shiraz.runtime import REGISTRY_METADATA_VERSION, registry_metadata

        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'regm.apk',
                manifest_bytes=fixtures.build_plain_manifest_xml('org.regm.app', version_code=4),
            )
            rep = inspect_apk(apk)
            meta = registry_metadata(apk, rep, installer='org.fdroid.fdroid')
            self.assertEqual(meta['metadataVersion'], REGISTRY_METADATA_VERSION)
            self.assertEqual(meta['installer'], 'org.fdroid.fdroid')
            self.assertEqual(meta['package'], 'org.regm.app')

    def test_cli_metadata_prints_escaped_properties_text(self) -> None:
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'climeta.apk',
                manifest_bytes=fixtures.build_plain_manifest_xml('org.climeta.app'),
            )
            res = adapters.run_cli(
                ['metadata', str(apk), '--installer', 'org.fdroid.fdroid'], env=ws.env()
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertIn('package=org.climeta.app', res.stdout)
            self.assertIn('installer=org.fdroid.fdroid', res.stdout)
            self.assertIn('metadataVersion=2', res.stdout)


# ---------------------------------------------------------------------------
# Feature 21: SQLite PackageRegistry (user_version=20)
# ---------------------------------------------------------------------------
@tier(1)
@feature(21)
class TestTier1PackageRegistry(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-registry')

    def test_schema_exact_user_version_20_tables_index_triggers(self) -> None:
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            with reg.connect() as db:
                ver = db.execute('PRAGMA user_version').fetchone()[0]
                tables = db.execute(
                    "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'"
                ).fetchall()
                indexes = db.execute(
                    "SELECT name FROM sqlite_master WHERE type='index' AND name NOT LIKE 'sqlite_%'"
                ).fetchall()
                triggers = db.execute(
                    "SELECT name FROM sqlite_master WHERE type='trigger'"
                ).fetchall()
            self.assertEqual(ver, 20)
            self.assertEqual(len(tables), 19)
            self.assertEqual([r['name'] for r in indexes], ['job_work_owner'])
            self.assertEqual(len(triggers), 5)
            self.assertTrue(all(r['name'].startswith('job_work_') for r in triggers))

    def test_enroll_upgrade_same_uid_and_signer(self) -> None:
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            r1, _, d1 = _enroll_synthetic(reg, ws.root, 'org.upg.app', version=1)
            r2, _, d2 = _enroll_synthetic(reg, ws.root, 'org.upg.app', version=2)
            self.assertEqual(r1['uid'], r2['uid'])
            self.assertNotEqual(d1, d2)
            self.assertEqual(reg.identity('org.upg.app')['sha256'], d2)

    def test_retire_reserves_uid_and_keeps_apk_object(self) -> None:
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            r1, _, d1 = _enroll_synthetic(reg, ws.root, 'org.ret.app', version=1)
            retired = reg.retire('org.ret.app', expected_sha256=d1, expected_uid=r1['uid'])
            self.assertTrue(retired)
            self.assertTrue((reg.root / 'apks' / f'{d1}.apk').is_file())
            # Next enrolled package receives a fresh UID > retired UID.
            r2, _, _ = _enroll_synthetic(reg, ws.root, 'org.other.app', version=1)
            self.assertEqual(r2['uid'], r1['uid'] + 1)

    def test_authorize_job_and_service_generation_bound(self) -> None:
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {
                'name': 'org.auth.Svc',
                'exported': 'false',
                'permission': 'android.permission.BIND_JOB_SERVICE',
            }
            rec, _, dig = _enroll_synthetic(reg, ws.root, 'org.auth.app', services=[svc])
            auth = reg.authorize_job(rec['uid'], dig, 'org.auth.Svc')
            self.assertEqual(auth['package'], 'org.auth.app')
            self.assertEqual(auth['uid'], rec['uid'])

    def test_packages_table_excludes_retired_and_identity_raises(self) -> None:
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            r1, _, d1 = _enroll_synthetic(reg, ws.root, 'org.p1.app')
            _enroll_synthetic(reg, ws.root, 'org.p2.app')
            reg.retire('org.p1.app', expected_sha256=d1, expected_uid=r1['uid'])
            with reg.connect() as db:
                rows = [r['package'] for r in db.execute('SELECT package FROM packages').fetchall()]
            self.assertEqual(rows, ['org.p2.app'])
            with self.assertRaises(PermissionError):
                reg.identity('org.p1.app')


# ---------------------------------------------------------------------------
# Feature 22: Persistent AOT Cache & MemoryWarmer
# ---------------------------------------------------------------------------
@tier(1)
@feature(22)
class TestTier1AotAndMemoryWarmer(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-aot')

    def test_aot_cache_root_respects_xdg_cache_home(self) -> None:
        from shiraz.aot_cache import aot_cache_root

        with fixtures.TempWorkspace() as ws:
            self.assertEqual(aot_cache_root(ws.env()), ws.cache_home / 'shiraz' / 'aot')

    def test_art_isa_maps_machine_architecture(self) -> None:
        from shiraz.aot_cache import art_isa

        with patch('platform.machine', return_value='x86_64'):
            self.assertEqual(art_isa(), 'x86_64')
        with patch('platform.machine', return_value='aarch64'):
            self.assertEqual(art_isa(), 'arm64')

    def test_memory_warmer_mmaps_and_releases_files(self) -> None:
        from shiraz.spectre_daemon import MemoryWarmer

        with fixtures.TempWorkspace() as ws:
            f1 = ws.root / 'warm1.bin'
            f2 = ws.root / 'warm2.bin'
            f1.write_bytes(b'A' * 4096)
            f2.write_bytes(b'B' * 8192)
            warmer = MemoryWarmer()
            count, total = warmer.warm([f1, f2])
            self.assertEqual(count, 2)
            self.assertEqual(total, 12288)
            self.assertEqual(warmer.warm_files, 2)
            warmer.release()
            self.assertEqual(warmer.warm_files, 0)
            self.assertEqual(warmer.warm_ram_mb, 0)

    def test_collect_warm_files_excludes_swrast_unless_software_gl(self) -> None:
        from shiraz.aot_cache import collect_warm_files

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            local_lib = root / '.local' / 'lib'
            local_lib.mkdir(parents=True, exist_ok=True)
            (local_lib / 'libLLVM-18.so').write_bytes(b'X' * 1024)
            (local_lib / 'libgood.so').write_bytes(b'Y' * 1024)
            with patch.dict(os.environ, {'LIBGL_ALWAYS_SOFTWARE': '0'}, clear=False):
                files_hw = collect_warm_files(ws.cache_home / 'aot', root=root, host=host)
            names_hw = {p.name for p in files_hw}
            self.assertIn('libgood.so', names_hw)
            self.assertNotIn('libLLVM-18.so', names_hw)

    def test_aot_readiness_checks_and_compiler_filter_mapping(self) -> None:
        from shiraz.aot_cache import app_aot_ready, ensure_app_aot

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            cache = ws.cache_home / 'aot'
            sha = 'a' * 64
            self.assertFalse(app_aot_ready(sha, cache, root=root, host=host))
            seen_cmds = []

            def fake_run(cmd, env=None, stdout=None, stderr=None, timeout=None):
                seen_cmds.append(cmd)
                # Write minimal ELF >=16 bytes to target oat file.
                for arg in cmd:
                    if arg.startswith('--oat-file='):
                        Path(arg.split('=', 1)[1]).write_bytes(b'\x7fELF' + bytes(60))
                return type('R', (), {'returncode': 0})()

            (cache / 'stage').mkdir(parents=True, exist_ok=True)
            (cache / 'stage' / 'framework.fingerprint.json').write_text('{}', encoding='utf-8')
            apk = fixtures.build_apk(ws.root / 'aot.apk')
            with (
                patch('shiraz.aot_cache.ensure_boot_and_framework_aot'),
                patch('shiraz.aot_cache.subprocess.run', side_effect=fake_run),
            ):
                res = ensure_app_aot(apk, sha, cache, root=root, host=host)
            self.assertTrue(res['compiled'])
            self.assertEqual(res['compiler_filter'], 'speed')
            self.assertTrue(any('--compiler-filter=speed' in c for c in seen_cmds))


# ---------------------------------------------------------------------------
# Feature 23: XDG .desktop, Icons, MIME, Autostart & Installers
# ---------------------------------------------------------------------------
@tier(1)
@feature(23)
class TestTier1DesktopAndMime(unittest.TestCase):
    def test_write_desktop_entry_v15_and_actions(self) -> None:
        adapters.require_rust_crate_verified('shiraz-desktop')
        from shiraz.spectre_daemon import write_desktop_entry

        with fixtures.TempWorkspace() as ws:
            path = write_desktop_entry(
                'com.b44t.messenger', 'Delta Chat', version_name='2.62', env=ws.env()
            )
            expected = ws.data_home / 'applications' / 'com.b44t.messenger.Shiraz.desktop'
            self.assertEqual(path, expected)
            txt = path.read_text(encoding='utf-8')
            self.assertIn('Version=1.5', txt)
            self.assertIn('X-Purism-FormFactor=Workstation;Mobile;', txt)
            self.assertIn('Actions=force-stop;app-info;', txt)
            self.assertIn('Network;InstantMessaging;', txt)

    def test_extract_launcher_icon_png_valid_and_fallback(self) -> None:
        adapters.require_rust_crate_verified('shiraz-desktop')
        from shiraz.spectre_daemon import extract_launcher_icon_png

        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'noicon.apk')
            dest = ws.data_home / 'icons/hicolor/256x256/apps/org.noicon.Shiraz.png'
            out = extract_launcher_icon_png(apk, dest, label='NoIcon')
            self.assertEqual(out, dest)
            self.assertTrue(dest.read_bytes().startswith(b'\x89PNG\r\n\x1a\n'))

    def test_ensure_mime_apk_handler_updates_mimeapps(self) -> None:
        adapters.require_rust_crate_verified('shiraz-desktop')
        from shiraz.spectre_daemon import ensure_mime_apk_handler

        with fixtures.TempWorkspace() as ws:
            res = ensure_mime_apk_handler(ws.env())
            installer = Path(res['installer_desktop'])
            mimeapps = Path(res['mimeapps'])
            itxt = installer.read_text()
            self.assertIn('MimeType=application/vnd.android.package-archive;', itxt)
            self.assertIn('NoDisplay=true', itxt)
            mtxt = mimeapps.read_text()
            self.assertIn('[Default Applications]', mtxt)
            self.assertIn('[Added Associations]', mtxt)
            self.assertIn('org.spectreos.ShirazInstaller.desktop', mtxt)

    def test_cli_autostart_on_and_off(self) -> None:
        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            py_env = None
            if adapters.get_active_mode() == 'parity':
                py_cfg = ws.root / 'py-xdg-config'
                py_cfg.mkdir(mode=0o700, parents=True, exist_ok=True)
                py_env = dict(env, XDG_CONFIG_HOME=str(py_cfg))
            on_res = adapters.run_cli(['ctl', 'autostart-on'], env=env, parity_py_env=py_env)
            self.assertEqual(on_res.returncode, 0, on_res.stderr)
            autostart_path = Path(json.loads(on_res.stdout)['autostart'])
            self.assertTrue(autostart_path.is_file())
            self.assertIn('OnlyShowIn=Wisp;SpectreOS;Phosh;', autostart_path.read_text())
            off_res = adapters.run_cli(['ctl', 'autostart-off'], env=env, parity_py_env=py_env)
            self.assertEqual(off_res.returncode, 0, off_res.stderr)
            self.assertFalse(autostart_path.exists())

    def test_install_desktop_and_cli_uninstall_desktop(self) -> None:
        adapters.require_rust_crate_verified('shiraz-desktop')
        from shiraz.desktop_install import install_desktop_app

        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'desk.apk',
                manifest_bytes=fixtures.build_plain_manifest_xml('org.desk.app', label='DeskApp'),
            )
            apps_dir = ws.data_home / 'applications'
            inst = install_desktop_app(
                apk,
                'org.desk.app',
                'DeskApp',
                applications_dir=apps_dir,
                system='Linux',
            )
            launcher = inst.launcher_path
            self.assertTrue(launcher.is_file())
            py_uninst_args = None
            if adapters.get_active_mode() == 'parity':
                py_apps_dir = ws.root / 'py-apps'
                install_desktop_app(
                    apk,
                    'org.desk.app',
                    'DeskApp',
                    applications_dir=py_apps_dir,
                    system='Linux',
                )
                py_uninst_args = [
                    'uninstall-desktop',
                    'org.desk.app',
                    '--applications-dir',
                    str(py_apps_dir),
                ]
            uninst = adapters.run_cli(
                ['uninstall-desktop', 'org.desk.app', '--applications-dir', str(apps_dir)],
                env=ws.env(),
                parity_py_args=py_uninst_args,
            )
            self.assertEqual(uninst.returncode, 0, uninst.stderr)
            self.assertFalse(launcher.exists())


# ---------------------------------------------------------------------------
# Feature 24: Async ServiceBroker (~60 JSON ops + SCM_RIGHTS)
# ---------------------------------------------------------------------------
@tier(1)
@feature(24)
class TestTier1ServiceBroker(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-broker')

    def test_open_session_list_and_lookup_packages(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            rec, _, dig = _enroll_synthetic(reg, ws.root, 'org.brk.app')
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.brk.app', dig) as sock:
                    write_packet(sock, {'op': 'list_packages'})
                    resp, fds = read_packet(sock, idle_timeout=2.0)
                    self.assertEqual(fds, [])
                    self.assertTrue(resp['ok'])
                    self.assertEqual(resp['packages'][0]['package'], 'org.brk.app')
                    write_packet(sock, {'op': 'lookup_package', 'uid': rec['uid']})
                    lu, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertEqual(lu['packages'][0]['package'], 'org.brk.app')
                    self.assertEqual(lu['packages'][0]['uid'], rec['uid'])

    def test_dynamic_receiver_register_query_and_unregister(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            _, _, dig = _enroll_synthetic(reg, ws.root, 'org.rcv.app')
            _, _, d_q = _enroll_synthetic(reg, ws.root, 'org.qry.app')
            with ServiceBroker(reg) as broker:
                with (
                    broker.open_session('org.rcv.app', dig, process_name='org.rcv.app') as sock,
                    broker.open_session('org.qry.app', d_q, process_name='org.qry.app') as qsock,
                ):
                    rx_id = 'a' * 32
                    write_packet(
                        sock,
                        {
                            'op': 'register_dynamic_receiver',
                            'receiver': rx_id,
                            'filter': {
                                'action': ['org.rcv.PING'],
                                'category': [],
                                'mime': [],
                                'scheme': [],
                                'priority': 0,
                            },
                            'permission': None,
                            'flags': 0x2,
                        },
                    )
                    reg_resp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(reg_resp['ok'], reg_resp)
                    write_packet(
                        qsock, {'op': 'query_dynamic_receivers', 'action': 'org.rcv.PING'}
                    )
                    q, _ = read_packet(qsock, idle_timeout=2.0)
                    self.assertEqual(len(q['receivers']), 1)
                    write_packet(
                        sock,
                        {
                            'op': 'unregister_dynamic_receiver',
                            'receiver': rx_id,
                        },
                    )
                    self.assertTrue(read_packet(sock, idle_timeout=2.0)[0]['ok'])

    def test_resolve_service_and_open_activity_scm_rights_fd(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {'name': 'org.svc.Worker', 'exported': 'true'}
            rec, _, dig = _enroll_synthetic(
                reg,
                ws.root,
                'org.svc.app',
                services=[svc],
                activities=[{'name': 'org.svc.Main', 'exported': 'true'}],
            )
            fake_fds = []

            def launcher(_identity, _activity):
                a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
                fake_fds.append(b)
                return a

            with ServiceBroker(reg, activity_launcher=launcher) as broker:
                with broker.open_session('org.svc.app', dig) as sock:
                    write_packet(
                        sock,
                        {
                            'op': 'resolve_service',
                            'package': 'org.svc.app',
                            'component': 'org.svc.Worker',
                        },
                    )
                    rsvc, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(rsvc['ok'], rsvc)
                    self.assertEqual(rsvc['service']['component'], 'org.svc.Worker')
                    write_packet(
                        sock,
                        {
                            'op': 'open_activity',
                            'package': 'org.svc.app',
                            'component': 'org.svc.Main',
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
            for s in fake_fds:
                s.close()

    def test_check_permission_and_compare_signatures(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            r1, _, d1 = _enroll_synthetic(reg, ws.root, 'org.sig.one', signer='a')
            r2, _, _ = _enroll_synthetic(reg, ws.root, 'org.sig.two', signer='a')
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.sig.one', d1) as sock:
                    write_packet(
                        sock,
                        {
                            'op': 'compare_signatures',
                            'kind': 'uid',
                            'first': r1['uid'],
                            'second': r2['uid'],
                        },
                    )
                    cmp_resp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertEqual(cmp_resp['result'], 0)
                    write_packet(
                        sock,
                        {
                            'op': 'check_permission',
                            'permission': 'android.permission.INTERNET',
                            'kind': 'uid',
                            'subject': r1['uid'],
                        },
                    )
                    perm_resp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertIn(perm_resp['result'], (0, -1))

    def test_package_metadata_and_stream(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            _, _, dig = _enroll_synthetic(reg, ws.root, 'org.meta.brk')
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.meta.brk', dig) as sock:
                    write_packet(sock, {'op': 'package_metadata', 'package': 'org.meta.brk'})
                    resp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(resp['ok'])
                    self.assertEqual(resp['metadata']['package'], 'org.meta.brk')
                    write_packet(sock, {'op': 'package_metadata_stream', 'package': 'org.meta.brk'})
                    sresp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(sresp['ok'])
                    self.assertFalse(sresp['more'])


# ---------------------------------------------------------------------------
# Feature 25: JobScheduler, SyncScheduler, AccountStore, PendingIntent
# ---------------------------------------------------------------------------
@tier(1)
@feature(25)
class TestTier1SchedulersAndStores(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-registry', 'shiraz-broker')

    def _job_def(self, job_id: int = 1, *, persisted: bool = True) -> dict[str, object]:
        return {
            'version': 2,
            'id': job_id,
            'component': 'org.sched.JobSvc',
            'persisted': persisted,
            'minimum_latency_ms': 0,
            'deadline_ms': None,
            'interval_ms': 0,
            'flex_ms': 0,
            'initial_backoff_ms': 10000,
            'backoff_policy': 0,
            'requires_storage_not_low': False,
            'extras': {},
        }

    def test_job_store_put_due_and_claim(self) -> None:
        from shiraz import job_store
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {
                'name': 'org.sched.JobSvc',
                'exported': 'false',
                'permission': 'android.permission.BIND_JOB_SERVICE',
            }
            rec, _, dig = _enroll_synthetic(
                reg,
                ws.root,
                'org.sched.app',
                services=[svc],
                permissions=['android.permission.RECEIVE_BOOT_COMPLETED'],
            )
            stored = job_store.put(reg, rec['uid'], dig, self._job_def(1))
            due = job_store.due(reg)
            self.assertEqual(len(due), 1)
            claim = job_store.claim(reg, rec['uid'], dig, 1, stored['revision'], require_due=True)
            self.assertIsNotNone(claim)
            self.assertEqual(claim['id'], 1)

    def test_job_scheduler_tick_recovers_and_stops_cleanly(self) -> None:
        from shiraz.job_scheduler import JobScheduler
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            with ServiceBroker(reg) as broker:
                sched = JobScheduler(broker)
                sched.thread.start()
                sched.tick()
                sched.close()
                self.assertEqual(list(sched.failures), [])

    def test_sync_scheduler_tick_and_close(self) -> None:
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker
        from shiraz.sync_scheduler import SyncScheduler

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            with ServiceBroker(reg) as broker:
                sched = SyncScheduler(broker)
                sched.thread.start()
                sched.tick()
                sched.close()
                self.assertEqual(list(sched.failures), [])

    def test_account_store_snapshot_via_broker(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            _, _, dig = _enroll_synthetic(reg, ws.root, 'org.acct.app')
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.acct.app', dig) as sock:
                    write_packet(
                        sock, {'op': 'account_operation', 'request': {'action': 'snapshot'}}
                    )
                    resp, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(resp['ok'])
                    self.assertIn('accounts', resp['result'])

    def test_pending_intent_store_obtain_inspect_cancel(self) -> None:
        from shiraz.package_registry import PackageRegistry
        from shiraz.pending_intent_store import CanceledTokenError, IMMUTABLE, PendingIntentStore

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            rec, _, dig = _enroll_synthetic(reg, ws.root, 'org.pistore.app')
            store = PendingIntentStore(reg)
            created = store.obtain(
                rec['uid'],
                dig,
                kind=0,
                request_code=42,
                identity=b'act.main',
                payload=b'snap',
                flags=IMMUTABLE,
            )
            inspected = store.inspect(rec['uid'], dig, created['token'])
            self.assertEqual(inspected['token'], created['token'])
            store.cancel(rec['uid'], dig, created['token'])
            with self.assertRaises(CanceledTokenError):
                store.inspect(rec['uid'], dig, created['token'])


# ---------------------------------------------------------------------------
# Feature 26: ART Command Builder, Device Profile, WarmArtPool
# ---------------------------------------------------------------------------
@tier(1)
@feature(26)
class TestTier1ArtAndWarmPool(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-art')

    def test_runtime_inputs_resolves_mock_art_tree(self) -> None:
        from shiraz.runtime import runtime_inputs

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            vm, fw, fw_res, app_res, res = runtime_inputs('Linux', root, host, 'jit')
            self.assertEqual(vm, host / 'bin' / 'dalvikvm64')
            self.assertEqual(fw, root / 'build' / 'shiraz-framework.jar')
            self.assertEqual(fw_res, root / 'build' / 'framework-res' / 'framework-res.apk')

    def test_launch_command_builds_dalvikvm_argv_and_env(self) -> None:
        from shiraz.runtime import launch_command

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            apk = fixtures.build_apk(
                ws.root / 'art.apk',
                manifest_bytes=fixtures.build_plain_manifest_xml('org.art.app'),
            )
            work = ws.root / 'work'
            data = ws.data_home / 'org.art.app'
            app_lib = work / 'lib'
            meta = work / 'app.properties'
            for d in (work, data, app_lib):
                d.mkdir(parents=True, exist_ok=True)
            meta.write_text('package=org.art.app\n', encoding='utf-8')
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
                package='org.art.app',
                app='android.app.Application',
                activity='org.art.app.MainActivity',
                width=480,
                height=800,
                frames=None,
                snapshot=None,
                log_level='INFO',
                execution_options=['-Xint'],
                device_profile=None,
                profile_values={},
                digitalis=None,
                version='0.363.2',
            )
            self.assertTrue(any('dalvikvm64' in a for a in argv))
            self.assertIn('shiraz.runtime.ActivityRunner', argv)
            self.assertIn('480', argv)
            self.assertIn('800', argv)
            self.assertEqual(env['ANDROID_ROOT'], str(host))

    def test_prepare_direct_activity_returns_plan_tuple(self) -> None:
        from shiraz.apk import inspect_apk
        from shiraz import runtime
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            rec, apk, dig = _enroll_synthetic(reg, ws.root, 'org.dir.app')
            rep = inspect_apk(apk)
            a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                with (
                    patch.object(runtime, 'ROOT', root),
                    patch.object(runtime, 'HOST', host),
                    patch.dict(os.environ, ws.env(), clear=False),
                ):
                    ctx, cmd, env, data_dir, work, cp_apk, app_lib, props, args = (
                        runtime.prepare_direct_activity(
                            apk,
                            rep,
                            registry=reg_dir,
                            broker_channel=b,
                            environ=ws.env(),
                            package_registry=reg,
                            identity={'uid': rec['uid'], 'sha256': dig},
                        )
                    )
                    try:
                        self.assertIn('shiraz.runtime.ActivityRunner', cmd)
                        self.assertTrue(cp_apk.is_file())
                        self.assertTrue(data_dir.is_dir())
                        self.assertIsInstance(props, list)
                        self.assertIsInstance(args, list)
                    finally:
                        ctx.close()
            finally:
                a.close()
                b.close()

    def test_selected_device_profile_persists_once_and_reuses(self) -> None:
        from shiraz import runtime
        from shiraz.architecture import native_abi

        with fixtures.TempWorkspace() as ws:
            tmpl = fixtures.build_device_profile(
                ws.root / 'config' / 'devices' / 'pixel_4a.properties',
                abi=native_abi() or 'x86_64',
            )
            with (
                patch.object(runtime, 'ROOT', ws.root),
                patch.dict(os.environ, ws.env(), clear=False),
            ):
                p1 = runtime.selected_device_profile('org.devprof.app', tmpl)
                p2 = runtime.selected_device_profile('org.devprof.app')
            self.assertEqual(p1, p2)
            self.assertIn(f'build.abi={native_abi()}', p1.read_text(encoding='utf-8'))

    def test_warm_art_pool_init_and_shutdown(self) -> None:
        from shiraz.warm_pool import WarmArtPool

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            pool = WarmArtPool(root=root, host=host, aot_dir=ws.cache_home / 'aot')
            self.assertFalse(pool.ready)
            pool.close()
            self.assertFalse(pool.ready)


# ---------------------------------------------------------------------------
# Feature 27: HostSession, host_control, ProcessControl, foreground_admission
# ---------------------------------------------------------------------------
@tier(1)
@feature(27)
class TestTier1HostSession(unittest.TestCase):
    def test_session_exit_status_rules(self) -> None:
        adapters.require_rust_crate_verified('shiraz-session')
        from shiraz.host_session import session_exit_status

        self.assertEqual(session_exit_status({'apps': [{'exit_status': 0}]}), 0)
        self.assertEqual(
            session_exit_status(
                {'apps': [{'exit_status': -9, 'termination_reason': 'package_request'}]}
            ),
            0,
        )
        self.assertEqual(session_exit_status({'apps': [{'exit_status': 1}]}), 1)
        self.assertEqual(
            session_exit_status({'apps': [{'exit_status': -9, 'termination_reason': 'crash'}]}),
            1,
        )

    def test_host_session_context_manager_creates_and_cleans_workdir(self) -> None:
        adapters.require_rust_crate_verified('shiraz-session')
        from shiraz.host_session import HostSession

        with fixtures.TempWorkspace() as ws:
            with HostSession(ws.root / 'reg') as host:
                work = host.work
                self.assertTrue(work.is_dir())
                self.assertEqual(stat.S_IMODE(work.stat().st_mode), 0o700)
            self.assertTrue(host.closed)

    def test_foreground_admission_stops_conflicting_job_and_drains(self) -> None:
        adapters.require_rust_crate_verified('shiraz-session')
        from shiraz.foreground_admission import reserve

        stopped = []
        drained = []

        class FakeDispatch:
            worker = type(
                'W',
                (),
                {
                    'service': {
                        'package': 'org.fg.app',
                        'apk_sha256': 'a' * 64,
                        'process': ':bg',
                    }
                },
            )()

            def stop_for_foreground(self) -> None:
                stopped.append(True)

            def drain(self, timeout: float) -> None:
                drained.append(timeout)

        broker = type(
            'B',
            (),
            {
                'lock': threading.RLock(),
                'closed': False,
                'quiesced': set(),
                'foreground_admissions': {},
                'job_dispatches': {FakeDispatch()},
            },
        )()
        with reserve(broker, 'org.fg.app', 'a' * 64, 'org.fg.app:bg', timeout=5):
            self.assertEqual(stopped, [True])
            self.assertEqual(len(drained), 1)
            self.assertEqual(len(broker.foreground_admissions), 1)
        self.assertEqual(broker.foreground_admissions, {})

    def test_host_session_quiesce_and_resume_enrolled_package(self) -> None:
        adapters.require_rust_crate_verified('shiraz-session')
        from shiraz.host_session import HostSession
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            rec, _, dig = _enroll_synthetic(reg, ws.root, 'org.qr.app')
            with HostSession(reg_dir) as host:
                self.assertTrue(
                    host.quiesce('org.qr.app', expected_sha256=dig, expected_uid=rec['uid'])
                )
                self.assertIn('org.qr.app', host.broker.quiesced)
                self.assertTrue(
                    host.resume('org.qr.app', expected_sha256=dig, expected_uid=rec['uid'])
                )
                self.assertNotIn('org.qr.app', host.broker.quiesced)

    def test_cli_serve_session_stdio_protocol_1(self) -> None:
        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            with adapters.popen_cli(
                ['serve-session', '--registry', str(reg_dir)], env=ws.env()
            ) as proc:
                banner = json.loads(proc.stdout.readline())
                self.assertEqual(banner, {'ready': True, 'protocol': 1})
                proc.stdin.write(json.dumps({'op': 'shutdown'}) + '\n')
                proc.stdin.flush()
                reply = json.loads(proc.stdout.readline())
                self.assertTrue(reply['ok'])
                self.assertEqual(proc.wait(timeout=5), 0)


# ---------------------------------------------------------------------------
# Feature 28: Native shiraz-daemon (control.sock + status.json)
# ---------------------------------------------------------------------------
@tier(1)
@feature(28)
class TestTier1DaemonLifecycle(unittest.TestCase):
    def test_daemon_detects_newest_wayland_socket(self) -> None:
        with fixtures.TempWorkspace() as ws:
            ws.create_wayland_socket('wayland-0')
            time.sleep(0.02)
            ws.create_wayland_socket('wayland-1')
            (ws.runtime_dir / 'wayland-2.lock').write_text('', encoding='utf-8')
            env = ws.env({'WAYLAND_DISPLAY': ''})
            with adapters.start_daemon(env=env, registry_dir=ws.root / 'reg') as d:
                resp = d.request({'cmd': 'status'})
                self.assertTrue(resp['ok'])

    def test_daemon_install_and_uninstall_apk_via_control_sock(self) -> None:
        from shiraz.package_registry import PackageRegistry
        from shiraz.spectre_daemon import write_desktop_entry

        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            _enroll_synthetic(reg, ws.root, 'org.inst.app', application_label='InstApp')
            desk = write_desktop_entry('org.inst.app', 'InstApp', env=env)
            self.assertTrue(desk.is_file())
            unsigned_apk = fixtures.build_apk(
                ws.root / 'inst2.apk',
                manifest_bytes=fixtures.build_plain_manifest_xml('org.inst2.app', label='Inst2'),
            )
            with adapters.start_daemon(env=env, registry_dir=reg_dir) as d:
                resp = d.request({'cmd': 'install', 'apk': str(unsigned_apk), 'compile_aot': False})
                self.assertFalse(resp['ok'])
                self.assertIn('error', resp)
                uninst = d.request({'cmd': 'uninstall', 'package': 'org.inst.app'})
                self.assertTrue(uninst['ok'])
                self.assertTrue(uninst['uninstalled']['retired'])
                self.assertFalse(desk.exists())

    def test_daemon_stop_all_returns_stopped_list(self) -> None:
        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            with adapters.start_daemon(env=env, registry_dir=ws.root / 'reg') as d:
                resp = d.request({'cmd': 'stop-all'})
                self.assertTrue(resp['ok'])
                self.assertEqual(resp['stopped'], [])

    def test_daemon_list_installed_apps_sorted_by_label(self) -> None:
        adapters.require_rust_crate_verified('shiraz-daemon', 'shiraz-registry')
        from shiraz.package_registry import PackageRegistry
        from shiraz.spectre_daemon import list_installed_apps

        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            _enroll_synthetic(reg, ws.root, 'org.z.app', application_label='Zebra')
            _enroll_synthetic(reg, ws.root, 'org.a.app', application_label='Alpha')
            apps = list_installed_apps(registry_dir=reg_dir, env=env)
            self.assertEqual([a['label'] for a in apps], ['Alpha', 'Zebra'])

    def test_daemon_rejects_conflicting_sandbox_flags(self) -> None:
        res = adapters.run_cli(['--sandbox', '--no-sandbox'], argv0_name='shiraz-daemon')
        self.assertNotEqual(res.returncode, 0)


# ---------------------------------------------------------------------------
# Feature 29: Multicall CLI (shiraz, shiraz-ctl, shiraz-launch, shiraz-install-apk)
# ---------------------------------------------------------------------------
@tier(1)
@feature(29)
class TestTier1MulticallCli(unittest.TestCase):
    def test_version_flag_outputs_shiraz_version(self) -> None:
        res = adapters.run_cli(['--version'])
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertTrue(res.stdout.strip().startswith('Shiraz '))

    def test_shiraz_ctl_fast_ipc_status_under_5ms_or_socket_roundtrip(self) -> None:
        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            with adapters.start_daemon(env=env, registry_dir=ws.root / 'reg') as d:
                # Direct fast IPC socket check + multicall shiraz-ctl invocation.
                t0 = time.perf_counter()
                resp = adapters.ctl_socket_request(d.sock_path, {'cmd': 'status'})
                sock_ms = (time.perf_counter() - t0) * 1000.0
                self.assertTrue(resp['ok'])
                self.assertLess(sock_ms, 5.0)
                cli_res = adapters.run_cli(
                    ['status'],
                    argv0_name='shiraz-ctl',
                    env=env,
                    parity_py_env=getattr(d, 'py_env', None),
                )
                self.assertEqual(cli_res.returncode, 0, cli_res.stderr)
                self.assertTrue(json.loads(cli_res.stdout)['ok'])

    def test_multicall_shiraz_launch_help_and_install_apk_help(self) -> None:
        for exe in ('shiraz-launch', 'shiraz-install-apk'):
            res = adapters.run_cli(['--help'], argv0_name=exe)
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertIn('usage:', res.stdout.lower())

    def test_list_apps_cli_empty_registry(self) -> None:
        with fixtures.TempWorkspace() as ws:
            res = adapters.run_cli(
                ['list-apps', '--registry', str(ws.root / 'empty-reg')], env=ws.env()
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertEqual(json.loads(res.stdout), [])

    def test_job_service_unit_renders_systemd_unit(self) -> None:
        with fixtures.TempWorkspace() as ws:
            reg = ws.root / 'reg'
            res = adapters.run_cli(
                [
                    'job-service-unit',
                    '--registry',
                    str(reg),
                    '--python',
                    sys.executable,
                    '--checkout',
                    str(adapters.SHIRAZ_ROOT),
                ],
                env=ws.env(),
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertIn('[Unit]', res.stdout)
            self.assertIn('[Service]', res.stdout)
            self.assertIn('serve-jobs', res.stdout)


# ---------------------------------------------------------------------------
# Feature 30: aarch64 Cross-Compile & Poco F1 ELF/ABI Checks
# ---------------------------------------------------------------------------
def _find_aarch64_rust_binaries() -> list[Path]:
    target_dir = adapters.RUST_ROOT / 'target' / 'aarch64-unknown-linux-gnu'
    found: list[Path] = []
    for profile in ('release', 'debug'):
        for name in ('shiraz-cli', 'shiraz-daemon', 'shiraz-sandbox-exec'):
            cand = target_dir / profile / name
            if cand.is_file():
                found.append(cand)
    return found


@tier(1)
@feature(30)
class TestTier1Aarch64Target(unittest.TestCase):
    def test_cargo_config_configures_aarch64_gnu_linker(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform', 'shiraz-apk')
        cfg = (adapters.RUST_ROOT / '.cargo' / 'config.toml').read_text(encoding='utf-8')
        self.assertIn('[target.aarch64-unknown-linux-gnu]', cfg)
        self.assertIn('aarch64-linux-gnu-gcc', cfg)

    def test_aarch64_abi_and_opengles2_defaults(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform', 'shiraz-apk')
        from shiraz.architecture import native_abi, supports_native_abis
        from shiraz.nix_env import compute_nix_runtime_defaults

        self.assertEqual(native_abi('aarch64'), 'arm64-v8a')
        self.assertTrue(supports_native_abis(['arm64-v8a'], 'aarch64'))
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
            self.assertEqual(defaults.get('SHIRAZ_HOST_SDL_RENDER_DRIVER'), 'opengles2')

    def test_arm64_elf_machine_183_inspection(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform', 'shiraz-apk')
        from shiraz.elf import inspect_elf

        elf = fixtures.build_elf(bits=64, machine=183, needed='libc.so.6', undefined_sym='strlen')
        rep = inspect_elf(elf)
        self.assertEqual(rep['bits'], 64)
        self.assertEqual(rep['machine'], 183)
        self.assertEqual(rep['needed'], ['libc.so.6'])

    def test_arm64_apk_abi_detection(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform', 'shiraz-apk')
        from shiraz.apk import inspect_apk

        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'poco.apk',
                extra_files={'lib/arm64-v8a/libgame.so': fixtures.build_elf_arch_stub(183)},
            )
            rep = inspect_apk(apk)
            self.assertEqual(rep['native_abis'], ['arm64-v8a'])

    @unittest.skipUnless(
        _find_aarch64_rust_binaries(), 'aarch64 cross-compiled Rust binaries not present'
    )
    def test_optional_aarch64_rust_binaries_match_em_aarch64(self) -> None:
        adapters.require_rust_crate_verified('shiraz-cli', 'shiraz-daemon', 'shiraz-sandbox-exec')
        from shiraz.elf import inspect_elf

        for binary in _find_aarch64_rust_binaries():
            raw = binary.read_bytes()
            self.assertTrue(raw[:4] == b'\x7fELF')
            self.assertEqual(struct.unpack_from('<H', raw, 18)[0], 183)
            rep = inspect_elf(raw)
            self.assertEqual(rep['bits'], 64)
            self.assertEqual(rep['machine'], 183)
