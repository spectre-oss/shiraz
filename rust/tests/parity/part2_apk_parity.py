#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Differential parity tests comparing Rust `shiraz-apk` against Python `shiraz`."""

import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "src"))
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests"))

from shiraz.android_attributes import ANDROID_ATTRIBUTE_NAMES
from shiraz.apk import Dex as PyDex, FormatError, inspect_apk as py_inspect_apk
from shiraz.app_icon import (
    ResourceTable as PyResourceTable,
    extract_icon as py_extract_icon,
    resolve_label as py_resolve_label,
)
from shiraz.elf import ElfError, inspect_elf as py_inspect_elf
from shiraz.manifest import ANDROID, ManifestError, inspect_manifest as py_inspect_manifest
from shiraz.manifest_flags import (
    normalize as py_normalize_flags,
    resolve_boolean as py_resolve_boolean,
    select as py_select_flag,
)
from shiraz.runtime import (
    application_metadata as py_application_metadata,
    properties_text as py_properties_text,
    registry_metadata as py_registry_metadata,
)

import test_app_icon
import test_apk
import test_elf
import test_manifest

RUST_ROOT = Path(__file__).resolve().parents[2]
DELTACHAT_APK = Path(os.environ.get("SHIRAZ_TEST_DELTACHAT_APK", ""))
OSMAND_APK = Path(os.environ.get("SHIRAZ_TEST_OSMAND_APK", ""))


