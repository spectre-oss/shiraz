# SPDX-License-Identifier: GPL-3.0-only
"""Tier 2 Boundary & Corner-Case E2E Tests: APK, Services, Runtime & Target (F15-F19, F21-F30)."""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import shutil
import socket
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
# Feature 15: Bounded ZIP & DEX Inspector (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(15)
class TestTier2ZipAndDex(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')

    def test_malformed_zips_rejected(self) -> None:
        from shiraz.apk import FormatError, inspect_apk

        with fixtures.TempWorkspace() as ws:
            for kind in ('traversal', 'duplicate', 'missing_manifest', 'encrypted'):
                bad = fixtures.build_malformed_zip(ws.root / f'{kind}.apk', kind)
                with self.assertRaises(FormatError):
                    inspect_apk(bad)

    def test_entry_size_caps_enforced(self) -> None:
        from shiraz.apk import FormatError, inspect_apk

        with fixtures.TempWorkspace() as ws:
            payload = fixtures.build_elf() + bytes(2048)
            apk_nat = fixtures.build_apk(
                ws.root / 'nat.apk', extra_files={'lib/x86_64/liba.so': payload}
            )
            apk_raw = fixtures.build_apk(
                ws.root / 'raw.apk', extra_files={'res/raw/blob.bin': payload}
            )
            with (
                patch('shiraz.apk.MAX_ENTRY', 1024),
                patch('shiraz.apk.MAX_NATIVE_ENTRY', 4096),
            ):
                inspect_apk(apk_nat)
                with self.assertRaisesRegex(FormatError, 'oversized'):
                    inspect_apk(apk_raw)

    def test_corrupted_dex_variants_rejected(self) -> None:
        from shiraz.apk import Dex, FormatError

        for kind in ('bad_magic', 'bad_endian', 'truncated', 'bad_string_offset'):
            with self.assertRaises(FormatError):
                Dex(fixtures.build_corrupted_dex(kind))

    def test_require_dex_flag_behavior(self) -> None:
        from shiraz.apk import FormatError, inspect_apk

        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'nodex.apk', include_dex=False)
            with self.assertRaises(FormatError):
                inspect_apk(apk, require_dex=True)
            rep = inspect_apk(apk, require_dex=False)
            self.assertEqual(rep['dex'], [])

    def test_fast_inspect_marshal_cache_and_invalidation(self) -> None:
        from shiraz.apk import inspect_apk

        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'cached.apk')
            with patch.dict(
                os.environ,
                {'SHIRAZ_FAST_INSPECT': '1', 'XDG_CACHE_HOME': str(ws.cache_home)},
                clear=False,
            ):
                r1 = inspect_apk(apk)
                cache_files = list((ws.cache_home / 'shiraz' / 'inspect').glob('*.marshal'))
                self.assertEqual(len(cache_files), 1)
                # Mutate APK with a different package; cache must invalidate via size/mtime.
                fixtures.build_apk(
                    apk, manifest_bytes=fixtures.build_plain_manifest_xml('org.updated.app')
                )
                r2 = inspect_apk(apk)
            self.assertNotEqual(r1['apk_sha256'], r2['apk_sha256'])
            self.assertEqual(r2['manifest']['package'], 'org.updated.app')


# ---------------------------------------------------------------------------
# Feature 16: AXML Parser & Manifest Extractor (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(16)
class TestTier2AxmlAndManifest(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')

    def test_plain_xml_rejects_doctype_and_entity(self) -> None:
        from shiraz.manifest import ManifestError, inspect_manifest

        with self.assertRaises(ManifestError):
            inspect_manifest(fixtures.build_invalid_doctype_xml())
        with self.assertRaises(ManifestError):
            inspect_manifest(b'<!doctype manifest><manifest package="a.b"/>')

    def test_axml_rejects_bad_header_chunk_and_string_index(self) -> None:
        from shiraz.manifest import BinaryXml, ManifestError

        with self.assertRaises(ManifestError):
            BinaryXml(b'\x03\x00\x08\x00\x99\x00\x00\x00').parse()
        valid = bytearray(fixtures.build_axml_manifest())
        struct.pack_into('<I', valid, 4, 999999)
        with self.assertRaises(ManifestError):
            BinaryXml(bytes(valid)).parse()

    def test_component_count_limits_enforced(self) -> None:
        from shiraz.manifest import ManifestError, inspect_manifest

        svcs = [{'name': f'.S{i}'} for i in range(513)]
        xml = fixtures.build_plain_manifest_xml('org.lim.app', services=svcs)
        with self.assertRaises(ManifestError):
            inspect_manifest(xml)

        rcvs = [{'name': f'.R{i}'} for i in range(257)]
        xml_r = fixtures.build_plain_manifest_xml('org.lim.app', receivers=rcvs)
        with self.assertRaises(ManifestError):
            inspect_manifest(xml_r)

    def test_invalid_foreground_service_type_rejected(self) -> None:
        from shiraz.manifest import ManifestError, inspect_manifest

        xml = fixtures.build_plain_manifest_xml(
            'org.fg.bad', services=[{'name': '.S', 'foregroundServiceType': 'invalidFlag'}]
        )
        with self.assertRaises(ManifestError):
            inspect_manifest(xml)

    def test_axml_rejects_excessive_element_depth_over_256(self) -> None:
        from shiraz.manifest import BinaryXml, ManifestError

        # Build >256 nested elements in AXML.
        strings = ['manifest', 'x']
        pooled = fixtures.build_res_string_pool(strings, utf8=True)
        body = bytearray()
        for idx_tag in [0] + [1] * 260:
            head = struct.pack('<HHIII', 0x102, 16, 36, 1, 0xFFFFFFFF)
            head += struct.pack('<IIHHHHHH', 0xFFFFFFFF, idx_tag, 20, 20, 0, 0, 0, 0)
            body.extend(head)
        for idx_tag in [1] * 260 + [0]:
            body.extend(struct.pack('<HHIIIII', 0x103, 16, 24, 1, 0xFFFFFFFF, 0xFFFFFFFF, idx_tag))
        blob = struct.pack('<HHI', 3, 8, 8 + len(pooled) + len(body)) + pooled + bytes(body)
        with self.assertRaises(ManifestError):
            BinaryXml(blob).parse()


# ---------------------------------------------------------------------------
# Feature 17: resources.arsc, resolve_label, extract_icon (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(17)
class TestTier2ArscLabelIcon(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')

    def test_resolve_label_literal_vs_missing_arsc(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.app_icon import resolve_label

        with fixtures.TempWorkspace() as ws:
            apk_lit = fixtures.build_apk(
                ws.root / 'lit.apk',
                manifest_bytes=fixtures.build_axml_manifest(label_literal='Direct Label'),
            )
            self.assertEqual(resolve_label(apk_lit), 'Direct Label')
            apk_ref = fixtures.build_apk(
                ws.root / 'ref.apk',
                manifest_bytes=fixtures.build_axml_manifest(label_res_id=0x7F010000),
            )
            with self.assertRaises(FormatError):
                resolve_label(apk_ref)

    def test_resolve_label_rejects_depth_over_8_and_cycles(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.app_icon import resolve_label

        with fixtures.TempWorkspace() as ws:
            apk_deep = fixtures.build_apk(
                ws.root / 'deep.apk',
                manifest_bytes=fixtures.build_axml_manifest(label_res_id=0x7F010000),
                arsc_bytes=fixtures.build_arsc_ref_chain(9, 'TooDeep'),
            )
            with self.assertRaises(FormatError):
                resolve_label(apk_deep)
            arsc_cyc = fixtures.build_arsc_table(
                [], [fixtures.build_arsc_type_chunk(1, {0: (1, 0x7F010000, False)})]
            )
            apk_cyc = fixtures.build_apk(
                ws.root / 'cyc.apk',
                manifest_bytes=fixtures.build_axml_manifest(label_res_id=0x7F010000),
                arsc_bytes=arsc_cyc,
            )
            with self.assertRaises(FormatError):
                resolve_label(apk_cyc)

    def test_resolve_label_strips_whitespace_and_truncates_200_chars(self) -> None:
        from shiraz.app_icon import resolve_label

        long_lbl = '  ' + ('A' * 250) + '  '
        arsc = fixtures.build_arsc_table(
            [long_lbl], [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)})]
        )
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(
                ws.root / 'long.apk',
                manifest_bytes=fixtures.build_axml_manifest(label_res_id=0x7F010000),
                arsc_bytes=arsc,
            )
            resolved = resolve_label(apk)
            self.assertEqual(len(resolved), 200)
            self.assertEqual(resolved, 'A' * 200)

    def test_extract_icon_rejects_nine_patch_and_vector_only(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.app_icon import extract_icon

        arsc_9 = fixtures.build_arsc_table(
            ['res/ic.9.png'], [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)})]
        )
        with fixtures.TempWorkspace() as ws:
            apk_9 = fixtures.build_apk(
                ws.root / 'nine.apk',
                manifest_bytes=fixtures.build_axml_manifest(icon_res_id=0x7F010000),
                arsc_bytes=arsc_9,
                extra_files={'res/ic.9.png': fixtures.build_png()},
            )
            with self.assertRaises(FormatError):
                extract_icon(apk_9, ws.root / 'o1')

            arsc_vec = fixtures.build_arsc_table(
                ['res/vec.xml'], [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)})]
            )
            apk_vec = fixtures.build_apk(
                ws.root / 'vec.apk',
                manifest_bytes=fixtures.build_axml_manifest(icon_res_id=0x7F010000),
                arsc_bytes=arsc_vec,
                extra_files={'res/vec.xml': fixtures.build_vector_xml()},
            )
            with self.assertRaises(FormatError):
                extract_icon(apk_vec, ws.root / 'o2')

    def test_resource_table_rejects_corrupt_header_and_entry_limit(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.app_icon import ResourceTable

        with self.assertRaises(FormatError):
            ResourceTable(b'\x00\x00\x00\x00')
        arsc = bytearray(
            fixtures.build_arsc_table(
                ['x'], [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)})]
            )
        )
        # Corrupt total size
        struct.pack_into('<I', arsc, 4, 0x7FFFFFF0)
        with self.assertRaises(FormatError):
            ResourceTable(bytes(arsc))