class ApkParityTests(unittest.TestCase):
    proc = None
    release_proc = None

    @classmethod
    def _spawn_example(cls, release: bool, env_overrides: dict | None = None) -> subprocess.Popen:
        cmd = [
            "cargo",
            "build",
            "--manifest-path",
            str(RUST_ROOT / "Cargo.toml"),
            "-p",
            "shiraz-apk",
            "--example",
            "apk_parity",
        ]
        if release:
            cmd.append("--release")
        build = subprocess.run(cmd, cwd=str(RUST_ROOT), capture_output=True, text=True, check=False)
        if build.returncode != 0:
            raise RuntimeError(f"Failed to build apk_parity (release={release}):\n{build.stderr}")
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(RUST_ROOT / "target")))
        profile = "release" if release else "debug"
        exe = (
            target_dir
            / profile
            / "examples"
            / ("apk_parity.exe" if os.name == "nt" else "apk_parity")
        )
        if not exe.is_file():
            raise RuntimeError(f"Missing apk_parity binary at {exe}")
        env = os.environ.copy()
        if env_overrides:
            env.update(env_overrides)
        return subprocess.Popen(
            [str(exe)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            cwd=str(RUST_ROOT),
            env=env,
        )

    @classmethod
    def setUpClass(cls) -> None:
        cls.proc = cls._spawn_example(release=False)

    @classmethod
    def tearDownClass(cls) -> None:
        for p in (cls.proc, cls.release_proc):
            if p is not None:
                try:
                    if p.stdin:
                        p.stdin.close()
                    if p.stdout:
                        p.stdout.close()
                    if p.stderr:
                        p.stderr.close()
                    p.wait(timeout=5)
                except Exception:
                    p.kill()
                    p.wait(timeout=5)

    @classmethod
    def _ensure_release_proc(cls) -> subprocess.Popen:
        if cls.release_proc is None or cls.release_proc.poll() is not None:
            cls.release_proc = cls._spawn_example(release=True)
        return cls.release_proc

    def _call_proc(self, proc: subprocess.Popen, payload: dict) -> dict:
        assert proc.stdin is not None and proc.stdout is not None
        proc.stdin.write(json.dumps(payload, allow_nan=False) + "\n")
        proc.stdin.flush()
        line = proc.stdout.readline()
        if not line:
            err = proc.stderr.read() if proc.stderr else ""
            self.fail(f"apk_parity exited prematurely: {err}")
        return json.loads(line)

    def call(self, payload: dict) -> dict:
        assert self.proc is not None
        return self._call_proc(self.proc, payload)

    def test_android_attributes_legacy_parity_and_sdk_33_extensions(self):
        rs = self.call({"op": "android_attributes"})
        self.assertTrue(rs["ok"])
        rs_map = {int(k): v for k, v in rs["entries"]}
        # The Python reference covers the original 1,361 entries. Rust also
        # supports SDK 27–33. Verify every legacy ID, plus the extended range.
        self.assertEqual(len(ANDROID_ATTRIBUTE_NAMES), 1361)
        self.assertEqual(len(rs_map), 1509)
        self.assertEqual(len(rs["entries"]), len(rs_map))
        legacy = {key: rs_map[key] for key in ANDROID_ATTRIBUTE_NAMES}
        self.assertEqual(legacy, ANDROID_ATTRIBUTE_NAMES)
        added = rs_map.keys() - legacy.keys()
        self.assertEqual(len(added), 148)
        self.assertEqual(rs_map[min(added)], "cantSaveState")
        self.assertEqual(rs_map[max(added)], "backdropColor")

    def test_target_31_requires_explicit_activity_export(self):
        manifest = (
            f'<manifest xmlns:android="{ANDROID}" package="example.app">'
            '<uses-sdk android:targetSdkVersion="31"/>'
            '<application><activity android:name=".Main"><intent-filter>'
            '<action android:name="android.intent.action.MAIN"/>'
            '</intent-filter></activity></application></manifest>'
        ).encode()
        rs = self.call({"op": "inspect_manifest", "hex": manifest.hex()})
        self.assertFalse(rs["ok"])
        self.assertIn("requires android:exported", rs["error"])

    def test_elf_parity(self):
        for bits in (32, 64):
            blob = test_elf.elf_fixture(bits)
            py = py_inspect_elf(blob)
            rs = self.call({"op": "inspect_elf", "hex": blob.hex()})
            self.assertTrue(rs["ok"], rs)
            self.assertEqual(rs["report"], py)
        for bad in (b"", b"\x7fELF", b"not elf" * 20):
            with self.assertRaises(ElfError):
                py_inspect_elf(bad)
            self.assertFalse(self.call({"op": "inspect_elf", "hex": bad.hex()})["ok"])

    def test_dex_and_synthetic_apk_parity(self):
        dex_bytes = test_apk.dex_fixture()
        py_dex = PyDex(dex_bytes)
        rs_dex = self.call({"op": "inspect_dex", "hex": dex_bytes.hex()})
        self.assertTrue(rs_dex["ok"])
        self.assertEqual(rs_dex["types"], py_dex.types)
        self.assertEqual(rs_dex["methods"], py_dex.methods)
        self.assertEqual(rs_dex["fields"], py_dex.fields)
        self.assertEqual(sorted(rs_dex["defined"]), sorted(py_dex.defined))

        with tempfile.TemporaryDirectory() as tmp:
            apk = Path(tmp) / "sample.apk"
            with zipfile.ZipFile(apk, "w") as z:
                z.writestr("AndroidManifest.xml", b'<manifest package="sample.app"/>')
                z.writestr("classes.dex", dex_bytes)
                z.writestr("classes2.dex", dex_bytes)
            py_rep = py_inspect_apk(apk)
            rs_rep = self.call({"op": "inspect_apk", "path": str(apk), "require_dex": True})
            self.assertTrue(rs_rep["ok"], rs_rep)
            self.assertEqual(rs_rep["report"], py_rep)

            # Negative cases
            bad_apk = Path(tmp) / "bad.apk"
            with zipfile.ZipFile(bad_apk, "w") as z:
                z.writestr("AndroidManifest.xml", b'<manifest package="sample.app"/>')
                z.writestr("classes.dex", dex_bytes)
                z.writestr("../escape", b"x")
            with self.assertRaises(FormatError):
                py_inspect_apk(bad_apk)
            self.assertFalse(self.call({"op": "inspect_apk", "path": str(bad_apk)})["ok"])

    def test_manifest_binary_and_plain_parity(self):
        fixtures = [
            test_manifest.binary_fixture(utf8=True),
            test_manifest.binary_fixture(utf8=False),
            test_manifest.binary_fixture(
                utf8=True,
                label_reference=True,
                service_metadata=True,
                activity_config=True,
                launch_mode=2,
                themes=True,
                package_metadata=True,
                filter_priority=(0x10, 0xFFFFFF9C),
            ),
            test_manifest.binary_fixture(
                utf8=False,
                label_reference=True,
                service_metadata=True,
                activity_config=True,
                launch_mode=4,
                themes=True,
                package_metadata=True,
                filter_priority=(0x11, 0x7FFFFFFF),
            ),
            (
                f'<manifest xmlns:android="{ANDROID}" package="example.app" android:versionName="1.2 – café" android:versionCode="4294967295" android:versionCodeMajor="2" android:installLocation="preferExternal">'
                '<uses-sdk android:minSdkVersion="21" android:targetSdkVersion="34"/>'
                '<uses-feature android:name="test.camera" android:required="false" android:version="2"/>'
                '<uses-feature android:glEsVersion="0x00030000"/>'
                '<feature-group><uses-feature android:name="test.touch"/></feature-group>'
                '<uses-configuration android:reqTouchScreen="finger" android:reqHardKeyboard="true"/>'
                '<permission android:name="example.app.LOCAL" android:protectionLevel="signature"/>'
                '<uses-permission android:name="example.app.LOCAL"/>'
                '<instrumentation android:name=".Runner" android:targetPackage="test.target" android:functionalTest="true"/>'
                '<application android:name="Application" android:label="A &amp; B" android:process=":app" android:permission="example.app.LOCAL" android:directBootAware="true" android:appCategory="productivity" android:uiOptions="splitActionBarWhenNarrow">'
                '<activity android:name=".Main" android:enabled="false" android:exported="true" android:parentActivityName=".Parent" android:screenOrientation="portrait" android:configChanges="orientation|screenSize|uiMode">'
                '<intent-filter android:priority="-100"><action android:name="android.intent.action.MAIN"/><category android:name="android.intent.category.LAUNCHER"/><data android:scheme="https" android:host="example.test" android:mimeType="text/plain"/></intent-filter>'
                '<meta-data android:name="flag" android:value="true"/>'
                '</activity>'
                '<activity-alias android:name=".Alias" android:targetActivity=".Main" android:exported="true"><intent-filter><action android:name="android.intent.action.MAIN"/><category android:name="android.intent.category.LAUNCHER"/></intent-filter></activity-alias>'
                '<service android:name=".Worker" android:foregroundServiceType="location|mediaPlayback"/>'
                '<receiver android:name=".Recv"/>'
                '<provider android:name=".Prov" android:authorities="example.app.prov" android:readPermission="example.app.READ"/>'
                '</application></manifest>'
            ).encode("utf-8"),
            (
                f'<manifest xmlns:android="{ANDROID}" package="p.pkg">'
                '<application android:directBootAware="">'
                '<activity android:name=".A1"/>'
                '<activity android:name=".A2" android:directBootAware=""/>'
                '<service android:name=".S1"/>'
                '<receiver android:name=".R1"/>'
                '</application></manifest>'
            ).encode("utf-8"),
            (
                f'<manifest xmlns:android="{ANDROID}" package="p.pkg">'
                '<application android:directBootAware="true">'
                '<activity android:name=".A3" android:directBootAware=""/>'
                '</application></manifest>'
            ).encode("utf-8"),
            (
                f'<manifest xmlns:android="{ANDROID}" package="p.pkg">'
                '<application>'
                '<activity android:name=".A4" android:directBootAware=""/>'
                '</application></manifest>'
            ).encode("utf-8"),
            (
                f'<manifest xmlns:android="{ANDROID}" package="p.ws">'
                '<application android:label="a\nb\tc\r\nd\re" '
                'android:name="A\n&#10;B\t&#9;C\r\n&#13;&#10;D\r&#xFDD0;&#x10FFFF;"/>'
                '</manifest>'
            ).encode("utf-8"),
            self._axml_metadata_no_index_fixture(),
        ]
        for raw in fixtures:
            py = py_inspect_manifest(raw)
            rs = self.call({"op": "inspect_manifest", "hex": raw.hex()})
            self.assertTrue(rs["ok"], rs)
            # Rust also keeps grouped URI rules; the Python reference has no such field.
            for activity in rs["manifest"]["activities"]:
                for intent_filter in activity["filters"]:
                    intent_filter.pop("uri_data", None)
            self.assertEqual(rs["manifest"], py)

            py_meta = py_application_metadata(py, "/app.apk", "/data")
            py_meta_str = {k: (None if v is None else str(v)) for k, v in py_meta.items()}
            rs_meta = self.call(
                {
                    "op": "application_metadata",
                    "manifest": py,
                    "source_dir": "/app.apk",
                    "data_dir": "/data",
                }
            )
            self.assertTrue(rs_meta["ok"], rs_meta)
            self.assertEqual(rs_meta["values"], py_meta_str)
            self.assertEqual(rs_meta["properties"], py_properties_text(py_meta))

        for bad in (
            b"",
            b"not XML",
            b"<manifest/>",
            b'<!DOCTYPE manifest [<!ENTITY a "x">]><manifest package="&a;"/>',
            b'<manifest package="p"><application label="a&#x0;b"/></manifest>',
            b'<manifest package="p"><application label="a&#x1;b"/></manifest>',
            b'<manifest package="p"><application label="a&#11;b"/></manifest>',
            b'<manifest package="p"><application label="a&#xFFFE;b"/></manifest>',
            b'<manifest package="p"><application label="a&#+10;b"/></manifest>',
            b'<manifest package="p"><application label="a&#x+A;b"/></manifest>',
            b'<manifest package="p"><application label="a\x01b"/></manifest>',
            '<manifest package="p"><application label="a\ufffeb"/></manifest>'.encode("utf-8"),
        ):
            with self.assertRaises(ManifestError):
                py_inspect_manifest(bad)
            self.assertFalse(self.call({"op": "inspect_manifest", "hex": bad.hex()})["ok"])

    @staticmethod
    def _axml_metadata_no_index_fixture() -> bytes:
        strings = [
            ANDROID,
            "manifest",
            "package",
            "sample.meta",
            "application",
            "meta-data",
            "name",
            "k",
            "value",
        ]
        idx = {s: i for i, s in enumerate(strings)}

        def start_elem(tag: str, attrs: list[tuple[int, str, int, int, int]]) -> bytes:
            body = bytearray(
                struct.pack("<IIHHHHHH", 0xFFFFFFFF, idx[tag], 20, 20, len(attrs), 0, 0, 0)
            )
            for ns, name, raw, dtype, data in attrs:
                body += struct.pack("<IIIHBBI", ns, idx[name], raw, 8, 0, dtype, data)
            return struct.pack("<HHIII", 0x0102, 16, 16 + len(body), 1, 0xFFFFFFFF) + bytes(body)

        def end_elem(tag: str) -> bytes:
            return struct.pack("<HHIIIII", 0x0103, 16, 24, 1, 0xFFFFFFFF, 0xFFFFFFFF, idx[tag])

        chunks = (
            start_elem(
                "manifest", [(0xFFFFFFFF, "package", idx["sample.meta"], 3, idx["sample.meta"])]
            )
            + start_elem("application", [])
            + start_elem(
                "meta-data",
                [
                    (0, "name", idx["k"], 3, idx["k"]),
                    (0, "value", 0xFFFFFFFF, 3, 0xFFFFFFFF),
                ],
            )
            + end_elem("meta-data")
            + end_elem("application")
            + end_elem("manifest")
        )
        pooled = test_app_icon.pool(strings, utf8=False)
        return struct.pack("<HHI", 3, 8, 8 + len(pooled) + len(chunks)) + pooled + chunks

    @staticmethod
    def _patch_zip_name(blob: bytes, old: bytes, new: bytes) -> bytes:
        assert len(old) == len(new)
        count = blob.count(old)
        assert count >= 2, f"expected >=2 occurrences of {old!r}, got {count}"
        return blob.replace(old, new)

    @staticmethod
    def _append_cd_extra_zip32(blob: bytes, entry_name: bytes, extra_chunk: bytes) -> bytes:
        data = bytearray(blob)
        eocd = data.rfind(b"PK\x05\x06")
        assert eocd != -1
        count = struct.unpack_from("<H", data, eocd + 10)[0]
        pos = struct.unpack_from("<I", data, eocd + 16)[0]
        target_pos = None
        for _ in range(count):
            assert data[pos : pos + 4] == b"PK\x01\x02"
            nlen, elen, clen = struct.unpack_from("<HHH", data, pos + 28)
            if bytes(data[pos + 46 : pos + 46 + nlen]) == entry_name:
                target_pos = pos
                break
            pos += 46 + nlen + elen + clen
        assert target_pos is not None
        nlen, elen = struct.unpack_from("<HH", data, target_pos + 28)
        insert_at = target_pos + 46 + nlen + elen
        struct.pack_into("<H", data, target_pos + 30, elen + len(extra_chunk))
        data[insert_at:insert_at] = extra_chunk
        eocd2 = data.rfind(b"PK\x05\x06")
        old_cd_size = struct.unpack_from("<I", data, eocd2 + 12)[0]
        struct.pack_into("<I", data, eocd2 + 12, old_cd_size + len(extra_chunk))
        return bytes(data)

    @classmethod
    def _make_cd_zip64_sentinel(
        cls, blob: bytes, entry_name: bytes, override_uncomp: int | None = None
    ) -> bytes:
        data = bytearray(blob)
        eocd = data.rfind(b"PK\x05\x06")
        count = struct.unpack_from("<H", data, eocd + 10)[0]
        pos = struct.unpack_from("<I", data, eocd + 16)[0]
        target_pos = None
        for _ in range(count):
            nlen, elen, clen = struct.unpack_from("<HHH", data, pos + 28)
            if bytes(data[pos + 46 : pos + 46 + nlen]) == entry_name:
                target_pos = pos
                break
            pos += 46 + nlen + elen + clen
        assert target_pos is not None
        comp_size, uncomp_size = struct.unpack_from("<II", data, target_pos + 20)
        if override_uncomp is not None:
            uncomp_size = override_uncomp
        struct.pack_into("<II", data, target_pos + 20, 0xFFFFFFFF, 0xFFFFFFFF)
        extra = struct.pack("<HHQQ", 0x0001, 16, uncomp_size, comp_size)
        return cls._append_cd_extra_zip32(bytes(data), entry_name, extra)

    def test_icon_label_flags_and_metadata_parity(self):
        arsc = test_app_icon.table(
            ["res/a.png", "res/b.webp", "Bonjour", "Hello"],
            [
                test_app_icon.type_chunk(1, {0: (3, 0, False)}, density=240),
                test_app_icon.type_chunk(1, {0: (3, 1, True)}, density=640, flags=2),
                test_app_icon.type_chunk(3, {0: (3, 2, False)}, language=b"fr\0\0"),
                test_app_icon.type_chunk(3, {0: (3, 3, False), 1: (1, 0x7F030000, True)}),
            ],
        )
        manifest_bytes = test_app_icon.manifest(0x7F010000, 0x7F030001)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            apk = root / "app.apk"
            with zipfile.ZipFile(apk, "w") as z:
                z.writestr("AndroidManifest.xml", manifest_bytes)
                z.writestr("resources.arsc", arsc)
                z.writestr("res/a.png", test_app_icon.PNG)
                z.writestr("res/b.webp", test_app_icon.WEBP)

            py_lbl = py_resolve_label(apk)
            rs_lbl = self.call({"op": "resolve_label", "path": str(apk)})
            self.assertTrue(rs_lbl["ok"], rs_lbl)
            self.assertEqual(rs_lbl["label"], py_lbl)

            py_out = root / "py_icon"
            rs_out = root / "rs_icon"
            py_rec = py_extract_icon(apk, py_out)
            rs_rec = self.call({"op": "extract_icon", "path": str(apk), "output_dir": str(rs_out)})
            self.assertTrue(rs_rec["ok"], rs_rec)
            self.assertEqual(rs_rec["record"], py_rec)
            self.assertEqual((rs_out / "icon.json").read_text(), (py_out / "icon.json").read_text())
            self.assertEqual(
                (rs_out / py_rec["image"]).read_bytes(), (py_out / py_rec["image"]).read_bytes()
            )

            # Adaptive icon parity
            adaptive = test_app_icon.binary_xml(
                [
                    (
                        "adaptive-icon",
                        [],
                        [
                            ("background", [("drawable", test_app_icon.COLOR, 0xFF336699)], []),
                            ("foreground", [("drawable", test_app_icon.REF, 0x7F020001)], []),
                        ],
                    )
                ]
            )
            bitmap = test_app_icon.binary_xml(
                [("bitmap", [("src", test_app_icon.REF, 0x7F020003)], [])]
            )
            ad_arsc = test_app_icon.table(
                ["res/adaptive.xml", "res/fg.png", "res/bitmap.xml"],
                [
                    test_app_icon.type_chunk(1, {0: (3, 0, False)}, density=0xFFFE),
                    test_app_icon.type_chunk(
                        2, {1: (1, 0x7F020002, True), 2: (3, 2, False), 3: (3, 1, False)}
                    ),
                ],
            )
            ad_apk = root / "adaptive.apk"
            with zipfile.ZipFile(ad_apk, "w") as z:
                z.writestr("AndroidManifest.xml", manifest_bytes)
                z.writestr("resources.arsc", ad_arsc)
                z.writestr("res/adaptive.xml", adaptive)
                z.writestr("res/fg.png", test_app_icon.PNG)
                z.writestr("res/bitmap.xml", bitmap)
            py_ad_out = root / "py_ad"
            rs_ad_out = root / "rs_ad"
            py_ad_rec = py_extract_icon(ad_apk, py_ad_out)
            rs_ad_rec = self.call(
                {"op": "extract_icon", "path": str(ad_apk), "output_dir": str(rs_ad_out)}
            )
            self.assertTrue(rs_ad_rec["ok"], rs_ad_rec)
            self.assertEqual(rs_ad_rec["record"], py_ad_rec)
            self.assertEqual(
                (rs_ad_out / "icon.json").read_text(), (py_ad_out / "icon.json").read_text()
            )

            # Manifest flags + application_metadata + registry_metadata parity
            flag_arsc = test_app_icon.table(
                [":worker"],
                [
                    test_app_icon.type_chunk(
                        1, {0: (18, 1, False), 1: (18, 0, False), 2: (3, 0, False)}
                    )
                ],
            )
            flag_apk = root / "flags.apk"
            dex_bytes = test_apk.dex_fixture()
            flag_manifest_xml = (
                f'<manifest xmlns:android="{ANDROID}" package="org.example.app" android:versionCode="7" android:versionName="1.0">'
                '<uses-sdk android:minSdkVersion="21"/>'
                '<application android:label="ExampleApp">'
                '<activity android:name="org.example.app.Main"><intent-filter><action android:name="android.intent.action.MAIN"/><category android:name="android.intent.category.LAUNCHER"/></intent-filter></activity>'
                '<service android:name=".Svc" android:enabled="@0x7f010000" android:exported="@0x7f010001" android:process="@0x7f010002"/>'
                '</application></manifest>'
            ).encode("utf-8")
            with zipfile.ZipFile(flag_apk, "w") as z:
                z.writestr("AndroidManifest.xml", flag_manifest_xml)
                z.writestr("resources.arsc", flag_arsc)
                z.writestr("classes.dex", dex_bytes)

            py_m = py_inspect_manifest(flag_manifest_xml)
            py_norm = py_normalize_flags(flag_apk, py_m)
            rs_norm = self.call(
                {"op": "normalize_manifest_flags", "path": str(flag_apk), "manifest": py_m}
            )
            self.assertTrue(rs_norm["ok"], rs_norm)
            self.assertEqual(rs_norm["manifest"], py_norm)

            py_meta = py_application_metadata(py_m, flag_apk, "/data/apps/org.example.app")
            rs_meta = self.call(
                {
                    "op": "application_metadata",
                    "apk_path": str(flag_apk),
                    "manifest": py_m,
                    "source_dir": str(flag_apk),
                    "data_dir": "/data/apps/org.example.app",
                }
            )
            self.assertTrue(rs_meta["ok"], rs_meta)
            self.assertEqual(rs_meta["properties"], py_properties_text(py_meta))

            # Select & resolve_boolean
            self.assertEqual(
                tuple(
                    (
                        self.call(
                            {
                                "op": "select_flag",
                                "arsc_hex": flag_arsc.hex(),
                                "ident": 0x7F010000,
                                "sdk": 27,
                                "ui_type": 1,
                            }
                        )["kind"],
                        self.call(
                            {
                                "op": "select_flag",
                                "arsc_hex": flag_arsc.hex(),
                                "ident": 0x7F010000,
                                "sdk": 27,
                                "ui_type": 1,
                            }
                        )["value"],
                    )
                ),
                py_select_flag(PyResourceTable(flag_arsc), 0x7F010000),
            )
            self.assertEqual(
                self.call(
                    {"op": "resolve_flag_boolean", "arsc_hex": flag_arsc.hex(), "ident": 0x7F010001}
                )["value"],
                py_resolve_boolean(PyResourceTable(flag_arsc), 0x7F010001),
            )

            # registry_metadata parity (compare against expected properties excluding ROOT path difference)
            py_rep = py_inspect_apk(flag_apk)
            from shiraz import runtime as py_runtime
            from unittest.mock import patch

            with patch.object(py_runtime, "ROOT", Path("/tmp/shiraz-root")):
                py_reg = py_registry_metadata(flag_apk, py_rep, "org.fdroid.fdroid")
            rs_reg = self.call(
                {
                    "op": "registry_metadata",
                    "path": str(flag_apk),
                    "data_dir": "/tmp/shiraz-root/data/apps/org.example.app",
                    "installer": "org.fdroid.fdroid",
                }
            )
            self.assertTrue(rs_reg["ok"], rs_reg)
            self.assertEqual(rs_reg["properties"], py_properties_text(py_reg))

    def test_real_apks_parity_and_resolve_label_under_5ms(self):
        rel = self._ensure_release_proc()
        for apk_path in (DELTACHAT_APK, OSMAND_APK):
            if not apk_path.is_file():
                continue
            with self.subTest(apk=apk_path.name):
                py_lbl = py_resolve_label(apk_path)
                rs_lbl = self._call_proc(
                    rel, {"op": "resolve_label", "path": str(apk_path), "warmup": True}
                )
                self.assertTrue(rs_lbl["ok"], rs_lbl)
                self.assertEqual(rs_lbl["label"], py_lbl)
                self.assertLess(
                    rs_lbl["elapsed_ms"],
                    5.0,
                    f"resolve_label on {apk_path.name} took {rs_lbl['elapsed_ms']:.3f} ms (>= 5 ms)",
                )

                # Inspect + manifest flags + application_metadata + icon parity
                py_rep = py_inspect_apk(apk_path)
                rs_rep = self.call(
                    {"op": "inspect_apk", "path": str(apk_path), "require_dex": True}
                )
                self.assertTrue(rs_rep["ok"], rs_rep)
                self.assertEqual(rs_rep["report"], py_rep)

                py_norm = py_normalize_flags(apk_path, py_rep["manifest"])
                rs_norm = self.call(
                    {
                        "op": "normalize_manifest_flags",
                        "path": str(apk_path),
                        "manifest": py_rep["manifest"],
                    }
                )
                self.assertTrue(rs_norm["ok"], rs_norm)
                self.assertEqual(rs_norm["manifest"], py_norm)

                py_meta = py_application_metadata(py_rep["manifest"], apk_path, "/data/app")
                rs_meta = self.call(
                    {
                        "op": "application_metadata",
                        "apk_path": str(apk_path),
                        "manifest": py_rep["manifest"],
                        "source_dir": str(apk_path),
                        "data_dir": "/data/app",
                    }
                )
                self.assertTrue(rs_meta["ok"], rs_meta)
                self.assertEqual(rs_meta["properties"], py_properties_text(py_meta))

                with tempfile.TemporaryDirectory() as tmp:
                    py_out = Path(tmp) / "py"
                    rs_out = Path(tmp) / "rs"
                    py_rec = py_extract_icon(apk_path, py_out)
                    rs_rec = self.call(
                        {"op": "extract_icon", "path": str(apk_path), "output_dir": str(rs_out)}
                    )
                    self.assertTrue(rs_rec["ok"], rs_rec)
                    self.assertEqual(rs_rec["record"], py_rec)
                    self.assertEqual(
                        (rs_out / "icon.json").read_text(), (py_out / "icon.json").read_text()
                    )
                    for key in ("image", "background", "foreground"):
                        if key in py_rec:
                            self.assertEqual(
                                (rs_out / py_rec[key]).read_bytes(),
                                (py_out / py_rec[key]).read_bytes(),
                            )

    def test_zip_duplicate_and_zip64_parity(self):
        dex_bytes = test_apk.dex_fixture()
        arsc = test_app_icon.table(
            ["res/a.png", "Zip64Label"],
            [
                test_app_icon.type_chunk(1, {0: (3, 0, False)}, density=160),
                test_app_icon.type_chunk(2, {0: (18, 1, False)}),
                test_app_icon.type_chunk(3, {0: (3, 1, False)}),
            ],
        )
        manifest_axml = test_app_icon.manifest(0x7F010000, 0x7F030000)
        flag_manifest = py_inspect_manifest(
            (
                f'<manifest xmlns:android="{ANDROID}" package="sample.app">'
                '<application><service android:name=".Svc" android:enabled="@0x7f020000"/></application>'
                '</manifest>'
            ).encode("utf-8")
        )

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            # 1. Duplicate entry parity across res/a.txt, AndroidManifest.xml, classes.dex, resources.arsc
            cases = [
                ("dup_res.apk", b"res/b.txt", b"res/a.txt", False),
                ("dup_manifest.apk", b"AndroidManifest.xm1", b"AndroidManifest.xml", False),
                ("dup_dex.apk", b"classes.de1", b"classes.dex", False),
                ("dup_arsc.apk", b"resources.ars1", b"resources.arsc", True),
            ]
            for fname, old_name, new_name, check_flags in cases:
                apk = root / fname
                with zipfile.ZipFile(apk, "w", compression=zipfile.ZIP_STORED) as z:
                    z.writestr("AndroidManifest.xml", manifest_axml)
                    z.writestr("resources.arsc", arsc)
                    z.writestr("classes.dex", dex_bytes)
                    z.writestr("res/a.png", test_app_icon.PNG)
                    z.writestr("res/a.txt", b"1")
                    z.writestr(old_name.decode("ascii"), b"payload")
                apk.write_bytes(self._patch_zip_name(apk.read_bytes(), old_name, new_name))

                with self.assertRaises(FormatError):
                    py_inspect_apk(apk)
                self.assertFalse(self.call({"op": "inspect_apk", "path": str(apk)})["ok"])

                if check_flags:
                    with self.assertRaises(Exception):
                        py_normalize_flags(apk, flag_manifest)
                    self.assertFalse(
                        self.call(
                            {
                                "op": "normalize_manifest_flags",
                                "path": str(apk),
                                "manifest": flag_manifest,
                            }
                        )["ok"]
                    )

            # 0x7075 Unicode Path Extra Field duplicate collision
            alias_apk = root / "dup_7075.apk"
            with zipfile.ZipFile(alias_apk, "w", compression=zipfile.ZIP_STORED) as z:
                z.writestr("AndroidManifest.xml", manifest_axml)
                z.writestr("alias_manifest_name", manifest_axml)
                z.writestr("classes.dex", dex_bytes)
            raw_alias = b"alias_manifest_name"
            target_name = b"AndroidManifest.xml"
            extra_7075 = (
                struct.pack(
                    "<HHBI", 0x7075, 5 + len(target_name), 1, zlib.crc32(raw_alias) & 0xFFFFFFFF
                )
                + target_name
            )
            alias_apk.write_bytes(
                self._append_cd_extra_zip32(alias_apk.read_bytes(), raw_alias, extra_7075)
            )
            with self.assertRaises(FormatError):
                py_inspect_apk(alias_apk)
            self.assertFalse(self.call({"op": "inspect_apk", "path": str(alias_apk)})["ok"])

            # 2. Compact CD-entry 0xFFFF_FFFF Zip64 sentinel parity
            base_z64 = root / "compact_z64_base.apk"
            with zipfile.ZipFile(base_z64, "w", compression=zipfile.ZIP_STORED) as z:
                z.writestr("AndroidManifest.xml", manifest_axml)
                z.writestr("resources.arsc", arsc)
                z.writestr("res/a.txt", b"1")
                z.writestr("res/b.txt", b"2")
            raw_base = base_z64.read_bytes()
            compact_apk = root / "compact_z64.apk"
            compact_apk.write_bytes(self._make_cd_zip64_sentinel(raw_base, b"resources.arsc"))
            py_lbl = py_resolve_label(compact_apk)
            rs_lbl = self.call({"op": "resolve_label", "path": str(compact_apk)})
            self.assertTrue(rs_lbl["ok"], rs_lbl)
            self.assertEqual(rs_lbl["label"], py_lbl)
            self.assertEqual(py_lbl, "Zip64Label")

            oversized_apk = root / "compact_z64_oversized.apk"
            oversized_apk.write_bytes(
                self._make_cd_zip64_sentinel(
                    raw_base, b"resources.arsc", override_uncomp=64 * 1024 * 1024 + 1
                )
            )
            self.assertFalse(self.call({"op": "resolve_label", "path": str(oversized_apk)})["ok"])

            dup_compact = root / "compact_z64_dup.apk"
            dup_compact.write_bytes(
                self._patch_zip_name(compact_apk.read_bytes(), b"res/b.txt", b"res/a.txt")
            )
            self.assertFalse(self.call({"op": "resolve_label", "path": str(dup_compact)})["ok"])

            # 3. Full Zip64 EOCD + Locator (65,537 entries)
            z64_full = root / "full_65537.apk"
            with zipfile.ZipFile(
                z64_full, "w", compression=zipfile.ZIP_STORED, allowZip64=True
            ) as z:
                z.writestr("AndroidManifest.xml", manifest_axml)
                z.writestr("resources.arsc", arsc)
                for i in range(65_535):
                    z.writestr(f"d/{i}", b"")

            self.assertEqual(py_resolve_label(z64_full), "Zip64Label")
            rs_z64_lbl = self.call({"op": "resolve_label", "path": str(z64_full)})
            self.assertTrue(rs_z64_lbl["ok"], rs_z64_lbl)
            self.assertEqual(rs_z64_lbl["label"], "Zip64Label")

            py_z64_rep = py_inspect_apk(z64_full, require_dex=False)
            rs_z64_rep = self.call(
                {"op": "inspect_apk", "path": str(z64_full), "require_dex": False}
            )
            self.assertTrue(rs_z64_rep["ok"], rs_z64_rep)
            self.assertEqual(rs_z64_rep["report"], py_z64_rep)

            z64_dup = root / "full_65537_dup.apk"
            z64_dup.write_bytes(self._patch_zip_name(z64_full.read_bytes(), b"d/1", b"d/0"))
            with self.assertRaises(FormatError):
                py_inspect_apk(z64_dup, require_dex=False)
            self.assertFalse(
                self.call({"op": "inspect_apk", "path": str(z64_dup), "require_dex": False})["ok"]
            )
            self.assertFalse(self.call({"op": "resolve_label", "path": str(z64_dup)})["ok"])

    def test_fast_inspect_cache_parity(self):
        dex_bytes = test_apk.dex_fixture()
        arsc1 = test_app_icon.table(
            [":worker"],
            [test_app_icon.type_chunk(1, {0: (18, 1, False), 1: (3, 0, False)})],
        )
        manifest_xml = (
            f'<manifest xmlns:android="{ANDROID}" package="org.example.cache" android:versionCode="1">'
            '<application><service android:name=".Svc" android:enabled="@0x7f010000" android:process="@0x7f010001"/></application>'
            '</manifest>'
        ).encode("utf-8")

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cache_home = root / "xdg_cache"
            apk = root / "cached.apk"
            with zipfile.ZipFile(apk, "w", compression=zipfile.ZIP_STORED) as z:
                z.writestr("AndroidManifest.xml", manifest_xml)
                z.writestr("resources.arsc", arsc1)
                z.writestr("classes.dex", dex_bytes)

            proc = self._spawn_example(
                release=False,
                env_overrides={"SHIRAZ_FAST_INSPECT": "1", "XDG_CACHE_HOME": str(cache_home)},
            )
            try:
                py_rep = py_inspect_apk(apk, require_dex=True)
                rs1 = self._call_proc(
                    proc, {"op": "inspect_apk", "path": str(apk), "require_dex": True}
                )
                self.assertTrue(rs1["ok"], rs1)
                self.assertEqual(rs1["report"], py_rep)

                rs_nodex = self._call_proc(
                    proc, {"op": "inspect_apk", "path": str(apk), "require_dex": False}
                )
                self.assertTrue(rs_nodex["ok"], rs_nodex)
                self.assertEqual(rs_nodex["report"], py_rep)

                inspect_files = list((cache_home / "shiraz" / "inspect").glob("*.json"))
                self.assertEqual(len(inspect_files), 2)
                self.assertEqual(list((cache_home / "shiraz" / "inspect").glob(".*.tmp.*")), [])

                py_m = py_inspect_manifest(manifest_xml)
                py_norm = py_normalize_flags(apk, py_m)
                rs_norm1 = self._call_proc(
                    proc, {"op": "normalize_manifest_flags", "path": str(apk), "manifest": py_m}
                )
                self.assertTrue(rs_norm1["ok"], rs_norm1)
                self.assertEqual(rs_norm1["manifest"], py_norm)

                flags_files = list((cache_home / "shiraz" / "manifest_flags").glob("*.json"))
                self.assertEqual(len(flags_files), 1)
                self.assertEqual(
                    list((cache_home / "shiraz" / "manifest_flags").glob(".*.tmp.*")), []
                )

                # Cache hit
                rs2 = self._call_proc(
                    proc, {"op": "inspect_apk", "path": str(apk), "require_dex": True}
                )
                self.assertEqual(rs2["report"], py_rep)
                rs_norm2 = self._call_proc(
                    proc, {"op": "normalize_manifest_flags", "path": str(apk), "manifest": py_m}
                )
                self.assertEqual(rs_norm2["manifest"], py_norm)

                # Corrupt JSON fallback
                for p in inspect_files + flags_files:
                    p.write_text("{corrupt")
                rs3 = self._call_proc(
                    proc, {"op": "inspect_apk", "path": str(apk), "require_dex": True}
                )
                self.assertEqual(rs3["report"], py_rep)
                rs_norm3 = self._call_proc(
                    proc, {"op": "normalize_manifest_flags", "path": str(apk), "manifest": py_m}
                )
                self.assertEqual(rs_norm3["manifest"], py_norm)

                # Invalidate on APK rewrite
                arsc2 = test_app_icon.table(
                    [":worker2"],
                    [test_app_icon.type_chunk(1, {0: (18, 0, False), 1: (3, 0, False)})],
                )
                with zipfile.ZipFile(apk, "w", compression=zipfile.ZIP_STORED) as z:
                    z.writestr("AndroidManifest.xml", manifest_xml)
                    z.writestr("resources.arsc", arsc2)
                    z.writestr("classes.dex", dex_bytes)
                    z.writestr("pad.txt", b"changed")
                py_rep2 = py_inspect_apk(apk, require_dex=True)
                py_norm2 = py_normalize_flags(apk, py_m)
                rs4 = self._call_proc(
                    proc, {"op": "inspect_apk", "path": str(apk), "require_dex": True}
                )
                rs_norm4 = self._call_proc(
                    proc, {"op": "normalize_manifest_flags", "path": str(apk), "manifest": py_m}
                )
                self.assertEqual(rs4["report"], py_rep2)
                self.assertEqual(rs_norm4["manifest"], py_norm2)
            finally:
                if proc.stdin:
                    proc.stdin.close()
                if proc.stdout:
                    proc.stdout.close()
                if proc.stderr:
                    proc.stderr.close()
                proc.wait(timeout=5)

    def test_stub_trailing_and_0x7075_parity(self):
        dex_bytes = test_apk.dex_fixture()
        arsc = test_app_icon.table(
            ["res/a.png", "StubLabel"],
            [
                test_app_icon.type_chunk(1, {0: (3, 0, False)}, density=160),
                test_app_icon.type_chunk(2, {0: (18, 1, False)}),
                test_app_icon.type_chunk(3, {0: (3, 1, False)}),
            ],
        )
        manifest_axml = test_app_icon.manifest(0x7F010000, 0x7F030000)
        flag_manifest = py_inspect_manifest(
            (
                f'<manifest xmlns:android="{ANDROID}" package="sample.stub">'
                '<application><service android:name=".Svc" android:enabled="@0x7f020000"/></application>'
                '</manifest>'
            ).encode("utf-8")
        )

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for comp_name, comp in [
                ("stored", zipfile.ZIP_STORED),
                ("deflated", zipfile.ZIP_DEFLATED),
            ]:
                base = root / f"base_{comp_name}.apk"
                with zipfile.ZipFile(base, "w", compression=comp) as z:
                    z.writestr("AndroidManifest.xml", manifest_axml)
                    z.writestr("resources.arsc", arsc)
                    z.writestr("classes.dex", dex_bytes)
                    z.writestr("res/a.png", test_app_icon.PNG)
                raw = base.read_bytes()

                # 1. Prepended stub bytes (archive_offset > 0)
                for idx, stub in enumerate((b"#!/bin/sh\necho stub\n", b"STUB_BYTES_12345")):
                    stub_apk = root / f"stub_{comp_name}_{idx}.apk"
                    stub_apk.write_bytes(stub + raw)

                    py_lbl = py_resolve_label(stub_apk)
                    rs_lbl = self.call({"op": "resolve_label", "path": str(stub_apk)})
                    self.assertTrue(rs_lbl["ok"], rs_lbl)
                    self.assertEqual(rs_lbl["label"], py_lbl)

                    py_rep = py_inspect_apk(stub_apk)
                    rs_rep = self.call(
                        {"op": "inspect_apk", "path": str(stub_apk), "require_dex": True}
                    )
                    self.assertTrue(rs_rep["ok"], rs_rep)
                    self.assertEqual(rs_rep["report"], py_rep)

                    py_out = root / f"py_stub_{comp_name}_{idx}"
                    rs_out = root / f"rs_stub_{comp_name}_{idx}"
                    py_rec = py_extract_icon(stub_apk, py_out)
                    rs_rec = self.call(
                        {"op": "extract_icon", "path": str(stub_apk), "output_dir": str(rs_out)}
                    )
                    self.assertTrue(rs_rec["ok"], rs_rec)
                    self.assertEqual(rs_rec["record"], py_rec)

                    py_norm = py_normalize_flags(stub_apk, flag_manifest)
                    rs_norm = self.call(
                        {
                            "op": "normalize_manifest_flags",
                            "path": str(stub_apk),
                            "manifest": flag_manifest,
                        }
                    )
                    self.assertTrue(rs_norm["ok"], rs_norm)
                    self.assertEqual(rs_norm["manifest"], py_norm)

                # 2. Trailing bytes after EOCD (<= tail.len())
                for idx, trail in enumerate((b"TRAILING_JUNK", b"\x00" * 64 + b"EXTRA_TRAILER")):
                    trail_apk = root / f"trail_{comp_name}_{idx}.apk"
                    trail_apk.write_bytes(raw + trail)

                    py_lbl = py_resolve_label(trail_apk)
                    rs_lbl = self.call({"op": "resolve_label", "path": str(trail_apk)})
                    self.assertTrue(rs_lbl["ok"], rs_lbl)
                    self.assertEqual(rs_lbl["label"], py_lbl)

                    py_rep = py_inspect_apk(trail_apk)
                    rs_rep = self.call(
                        {"op": "inspect_apk", "path": str(trail_apk), "require_dex": True}
                    )
                    self.assertTrue(rs_rep["ok"], rs_rep)
                    self.assertEqual(rs_rep["report"], py_rep)

            # 3. 0x7075 Unicode Path Extra Field resolution & duplicate rejection in resolve_label
            only_7075 = root / "only_7075.apk"
            with zipfile.ZipFile(only_7075, "w", compression=zipfile.ZIP_STORED) as z:
                z.writestr("alias_manifest_name", manifest_axml)
                z.writestr("alias_arsc_name", arsc)
                z.writestr("classes.dex", dex_bytes)
            b7075 = only_7075.read_bytes()
            for raw_name, target_name in (
                (b"alias_manifest_name", b"AndroidManifest.xml"),
                (b"alias_arsc_name", b"resources.arsc"),
            ):
                extra = (
                    struct.pack(
                        "<HHBI", 0x7075, 5 + len(target_name), 1, zlib.crc32(raw_name) & 0xFFFFFFFF
                    )
                    + target_name
                )
                b7075 = self._append_cd_extra_zip32(b7075, raw_name, extra)
            only_7075.write_bytes(b7075)

            py_lbl = py_resolve_label(only_7075)
            rs_lbl = self.call({"op": "resolve_label", "path": str(only_7075)})
            self.assertTrue(rs_lbl["ok"], rs_lbl)
            self.assertEqual(rs_lbl["label"], py_lbl)
            self.assertEqual(py_lbl, "StubLabel")

            py_rep = py_inspect_apk(only_7075)
            rs_rep = self.call({"op": "inspect_apk", "path": str(only_7075), "require_dex": True})
            self.assertTrue(rs_rep["ok"], rs_rep)
            self.assertEqual(rs_rep["report"], py_rep)

            dup_7075 = root / "dup_7075_resolve.apk"
            with zipfile.ZipFile(dup_7075, "w", compression=zipfile.ZIP_STORED) as z:
                z.writestr("AndroidManifest.xml", manifest_axml)
                z.writestr("alias_manifest_name", manifest_axml)
                z.writestr("resources.arsc", arsc)
                z.writestr("classes.dex", dex_bytes)
            raw_alias = b"alias_manifest_name"
            target_name = b"AndroidManifest.xml"
            extra_dup = (
                struct.pack(
                    "<HHBI", 0x7075, 5 + len(target_name), 1, zlib.crc32(raw_alias) & 0xFFFFFFFF
                )
                + target_name
            )
            dup_7075.write_bytes(
                self._append_cd_extra_zip32(dup_7075.read_bytes(), raw_alias, extra_dup)
            )
            with self.assertRaises(FormatError):
                py_inspect_apk(dup_7075)
            self.assertFalse(self.call({"op": "inspect_apk", "path": str(dup_7075)})["ok"])
            self.assertFalse(self.call({"op": "resolve_label", "path": str(dup_7075)})["ok"])


if __name__ == "__main__":
    unittest.main()