# ---------------------------------------------------------------------------
# Feature 18: manifest_flags Normalization (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(18)
class TestTier2ManifestFlags(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')

    def test_select_rejects_unsupported_qualifier_byte(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.app_icon import ResourceTable
        from shiraz.manifest_flags import resolve_boolean

        arsc = fixtures.build_arsc_table(
            [], [fixtures.build_arsc_type_chunk(1, {0: (18, 1, False)}, extra_offset=8)]
        )
        with self.assertRaisesRegex(FormatError, 'qualifier'):
            resolve_boolean(ResourceTable(arsc), 0x7F010000)

    def test_select_rejects_ambiguous_tied_top_configs(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.app_icon import ResourceTable
        from shiraz.manifest_flags import resolve_boolean

        arsc = fixtures.build_arsc_table(
            [],
            [
                fixtures.build_arsc_type_chunk(1, {0: (18, 0, False)}),
                fixtures.build_arsc_type_chunk(1, {0: (18, 1, False)}),
            ],
        )
        with self.assertRaisesRegex(FormatError, 'Ambiguous'):
            resolve_boolean(ResourceTable(arsc), 0x7F010000)

    def test_select_rejects_sdk_above_27_without_fallback(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.app_icon import ResourceTable
        from shiraz.manifest_flags import resolve_boolean

        arsc = fixtures.build_arsc_table(
            [], [fixtures.build_arsc_type_chunk(1, {0: (18, 1, False)}, sdk=33)]
        )
        with self.assertRaises(FormatError):
            resolve_boolean(ResourceTable(arsc), 0x7F010000)

    def test_resolve_boolean_rejects_wrong_type_and_cycle(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.app_icon import ResourceTable
        from shiraz.manifest_flags import resolve_boolean

        arsc_int = fixtures.build_arsc_table(
            [], [fixtures.build_arsc_type_chunk(1, {0: (16, 1, False)})]
        )
        with self.assertRaises(FormatError):
            resolve_boolean(ResourceTable(arsc_int), 0x7F010000)
        arsc_cyc = fixtures.build_arsc_table(
            [], [fixtures.build_arsc_type_chunk(1, {0: (1, 0x7F010000, False)})]
        )
        with self.assertRaises(FormatError):
            resolve_boolean(ResourceTable(arsc_cyc), 0x7F010000)

    def test_normalize_rejects_invalid_process_names(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.manifest_flags import normalize

        with fixtures.TempWorkspace() as ws:
            for bad in ('', '../escape', '@unresolved'):
                arsc = fixtures.build_arsc_table(
                    [bad], [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)})]
                )
                apk = fixtures.build_apk(ws.root / 'badproc.apk', arsc_bytes=arsc)
                with self.assertRaises(FormatError):
                    normalize(apk, {'services': [{'process': '@0x7f010000'}]})


# ---------------------------------------------------------------------------
# Feature 19: ELF Inspector & application_metadata (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(19)
class TestTier2ElfAndMetadata(unittest.TestCase):
    def test_inspect_elf_rejects_empty_short_and_non_elf(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.elf import ElfError, inspect_elf

        for bad in (b'', b'\x7fELF', b'not-an-elf' * 10):
            with self.assertRaises(ElfError):
                inspect_elf(bad)

    def test_inspect_elf_rejects_bad_shoff_and_bad_strtab_idx(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.elf import ElfError, inspect_elf

        blob = bytearray(fixtures.build_elf(bits=64))
        struct.pack_into('<Q', blob, 40, 0xFFFFFFFF)
        with self.assertRaises(ElfError):
            inspect_elf(bytes(blob))

        blob2 = bytearray(fixtures.build_elf(bits=64))
        (symoff,) = struct.unpack_from('<Q', blob2, 64 + 2 * 64 + 24)
        struct.pack_into('<I', blob2, symoff + 24, 0xFFFFFFFF)
        with self.assertRaises(ElfError):
            inspect_elf(bytes(blob2))

    def test_inspect_elf_rejects_big_endian_and_invalid_class(self) -> None:
        adapters.require_rust_crate_verified('shiraz-apk')
        from shiraz.elf import ElfError, inspect_elf

        be = bytearray(fixtures.build_elf(bits=64))
        be[5] = 2  # ELFDATA2MSB
        with self.assertRaises(ElfError):
            inspect_elf(bytes(be))
        bad_cls = bytearray(fixtures.build_elf(bits=64))
        bad_cls[4] = 9
        with self.assertRaises(ElfError):
            inspect_elf(bytes(bad_cls))

    def test_properties_text_escapes_multiline_metadata_values(self) -> None:
        adapters.require_rust_crate_verified('shiraz-wire', 'shiraz-apk')
        from shiraz.runtime import properties_text

        txt = properties_text({'label': 'App\nLine2=Test:1', 'empty': None})
        self.assertEqual(txt, 'label=App\\nLine2\\=Test\\:1\n')

    def test_cli_metadata_rejects_invalid_installer_package(self) -> None:
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'm.apk')
            res = adapters.run_cli(
                ['metadata', str(apk), '--installer', '../bad-installer'], env=ws.env()
            )
            self.assertEqual(res.returncode, 1)
            self.assertIn('shiraz:', res.stderr)


# ---------------------------------------------------------------------------
# Feature 21: SQLite PackageRegistry (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(21)
class TestTier2PackageRegistry(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-registry')

    def test_enroll_rejects_signer_change_on_upgrade(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            _enroll_synthetic(reg, ws.root, 'org.sig.app', version=1, signer='a')
            with self.assertRaisesRegex(FormatError, 'signer'):
                _enroll_synthetic(reg, ws.root, 'org.sig.app', version=2, signer='b')

    def test_enroll_rejects_downgrade_and_same_version_new_digest(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            _enroll_synthetic(reg, ws.root, 'org.ver.app', version=2)
            with self.assertRaisesRegex(FormatError, 'downgrade'):
                _enroll_synthetic(reg, ws.root, 'org.ver.app', version=1)
            # Same version=2 with different APK content -> new sha256 -> rejected!
            apk2 = ws.root / 'samever.apk'
            fixtures.build_apk(
                apk2,
                manifest_bytes=fixtures.build_plain_manifest_xml('org.ver.app', version_code=2),
                extra_files={'res/raw/diff.txt': b'changed'},
            )
            dig2 = fixtures.sha256_hex(apk2.read_bytes())
            with (
                patch(
                    'shiraz.package_registry.verify_signatures',
                    return_value={'apk_sha256': dig2, 'verified_signers_sha256': ['a' * 64]},
                ),
                patch(
                    'shiraz.package_registry.inspect_apk',
                    return_value={
                        'apk_sha256': dig2,
                        'manifest': {'package': 'org.ver.app', 'version_code': '2'},
                    },
                ),
            ):
                with self.assertRaisesRegex(FormatError, 'higher version'):
                    reg.enroll(apk2)

    def test_enroll_rejects_expectation_mismatches(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            apk = ws.root / 'exp.apk'
            fixtures.build_apk(apk, manifest_bytes=fixtures.build_plain_manifest_xml('org.exp.app'))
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
                        'manifest': {'package': 'org.exp.app', 'version_code': '1'},
                    },
                ),
            ):
                with self.assertRaises(FormatError):
                    reg.enroll(apk, expected_package='org.other.app')
                with self.assertRaises(FormatError):
                    reg.enroll(apk, expected_sha256='0' * 64)
                with self.assertRaises(FormatError):
                    reg.enroll(apk, expected_current='1' * 64)

    def test_retire_rejects_mismatched_sha_or_uid_and_missing_returns_false(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            self.assertFalse(
                reg.retire('org.absent.app', expected_sha256='0' * 64, expected_uid=10000)
            )
            rec, _, dig = _enroll_synthetic(reg, ws.root, 'org.ret2.app')
            with self.assertRaises(FormatError):
                reg.retire('org.ret2.app', expected_sha256='0' * 64, expected_uid=rec['uid'])
            with self.assertRaises(FormatError):
                reg.retire('org.ret2.app', expected_sha256=dig, expected_uid=rec['uid'] + 1)

    def test_authorize_job_rejects_retired_and_stale_generations(self) -> None:
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {
                'name': 'org.jobs.Svc',
                'exported': 'false',
                'permission': 'android.permission.BIND_JOB_SERVICE',
            }
            r1, _, d1 = _enroll_synthetic(reg, ws.root, 'org.jobs.app', version=1, services=[svc])
            r2, _, d2 = _enroll_synthetic(reg, ws.root, 'org.jobs.app', version=2, services=[svc])
            with self.assertRaises(PermissionError):
                reg.authorize_job(r1['uid'], d1, 'org.jobs.Svc')
            reg.retire('org.jobs.app', expected_sha256=d2, expected_uid=r2['uid'])
            with self.assertRaises(PermissionError):
                reg.authorize_job(r2['uid'], d2, 'org.jobs.Svc')


# ---------------------------------------------------------------------------
# Feature 22: Persistent AOT Cache & MemoryWarmer (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(22)
class TestTier2AotAndMemoryWarmer(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-aot', 'shiraz-daemon')

    def test_art_isa_rejects_unsupported_architecture(self) -> None:
        from shiraz.aot_cache import art_isa

        with patch('platform.machine', return_value='riscv64'):
            with self.assertRaises(RuntimeError):
                art_isa()

    def test_ensure_app_aot_falls_back_from_speed_to_quicken(self) -> None:
        from shiraz.aot_cache import ensure_app_aot

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            cache = ws.cache_home / 'aot'
            (cache / 'stage').mkdir(parents=True, exist_ok=True)
            (cache / 'stage' / 'framework.fingerprint.json').write_text('{}', encoding='utf-8')
            apk = fixtures.build_apk(ws.root / 'fb.apk')
            sha = 'b' * 64
            calls = []

            def fake_run(cmd, env=None, stdout=None, stderr=None, timeout=None):
                calls.append(cmd)
                if any('--compiler-filter=speed' in c for c in cmd):
                    return type('R', (), {'returncode': 1})()
                for c in cmd:
                    if c.startswith('--oat-file='):
                        Path(c.split('=', 1)[1]).write_bytes(b'\x7fELF' + bytes(60))
                return type('R', (), {'returncode': 0})()

            with (
                patch('shiraz.aot_cache.ensure_boot_and_framework_aot'),
                patch('shiraz.aot_cache.subprocess.run', side_effect=fake_run),
            ):
                res = ensure_app_aot(apk, sha, cache, root=root, host=host)
            self.assertEqual(len(calls), 2)
            self.assertEqual(res['compiler_filter'], 'quicken')

    def test_ensure_app_aot_raises_and_cleans_bad_elf_on_total_failure(self) -> None:
        from shiraz.aot_cache import ensure_app_aot

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            cache = ws.cache_home / 'aot'
            (cache / 'stage').mkdir(parents=True, exist_ok=True)
            (cache / 'stage' / 'framework.fingerprint.json').write_text('{}', encoding='utf-8')
            apk = fixtures.build_apk(ws.root / 'fail.apk')
            sha = 'c' * 64

            def bad_elf_run(cmd, env=None, stdout=None, stderr=None, timeout=None):
                for c in cmd:
                    if c.startswith('--oat-file='):
                        Path(c.split('=', 1)[1]).write_bytes(b'NOT_ELF_SHORT')
                return type('R', (), {'returncode': 0})()

            with (
                patch('shiraz.aot_cache.ensure_boot_and_framework_aot'),
                patch('shiraz.aot_cache.subprocess.run', side_effect=bad_elf_run),
            ):
                with self.assertRaises(RuntimeError):
                    ensure_app_aot(apk, sha, cache, root=root, host=host)

    def test_collect_warm_files_respects_max_bytes_cap(self) -> None:
        from shiraz.aot_cache import collect_warm_files

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            local_lib = root / '.local' / 'lib'
            local_lib.mkdir(parents=True, exist_ok=True)
            (local_lib / 'libbig1.so').write_bytes(b'1' * 5000)
            (local_lib / 'libbig2.so').write_bytes(b'2' * 5000)
            files = collect_warm_files(ws.cache_home / 'aot', root=root, host=host, max_bytes=6000)
            total = sum(p.stat().st_size for p in files)
            self.assertLessEqual(total, 6000)

    def test_memory_warmer_ignores_missing_and_empty_files_no_fd_leak(self) -> None:
        from shiraz.spectre_daemon import MemoryWarmer

        with fixtures.TempWorkspace() as ws:
            empty = ws.root / 'empty.bin'
            empty.write_bytes(b'')
            missing = ws.root / 'does-not-exist.bin'
            warmer = MemoryWarmer()
            before_fds = set(os.listdir('/proc/self/fd'))
            count, total = warmer.warm([empty, missing])
            self.assertEqual((count, total), (0, 0))
            self.assertEqual(set(os.listdir('/proc/self/fd')), before_fds)
            warmer.release()


# ---------------------------------------------------------------------------
# Feature 23: XDG .desktop, Icons, MIME, Autostart & Installers (Boundary)
# ---------------------------------------------------------------------------
@tier(2)
@feature(23)
class TestTier2DesktopAndMime(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-desktop')

    def test_write_desktop_entry_refuses_symlink(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.spectre_daemon import write_desktop_entry

        with fixtures.TempWorkspace() as ws:
            apps = ws.data_home / 'applications'
            apps.mkdir(parents=True)
            (apps / 'org.sym.app.Shiraz.desktop').symlink_to(ws.root / 'evil')
            with self.assertRaises(FormatError):
                write_desktop_entry('org.sym.app', 'Sym', env=ws.env())

    def test_write_desktop_entry_sanitizes_control_chars_in_label(self) -> None:
        from shiraz.spectre_daemon import write_desktop_entry

        with fixtures.TempWorkspace() as ws:
            path = write_desktop_entry('org.ctrl.app', 'Bad\nExec=rm\rTitle', env=ws.env())
            txt = path.read_text(encoding='utf-8')
            self.assertNotIn('\nExec=rm', txt)
            self.assertIn('Name=Bad Exec=rm Title', txt)

    def test_install_desktop_app_rejects_bad_package_and_no_net_without_sandbox(self) -> None:
        from shiraz.desktop_install import install_desktop_app

        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'd.apk')
            for bad in ('', 'bad..pkg', '/slash'):
                with self.assertRaises(ValueError):
                    install_desktop_app(
                        apk, bad, 'Lbl', applications_dir=ws.data_home, system='Linux'
                    )
            with self.assertRaises(ValueError):
                install_desktop_app(
                    apk,
                    'org.valid.app',
                    'Lbl',
                    sandbox=False,
                    allow_network=False,
                    applications_dir=ws.data_home,
                    system='Linux',
                )

    def test_install_desktop_app_rejects_control_chars_in_paths(self) -> None:
        from shiraz.desktop_install import _desktop_exec_quote, install_desktop_app

        with fixtures.TempWorkspace() as ws:
            with self.assertRaises(FileNotFoundError):
                install_desktop_app(
                    ws.root / 'missing.apk',
                    'org.valid.app',
                    'Lbl',
                    applications_dir=ws.data_home,
                    system='Linux',
                )
            with self.assertRaises(ValueError):
                _desktop_exec_quote('/tmp/bad\nap.apk')

    def test_ensure_mime_apk_handler_preserves_existing_mimeapps_sections(self) -> None:
        from shiraz.spectre_daemon import ensure_mime_apk_handler

        with fixtures.TempWorkspace() as ws:
            cfg = ws.config_home
            cfg.mkdir(parents=True, exist_ok=True)
            mimeapps = cfg / 'mimeapps.list'
            mimeapps.write_text(
                '[Default Applications]\ntext/plain=org.gnome.TextEditor.desktop;\n',
                encoding='utf-8',
            )
            ensure_mime_apk_handler(ws.env())
            txt = mimeapps.read_text(encoding='utf-8')
            self.assertIn('text/plain=org.gnome.TextEditor.desktop;', txt)
            self.assertIn(
                'application/vnd.android.package-archive=org.spectreos.ShirazInstaller.desktop;',
                txt,
            )


# ---------------------------------------------------------------------------
# Feature 24: Async ServiceBroker (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(24)
class TestTier2ServiceBroker(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-broker')

    def test_open_session_rejects_invalid_process_names(self) -> None:
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            _, _, dig = _enroll_synthetic(reg, ws.root, 'org.proc.app')
            with ServiceBroker(reg) as broker:
                for bad in ('', ':', 'other.pkg:bg', 'org.proc.app:1bad', 'x' * 1025):
                    with self.assertRaises(ValueError):
                        broker.open_session('org.proc.app', dig, process_name=bad)

    def test_unknown_op_returns_error_reply_and_keeps_session_open(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            _, _, dig = _enroll_synthetic(reg, ws.root, 'org.err.app')
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.err.app', dig) as sock:
                    write_packet(sock, {'op': 'totally_invalid_op'})
                    err, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertFalse(err['ok'])
                    write_packet(sock, {'op': 'list_packages'})
                    ok, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(ok['ok'])

    def test_quiesce_blocks_service_resolution_and_resume_restores(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {'name': 'org.qs.Svc', 'exported': 'true'}
            rec, _, dig = _enroll_synthetic(reg, ws.root, 'org.qs.app', services=[svc])
            _, _, c_dig = _enroll_synthetic(reg, ws.root, 'org.caller.app')
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.caller.app', c_dig) as sock:
                    broker.quiesce_package(
                        'org.qs.app', expected_sha256=dig, expected_uid=rec['uid']
                    )
                    req = {
                        'op': 'resolve_service',
                        'package': 'org.qs.app',
                        'component': 'org.qs.Svc',
                    }
                    write_packet(sock, req)
                    err, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertFalse(err['ok'])
                    broker.resume_package(
                        'org.qs.app', expected_sha256=dig, expected_uid=rec['uid']
                    )
                    write_packet(sock, req)
                    ok, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertTrue(ok['ok'])

    def test_check_permission_and_compare_signatures_reject_bad_inputs(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            _, _, dig = _enroll_synthetic(reg, ws.root, 'org.badcmp.app')
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.badcmp.app', dig) as sock:
                    write_packet(
                        sock,
                        {
                            'op': 'compare_signatures',
                            'kind': 'invalid_kind',
                            'first': 1,
                            'second': 2,
                        },
                    )
                    r1, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertFalse(r1['ok'])
                    write_packet(
                        sock,
                        {
                            'op': 'check_permission',
                            'permission': '',
                            'kind': 'uid',
                            'subject': 'not-int',
                        },
                    )
                    r2, _ = read_packet(sock, idle_timeout=2.0)
                    self.assertFalse(r2['ok'])

    def test_open_existing_service_and_stop_when_absent(self) -> None:
        from shiraz.broker_wire import read_packet, write_packet
        from shiraz.package_registry import PackageRegistry
        from shiraz.service_broker import ServiceBroker

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {'name': 'org.abs.Svc', 'exported': 'true'}
            _, _, dig = _enroll_synthetic(reg, ws.root, 'org.abs.app', services=[svc])
            with ServiceBroker(reg) as broker:
                with broker.open_session('org.abs.app', dig) as sock:
                    for op in ('open_existing_service', 'open_service_for_stop'):
                        write_packet(
                            sock,
                            {'op': op, 'package': 'org.abs.app', 'component': 'org.abs.Svc'},
                        )
                        resp, fds = read_packet(sock, idle_timeout=2.0)
                        self.assertEqual(fds, [])
                        self.assertTrue(resp['ok'], resp)
                        self.assertTrue(resp['absent'])


# ---------------------------------------------------------------------------
# Feature 25: JobScheduler, SyncScheduler, AccountStore, PendingIntent (Boundary)
# ---------------------------------------------------------------------------
@tier(2)
@feature(25)
class TestTier2SchedulersAndStores(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-registry', 'shiraz-broker')

    def _job_def(self, job_id: int = 1, *, persisted: bool = True) -> dict[str, object]:
        return {
            'version': 2,
            'id': job_id,
            'component': 'org.js.Svc',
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

    def test_job_store_rejects_nonpersisted_and_missing_boot_permission(self) -> None:
        from shiraz import job_store
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {
                'name': 'org.js.Svc',
                'exported': 'false',
                'permission': 'android.permission.BIND_JOB_SERVICE',
            }
            rec, _, dig = _enroll_synthetic(reg, ws.root, 'org.js.app', services=[svc])
            with self.assertRaises(ValueError):
                job_store.put(reg, rec['uid'], dig, self._job_def(1, persisted=False))
            with self.assertRaises(PermissionError):
                job_store.put(reg, rec['uid'], dig, self._job_def(1, persisted=True))

    def test_job_store_rejects_bad_revision_on_claim(self) -> None:
        from shiraz import job_store
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            svc = {
                'name': 'org.js.Svc',
                'exported': 'false',
                'permission': 'android.permission.BIND_JOB_SERVICE',
            }
            rec, _, dig = _enroll_synthetic(
                reg,
                ws.root,
                'org.js2.app',
                services=[svc],
                permissions=['android.permission.RECEIVE_BOOT_COMPLETED'],
            )
            job_store.put(reg, rec['uid'], dig, self._job_def(1, persisted=True))
            with self.assertRaises(ValueError):
                job_store.claim(reg, rec['uid'], dig, 1, 'bad-rev')
            self.assertIsNone(job_store.claim(reg, rec['uid'], dig, 1, '0' * 32))

    def test_pending_intent_store_flag_combinations_and_no_create(self) -> None:
        from shiraz.package_registry import PackageRegistry
        from shiraz.pending_intent_store import IMMUTABLE, MUTABLE, NO_CREATE, PendingIntentStore

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            rec, _, dig = _enroll_synthetic(reg, ws.root, 'org.pi2.app')
            store = PendingIntentStore(reg)
            with self.assertRaises(ValueError):
                store.obtain(
                    rec['uid'],
                    dig,
                    kind=0,
                    request_code=1,
                    identity=b'a',
                    payload=b'p',
                    flags=IMMUTABLE | MUTABLE,
                )
            with self.assertRaises(ValueError):
                store.obtain(
                    rec['uid'],
                    dig,
                    kind=0,
                    request_code=1,
                    identity=b'a',
                    payload=b'x' * 32769,
                    flags=IMMUTABLE,
                )
            absent = store.obtain(
                rec['uid'],
                dig,
                kind=0,
                request_code=1,
                identity=b'a',
                payload=b'p',
                flags=NO_CREATE | IMMUTABLE,
            )
            self.assertIsNone(absent)

    def test_pending_intent_store_rejects_cross_uid_access(self) -> None:
        from shiraz.package_registry import PackageRegistry
        from shiraz.pending_intent_store import CanceledTokenError, IMMUTABLE, PendingIntentStore

        with fixtures.TempWorkspace() as ws:
            reg = PackageRegistry(ws.root / 'reg')
            r1, _, d1 = _enroll_synthetic(reg, ws.root, 'org.owner.app')
            r2, _, d2 = _enroll_synthetic(reg, ws.root, 'org.intruder.app')
            store = PendingIntentStore(reg)
            tok = store.obtain(
                r1['uid'],
                d1,
                kind=0,
                request_code=1,
                identity=b'id',
                payload=b'pl',
                flags=IMMUTABLE,
            )['token']
            with self.assertRaises(PermissionError):
                store.cancel(r2['uid'], d2, tok)
            store.cancel(r1['uid'], d1, tok)
            with self.assertRaises(CanceledTokenError):
                store.inspect(r2['uid'], d2, tok)

    def test_account_store_validate_rejects_nul_and_oversized_maps(self) -> None:
        from shiraz import account_store

        with self.assertRaises(ValueError):
            account_store.validate({'action': 'unknown_action'})
        with self.assertRaises(ValueError):
            account_store.text('bad\x00val', 'name')
        with self.assertRaises(ValueError):
            account_store.string_map({f'k{i}': 'v' for i in range(129)})


# ---------------------------------------------------------------------------
# Feature 26: ART Command Builder, Device Profile, WarmArtPool (Boundary)
# ---------------------------------------------------------------------------
@tier(2)
@feature(26)
class TestTier2ArtAndWarmPool(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-art')

    def _base_launch_kwargs(self, ws: fixtures.TempWorkspace):
        root, host = fixtures.build_mock_art_tree(ws.root)
        work = ws.root / 'work'
        data = ws.data_home / 'org.art2.app'
        app_lib = work / 'lib'
        meta = work / 'meta.properties'
        for d in (work, data, app_lib):
            d.mkdir(parents=True, exist_ok=True)
        meta.write_text('package=org.art2.app\n', encoding='utf-8')
        return dict(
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
            package='org.art2.app',
            app='android.app.Application',
            activity='org.art2.app.Main',
            width=360,
            height=640,
            frames=None,
            snapshot=None,
            log_level='INFO',
            execution_options=['-Xint'],
            device_profile=None,
            profile_values={},
            digitalis=None,
            version='0.363.2',
        )

    def test_launch_command_rejects_activity_and_service_process_conflict(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.runtime import launch_command

        with fixtures.TempWorkspace() as ws:
            kw = self._base_launch_kwargs(ws)
            kw.update(service_process=':svc', service_fd=5, activity_process=':ui')
            with self.assertRaises(FormatError):
                launch_command('Linux', **kw)

    def test_launch_command_rejects_receiver_without_service_and_bad_fd_or_density(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.runtime import launch_command

        with fixtures.TempWorkspace() as ws:
            for extra in (
                {'receiver': True},
                {'service_process': ':s', 'service_fd': 2},
                {'service_process': ':s', 'service_fd': 5, 'service_density': 0},
                {'service_fd': 5},
            ):
                kw = self._base_launch_kwargs(ws)
                kw.update(extra)
                with self.assertRaises(FormatError):
                    launch_command('Linux', **kw)

    def test_launch_command_rejects_frames_or_snapshot_for_service(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.runtime import launch_command

        with fixtures.TempWorkspace() as ws:
            for extra in (
                {'service_process': ':s', 'service_fd': 5, 'frames': 10},
                {'service_process': ':s', 'service_fd': 5, 'snapshot': '/tmp/s.ppm'},
            ):
                kw = self._base_launch_kwargs(ws)
                kw.update(extra)
                with self.assertRaises(FormatError):
                    launch_command('Linux', **kw)

    def test_prepare_direct_activity_rejects_api_gt_27_disabled_and_bad_frames(self) -> None:
        from shiraz.apk import FormatError
        from shiraz import runtime
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            root, host = fixtures.build_mock_art_tree(ws.root)
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            rec, apk, dig = _enroll_synthetic(reg, ws.root, 'org.badact.app')
            a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                base_rep = {
                    'apk_sha256': dig,
                    'native_abis': [],
                    'manifest': {
                        'package': 'org.badact.app',
                        'min_sdk': '28',
                        'application_class': None,
                        'application_enabled': 'true',
                        'launcher_activities': [
                            {'target': 'org.badact.Main', 'name': 'org.badact.Main'}
                        ],
                    },
                }
                with patch.object(runtime, 'ROOT', root), patch.object(runtime, 'HOST', host):
                    with self.assertRaises(FormatError):
                        runtime.prepare_direct_activity(
                            apk,
                            base_rep,
                            registry=reg_dir,
                            broker_channel=b,
                            environ=ws.env(),
                            package_registry=reg,
                            identity={'uid': rec['uid'], 'sha256': dig},
                        )
                    dis_manifest = dict(
                        base_rep['manifest'], min_sdk='24', application_enabled='false'
                    )
                    dis_rep = dict(base_rep, manifest=dis_manifest)
                    with self.assertRaises(FormatError):
                        runtime.prepare_direct_activity(
                            apk,
                            dis_rep,
                            registry=reg_dir,
                            broker_channel=b,
                            environ=ws.env(),
                            package_registry=reg,
                            identity={'uid': rec['uid'], 'sha256': dig},
                        )
                    ok_rep = dict(base_rep, manifest=dict(base_rep['manifest'], min_sdk='24'))
                    with self.assertRaises(FormatError):
                        runtime.prepare_direct_activity(
                            apk,
                            ok_rep,
                            registry=reg_dir,
                            broker_channel=b,
                            frames=601,
                            environ=ws.env(),
                            package_registry=reg,
                            identity={'uid': rec['uid'], 'sha256': dig},
                        )
            finally:
                a.close()
                b.close()

    def test_selected_device_profile_rejects_symlink_and_outside_template(self) -> None:
        from shiraz.apk import FormatError
        from shiraz import runtime
        from shiraz.architecture import native_abi

        with fixtures.TempWorkspace() as ws:
            outside = fixtures.build_device_profile(
                ws.root / 'outside.properties', abi=native_abi() or 'x86_64'
            )
            with patch.dict(os.environ, ws.env(), clear=False):
                with self.assertRaises(FormatError):
                    runtime.selected_device_profile('org.symprof.app', outside)
                digest = fixtures.sha256_hex(b'org.symprof.app')
                dest = ws.config_home / 'shiraz' / 'devices' / f'{digest}.properties'
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.symlink_to(outside)
                with self.assertRaises(FormatError):
                    runtime.selected_device_profile('org.symprof.app')


# ---------------------------------------------------------------------------
# Feature 27: HostSession, host_control, foreground_admission (Boundary)
# ---------------------------------------------------------------------------
@tier(2)
@feature(27)
class TestTier2HostSession(unittest.TestCase):
    def setUp(self) -> None:
        adapters.require_rust_crate_verified('shiraz-session')

    def test_host_session_rejects_library_without_apps_dir(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.host_session import HostSession

        with fixtures.TempWorkspace() as ws:
            lib = ws.root / 'empty_lib'
            lib.mkdir()
            with self.assertRaises(FormatError):
                HostSession(ws.root / 'reg', library=lib)

    def test_host_session_rejects_completed_backlog_256_and_16_app_cap(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.host_session import HostSession
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            _enroll_synthetic(reg, ws.root, 'org.cap.app')
            _enroll_synthetic(reg, ws.root, 'org.p16.app')
            with HostSession(reg_dir) as host:
                fake_proc = type('P', (), {'poll': lambda self: 0, 'returncode': 0})()
                host.completed.extend([{}] * 256)
                host.apps['org.cap.app'] = (fake_proc, ws.root)
                with self.assertRaisesRegex(FormatError, 'completion'):
                    host._reap_finished('org.cap.app', 'org.cap.app', admission=True)
                host.completed.clear()
                host.apps = {f'org.p{i}.app': (fake_proc, ws.root) for i in range(16)}
                with self.assertRaisesRegex(FormatError, 'limit'):
                    host.start('org.p16.app')
                host.apps.clear()

    def test_host_session_sandbox_disables_direct_launch(self) -> None:
        from shiraz.host_session import HostSession
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            _enroll_synthetic(reg, ws.root, 'org.sbhs.app')
            with HostSession(reg_dir) as host:
                with (
                    patch.dict(os.environ, {'SHIRAZ_DIRECT_LAUNCH': '1'}, clear=False),
                    patch('shiraz.runtime.prepare_direct_activity') as prep_mock,
                    patch(
                        'shiraz.host_session.subprocess.Popen',
                        side_effect=RuntimeError('worker'),
                    ),
                ):
                    with self.assertRaisesRegex(RuntimeError, 'worker'):
                        host.start('org.sbhs.app', settings={'sandbox': True})
                    prep_mock.assert_not_called()

    def test_foreground_admission_rejects_closed_quiesced_and_pending(self) -> None:
        from shiraz.foreground_admission import reserve

        closed_broker = type(
            'B',
            (),
            {
                'lock': threading.RLock(),
                'closed': True,
                'quiesced': set(),
                'foreground_admissions': {},
                'job_dispatches': set(),
            },
        )()
        with self.assertRaises(RuntimeError):
            with reserve(closed_broker, 'org.a.b', '0' * 64, 'org.a.b'):
                pass

        quiesced_broker = type(
            'B',
            (),
            {
                'lock': threading.RLock(),
                'closed': False,
                'quiesced': {'org.a.b'},
                'foreground_admissions': {},
                'job_dispatches': set(),
            },
        )()
        with self.assertRaises(RuntimeError):
            with reserve(quiesced_broker, 'org.a.b', '0' * 64, 'org.a.b'):
                pass

        pending_broker = type(
            'B',
            (),
            {
                'lock': threading.RLock(),
                'closed': False,
                'quiesced': set(),
                'foreground_admissions': {('org.a.b', '0' * 64, 'org.a.b'): object()},
                'job_dispatches': set(),
            },
        )()
        with self.assertRaises(RuntimeError):
            with reserve(pending_broker, 'org.a.b', '0' * 64, 'org.a.b'):
                pass

    def test_host_session_retire_rejects_mismatched_uid_or_sha(self) -> None:
        from shiraz.apk import FormatError
        from shiraz.host_session import HostSession
        from shiraz.package_registry import PackageRegistry

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            rec, _, dig = _enroll_synthetic(reg, ws.root, 'org.hsret.app')
            with HostSession(reg_dir) as host:
                with self.assertRaises(FormatError):
                    host.retire('org.hsret.app', expected_sha256='0' * 64, expected_uid=rec['uid'])


# ---------------------------------------------------------------------------
# Feature 28: Native shiraz-daemon (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(28)
class TestTier2DaemonLifecycle(unittest.TestCase):
    def test_daemon_cli_rejects_invalid_args(self) -> None:
        res = adapters.run_cli(['--width', 'not-an-int'], argv0_name='shiraz-daemon')
        self.assertEqual(res.returncode, 2)

    def test_ctl_status_fails_cleanly_when_daemon_not_running(self) -> None:
        with fixtures.TempWorkspace() as ws:
            res = adapters.run_cli(['status'], argv0_name='shiraz-ctl', env=ws.env())
            self.assertEqual(res.returncode, 1)
            self.assertIn('shiraz:', res.stderr)

    def test_daemon_install_nonexistent_apk_returns_error(self) -> None:
        with fixtures.TempWorkspace() as ws:
            with adapters.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg') as d:
                resp = d.request({'cmd': 'install', 'apk': str(ws.root / 'missing.apk')})
                self.assertFalse(resp['ok'])
                self.assertIn('error', resp)

    def test_daemon_stop_without_package_returns_error(self) -> None:
        with fixtures.TempWorkspace() as ws:
            with adapters.start_daemon(env=ws.env(), registry_dir=ws.root / 'reg') as d:
                resp = d.request({'cmd': 'stop'})
                self.assertFalse(resp['ok'])

    def test_list_installed_apps_skips_service_only_and_falls_back_on_label_error(self) -> None:
        adapters.require_rust_crate_verified('shiraz-daemon', 'shiraz-registry')
        from shiraz.package_registry import PackageRegistry
        from shiraz.spectre_daemon import list_installed_apps

        with fixtures.TempWorkspace() as ws:
            reg_dir = ws.root / 'reg'
            reg = PackageRegistry(reg_dir)
            _enroll_synthetic(reg, ws.root, 'org.headless.app', launcher_activities=[])
            apk_bad = ws.root / 'org.badlbl.app-1.apk'
            fixtures.build_apk(
                apk_bad,
                manifest_bytes=fixtures.build_axml_manifest(
                    package='org.badlbl.app', label_res_id=0x7F010000
                ),
            )
            dig = fixtures.sha256_hex(apk_bad.read_bytes())
            with (
                patch(
                    'shiraz.package_registry.verify_signatures',
                    return_value={'apk_sha256': dig, 'verified_signers_sha256': ['a' * 64]},
                ),
                patch(
                    'shiraz.package_registry.inspect_apk',
                    return_value={
                        'apk_sha256': dig,
                        'manifest': {
                            'package': 'org.badlbl.app',
                            'version_code': '1',
                            'launcher_activities': [{'name': '.Main'}],
                            'application_label': '@0x7f010000',
                        },
                    },
                ),
            ):
                reg.enroll(apk_bad)
            apps = list_installed_apps(registry_dir=reg_dir, env=ws.env())
            self.assertEqual([a['package'] for a in apps], ['org.badlbl.app'])
            self.assertEqual(apps[0]['label'], 'org.badlbl.app')


# ---------------------------------------------------------------------------
# Feature 29: Multicall CLI (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(29)
class TestTier2MulticallCli(unittest.TestCase):
    def test_unknown_subcommand_exits_2(self) -> None:
        res = adapters.run_cli(['no-such-subcommand'])
        self.assertEqual(res.returncode, 2)

    def test_run_rejects_conflicting_sandbox_flags(self) -> None:
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'r.apk')
            for flags in (['--no-sandbox', '--sandbox'], ['--no-sandbox', '--no-network']):
                res = adapters.run_cli(['run', str(apk), *flags], env=ws.env())
                self.assertEqual(res.returncode, 1)
                self.assertIn('shiraz:', res.stderr)

    def test_plan_rejects_output_outside_allowed_dirs_or_equal_to_apk(self) -> None:
        with fixtures.TempWorkspace() as ws:
            apk = fixtures.build_apk(ws.root / 'p.apk')
            res = adapters.run_cli(
                ['plan', str(apk), '--output', str(ws.root / 'outside.json')], env=ws.env()
            )
            self.assertEqual(res.returncode, 1)
            self.assertIn('shiraz:', res.stderr)

    def test_ctl_stop_without_package_exits_1_and_bad_action_exits_2(self) -> None:
        with fixtures.TempWorkspace() as ws:
            r1 = adapters.run_cli(['stop'], argv0_name='shiraz-ctl', env=ws.env())
            self.assertEqual(r1.returncode, 1)
            r2 = adapters.run_cli(['bogus-action'], argv0_name='shiraz-ctl', env=ws.env())
            self.assertEqual(r2.returncode, 2)

    def test_run_session_rejects_over_16_packages_duplicates_and_bad_timeout(self) -> None:
        with fixtures.TempWorkspace() as ws:
            reg = ws.root / 'reg'
            pkgs = [f'org.p{i}.app' for i in range(17)]
            r1 = adapters.run_cli(['run-session', '--registry', str(reg), *pkgs], env=ws.env())
            self.assertEqual(r1.returncode, 1)
            r2 = adapters.run_cli(
                ['run-session', '--registry', str(reg), 'org.a.b', 'org.a.b'], env=ws.env()
            )
            self.assertEqual(r2.returncode, 1)
            r3 = adapters.run_cli(
                ['run-session', '--registry', str(reg), '--timeout', '0', 'org.a.b'], env=ws.env()
            )
            self.assertEqual(r3.returncode, 1)


# ---------------------------------------------------------------------------
# Feature 30: aarch64 Cross-Compile & Poco F1 ELF/ABI Checks (Boundary / Error)
# ---------------------------------------------------------------------------
@tier(2)
@feature(30)
class TestTier2Aarch64Target(unittest.TestCase):
    def test_supports_native_abis_rejects_x86_only_apk_on_aarch64(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform', 'shiraz-apk')
        from shiraz.architecture import supports_native_abis

        self.assertFalse(supports_native_abis(['x86_64', 'armeabi-v7a'], 'aarch64'))

    def test_poco_f1_4kib_vs_16kib_page_copy_load_boundary(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform', 'shiraz-apk')
        from shiraz.architecture import elf_needs_copy_load

        self.assertFalse(elf_needs_copy_load(4096, page_size=4096))
        self.assertTrue(elf_needs_copy_load(4096, page_size=16384))
        self.assertFalse(elf_needs_copy_load(65536, page_size=16384))

    def test_aarch64_elf_inspector_rejects_corrupt_arm64_binary(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-platform', 'shiraz-apk')
        from shiraz.elf import ElfError, inspect_elf

        bad = bytearray(fixtures.build_elf(bits=64, machine=183))
        struct.pack_into('<Q', bad, 40, 0xFFFFFFFF)
        with self.assertRaises(ElfError):
            inspect_elf(bytes(bad))

    def test_glibc_max_version_2_42_gate(self) -> None:
        adapters.require_rust_crate_verified('shiraz-types', 'shiraz-apk')
        from shiraz.elf import inspect_elf

        gcc = shutil.which('aarch64-linux-gnu-gcc')
        readelf = shutil.which('readelf')
        if not gcc or not readelf:
            self.fail('aarch64-linux-gnu-gcc and readelf are required for GLIBC gate test')

        def disallowed(syms: list[str]) -> list[str]:
            bad: list[str] = []
            for sym in syms:
                m = re.fullmatch(r'GLIBC_(\d+)\.(\d+)(?:\.(\d+))?', sym)
                if m and (int(m.group(1)), int(m.group(2))) > (2, 42):
                    bad.append(sym)
            return bad

        with fixtures.TempWorkspace() as ws:
            c_src = ws.root / 'probe.c'
            elf_out = ws.root / 'probe_aarch64'
            c_src.write_text('#include <stdio.h>\nint main(void){puts("ok");return 0;}\n')
            comp = subprocess.run(
                [gcc, str(c_src), '-o', str(elf_out)],
                capture_output=True,
                text=True,
                timeout=30.0,
            )
            self.assertEqual(comp.returncode, 0, comp.stderr)
            rep = inspect_elf(elf_out.read_bytes())
            self.assertEqual(rep['bits'], 64)
            self.assertEqual(rep['machine'], 183)
            self.assertIn('libc.so.6', rep['needed'])
            targets = [elf_out]
            target_root = adapters.RUST_ROOT / 'target' / 'aarch64-unknown-linux-gnu'
            for prof in ('debug', 'release'):
                for bname in ('shiraz-cli', 'shiraz-daemon', 'shiraz-sandbox-exec'):
                    cand = target_root / prof / bname
                    if cand.is_file():
                        targets.append(cand)
            for bin_path in targets:
                rv = subprocess.run(
                    [readelf, '-V', str(bin_path)],
                    capture_output=True,
                    text=True,
                    timeout=10.0,
                )
                self.assertEqual(rv.returncode, 0, rv.stderr)
                syms = re.findall(r'GLIBC_\d+\.\d+(?:\.\d+)?', rv.stdout)
                self.assertTrue(syms, f'No GLIBC_* symbols found in {bin_path}')
                self.assertEqual(disallowed(syms), [], f'{bin_path} GLIBC > 2.42: {syms}')

    def test_resolve_label_under_5ms_on_arm64_apk_or_host_apk(self) -> None:
        from shiraz.app_icon import resolve_label

        arsc = fixtures.build_arsc_table(
            ['Delta Chat'], [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)})]
        )
        with fixtures.TempWorkspace() as ws:
            env = ws.env()
            synth_apk = fixtures.build_apk(
                ws.root / 'dc-synth.apk',
                manifest_bytes=fixtures.build_axml_manifest(label_res_id=0x7F010000),
                arsc_bytes=arsc,
                extra_files={'lib/arm64-v8a/libdc.so': fixtures.build_elf_arch_stub(183)},
            )
            if adapters.get_active_mode() in ('rust', 'parity'):
                if fixtures.DELTACHAT_APK.is_file():
                    adapters.run_cli(['label', str(fixtures.DELTACHAT_APK)], env=env)
                    res_dc = adapters.run_cli(['label', str(fixtures.DELTACHAT_APK)], env=env)
                    self.assertEqual(res_dc.returncode, 0, res_dc.stderr)
                    self.assertTrue(bool(json.loads(res_dc.stdout)['label']))
                    if adapters.rust_profile() == 'release':
                        self.assertLess(res_dc.elapsed_ms, 5.0)
                    else:
                        self.assertLess(res_dc.elapsed_ms, 50.0)
                adapters.run_cli(['label', str(synth_apk)], env=env)
                res = adapters.run_cli(['label', str(synth_apk)], env=env)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual(json.loads(res.stdout)['label'], 'Delta Chat')
                self.assertLess(res.elapsed_ms, 5.0)
            else:
                if fixtures.DELTACHAT_APK.is_file():
                    lbl_dc = resolve_label(fixtures.DELTACHAT_APK)
                    self.assertTrue(bool(lbl_dc))
                resolve_label(synth_apk)
                t0 = time.perf_counter()
                lbl = resolve_label(synth_apk)
                elapsed = (time.perf_counter() - t0) * 1000.0
                self.assertEqual(lbl, 'Delta Chat')
                self.assertLess(elapsed, 5.0)
