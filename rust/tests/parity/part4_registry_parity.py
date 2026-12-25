#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Differential parity tests comparing Rust `shiraz-registry` against Python `PackageRegistry`."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "src"))
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests"))

from shiraz.apk import FormatError
from shiraz.manifest import ANDROID
from shiraz.package_registry import PackageRegistry, ReceiverFilteredError, ServiceUnavailableError
from shiraz.runtime import ROOT as PY_RUNTIME_ROOT

SIGNER_A = "a" * 64
SIGNER_B = "b" * 64
RUST_ROOT = Path(__file__).resolve().parents[2]
SRC_DIR = RUST_ROOT.parent / "src"
DELTACHAT_APK = Path(os.environ.get("SHIRAZ_TEST_DELTACHAT_APK", ""))
OSMAND_APK = Path(os.environ.get("SHIRAZ_TEST_OSMAND_APK", ""))


def _minimal_dex() -> bytes:
    dex = bytearray(112)
    dex[0:8] = b"dex\n035\0"
    dex[32:36] = (112).to_bytes(4, "little")
    dex[36:40] = (112).to_bytes(4, "little")
    dex[40:44] = (0x12345678).to_bytes(4, "little")
    return bytes(dex)


def _build_apk(
    path: Path, package: str, version_code: int, body: str, extra: dict | None = None
) -> tuple[Path, str]:
    manifest_xml = (
        f'<manifest xmlns:android="{ANDROID}" package="{package}" '
        f'android:versionCode="{version_code}">{body}</manifest>'
    )
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_STORED) as zf:
        zf.writestr("AndroidManifest.xml", manifest_xml.encode("utf-8"))
        zf.writestr("classes.dex", _minimal_dex())
        if extra:
            for name, content in extra.items():
                zf.writestr(name, content)
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    return path, digest


def _enroll_py(reg: PackageRegistry, apk: Path, signer: str = SIGNER_A, **kwargs) -> dict:
    digest = hashlib.sha256(apk.read_bytes()).hexdigest()
    with patch(
        "shiraz.package_registry.verify_signatures",
        return_value={"apk_sha256": digest, "verified_signers_sha256": [signer]},
    ):
        return reg.enroll(apk, **kwargs)


def _norm_sql(sql: str | None) -> str | None:
    if sql is None:
        return None
    return re.sub(r"\s+", " ", sql.strip())


class RegistryParityTests(unittest.TestCase):
    proc = None

    @classmethod
    def _spawn_example(cls, env_overrides: dict | None = None) -> subprocess.Popen:
        cmd = [
            "cargo",
            "build",
            "--manifest-path",
            str(RUST_ROOT / "Cargo.toml"),
            "-p",
            "shiraz-registry",
            "--example",
            "registry_parity",
        ]
        build = subprocess.run(cmd, cwd=str(RUST_ROOT), capture_output=True, text=True, check=False)
        if build.returncode != 0:
            raise RuntimeError(f"Failed to build registry_parity:\n{build.stderr}")
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(RUST_ROOT / "target")))
        exe = (
            target_dir
            / "debug"
            / "examples"
            / ("registry_parity.exe" if os.name == "nt" else "registry_parity")
        )
        if not exe.is_file():
            raise RuntimeError(f"Missing registry_parity binary at {exe}")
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
        cls.proc = cls._spawn_example()

    @classmethod
    def tearDownClass(cls) -> None:
        if cls.proc is not None:
            try:
                if cls.proc.stdin:
                    cls.proc.stdin.close()
                if cls.proc.stdout:
                    cls.proc.stdout.close()
                if cls.proc.stderr:
                    cls.proc.stderr.close()
                cls.proc.wait(timeout=5)
            except Exception:
                cls.proc.kill()
                cls.proc.wait(timeout=5)

    def _call_proc(self, proc: subprocess.Popen, payload: dict) -> dict:
        assert proc.stdin is not None and proc.stdout is not None
        proc.stdin.write(json.dumps(payload, allow_nan=False) + "\n")
        proc.stdin.flush()
        line = proc.stdout.readline()
        if not line:
            err = proc.stderr.read() if proc.stderr else ""
            self.fail(f"registry_parity exited prematurely: {err}")
        return json.loads(line)

    def call(self, payload: dict) -> dict:
        assert self.proc is not None
        return self._call_proc(self.proc, payload)

    def _py_schema_snapshot(self, reg: PackageRegistry) -> dict:
        with reg.connect() as db:
            uv = db.execute("PRAGMA user_version").fetchone()[0]
            pragmas = {
                "foreign_keys": db.execute("PRAGMA foreign_keys").fetchone()[0],
                "journal_mode": db.execute("PRAGMA journal_mode").fetchone()[0].lower(),
                "synchronous": db.execute("PRAGMA synchronous").fetchone()[0],
                "busy_timeout": db.execute("PRAGMA busy_timeout").fetchone()[0],
            }
            objs = [
                dict(row)
                for row in db.execute(
                    "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name"
                ).fetchall()
            ]
            table_info = {}
            for obj in objs:
                if obj["type"] == "table":
                    tbl = obj["name"]
                    table_info[tbl] = [
                        dict(r) for r in db.execute(f"PRAGMA table_info({tbl})").fetchall()
                    ]
        return {
            "user_version": uv,
            "pragmas": pragmas,
            "objects": objs,
            "table_info": table_info,
        }

    def test_exact_schema_pragmas_and_table_info_parity(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            py_reg = PackageRegistry(root / "py_reg")
            py_snap = self._py_schema_snapshot(py_reg)

            rs_snap = self.call({"op": "open_and_inspect_schema", "root": str(root / "rs_reg")})
            self.assertTrue(rs_snap["ok"], rs_snap)
            self.assertEqual(rs_snap["user_version"], 20)
            self.assertEqual(rs_snap["user_version"], py_snap["user_version"])
            self.assertEqual(rs_snap["pragmas"], py_snap["pragmas"])

            py_objs = [
                (o["type"], o["name"], o["tbl_name"], _norm_sql(o["sql"]))
                for o in py_snap["objects"]
            ]
            rs_objs = [
                (o["type"], o["name"], o["tbl_name"], _norm_sql(o["sql"]))
                for o in rs_snap["objects"]
            ]
            self.assertEqual(len(rs_objs), 25)
            self.assertEqual(rs_objs, py_objs)
            self.assertEqual(rs_snap["table_info"], py_snap["table_info"])

    def test_cross_language_db_interop_and_uid_retirement(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            shared_reg_dir = root / "shared"
            py_reg = PackageRegistry(shared_reg_dir)

            apk1, _ = _build_apk(root / "a1.apk", "test.interop.one", 1, "<application/>")
            apk2, _ = _build_apk(root / "a2.apk", "test.interop.one", 2, "<application/>")
            apk3, _ = _build_apk(root / "b1.apk", "test.interop.two", 1, "<application/>")

            # Enroll in Python -> inspect & upgrade in Rust
            py_r1 = _enroll_py(py_reg, apk1)
            rs_id = self.call(
                {"op": "identity", "root": str(shared_reg_dir), "package": "test.interop.one"}
            )
            self.assertTrue(rs_id["ok"], rs_id)
            self.assertEqual(rs_id["identity"]["uid"], py_r1["uid"])
            self.assertEqual(rs_id["identity"]["sha256"], py_r1["apk_sha256"])

            rs_r2 = self.call(
                {
                    "op": "enroll",
                    "root": str(shared_reg_dir),
                    "apk": str(apk2),
                    "signers": [SIGNER_A],
                    "expected_current": py_r1["apk_sha256"],
                }
            )
            self.assertTrue(rs_r2["ok"], rs_r2)
            self.assertEqual(rs_r2["enrolled"]["uid"], py_r1["uid"])

            # Verify Python sees Rust's upgrade and launch_apk works
            self.assertEqual(
                py_reg.identity("test.interop.one")["sha256"], rs_r2["enrolled"]["apk_sha256"]
            )
            self.assertTrue(
                py_reg.launch_apk("test.interop.one", rs_r2["enrolled"]["apk_sha256"]).is_file()
            )

            # Retire in Rust -> re-enroll in Python gets UID + 1
            rs_ret = self.call(
                {
                    "op": "retire",
                    "root": str(shared_reg_dir),
                    "package": "test.interop.one",
                    "expected_sha256": rs_r2["enrolled"]["apk_sha256"],
                    "expected_uid": py_r1["uid"],
                }
            )
            self.assertTrue(rs_ret["ok"] and rs_ret["retired"])
            py_r3 = _enroll_py(py_reg, apk3)
            self.assertEqual(py_r3["uid"], py_r1["uid"] + 1)

            # Enroll in Rust -> retire in Python
            apk4, _ = _build_apk(root / "c1.apk", "test.interop.three", 1, "<application/>")
            rs_r4 = self.call(
                {
                    "op": "enroll",
                    "root": str(shared_reg_dir),
                    "apk": str(apk4),
                    "signers": [SIGNER_B],
                }
            )
            self.assertTrue(rs_r4["ok"], rs_r4)
            self.assertTrue(
                py_reg.retire(
                    "test.interop.three",
                    expected_sha256=rs_r4["enrolled"]["apk_sha256"],
                    expected_uid=rs_r4["enrolled"]["uid"],
                )
            )
            rs_missing = self.call(
                {"op": "identity", "root": str(shared_reg_dir), "package": "test.interop.three"}
            )
            self.assertFalse(rs_missing["ok"])
            self.assertEqual(rs_missing["error_kind"], "permission")

    def test_cross_process_flock_lease_python_and_rust(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            reg_dir = root / "reg"
            py_reg = PackageRegistry(reg_dir)
            apk1, d1 = _build_apk(root / "l1.apk", "test.lease.pkg", 1, "<application/>")
            apk2, _ = _build_apk(root / "l2.apk", "test.lease.pkg", 2, "<application/>")
            r1 = _enroll_py(py_reg, apk1)

            # 1) Rust holds lease -> Python upgrade fails, Python identical enroll succeeds, release -> Python upgrade succeeds
            held = self.call(
                {
                    "op": "hold_lease",
                    "root": str(reg_dir),
                    "package": "test.lease.pkg",
                    "expected_sha256": d1,
                }
            )
            self.assertTrue(held["ok"], held)
            with self.assertRaisesRegex(FormatError, "generation is in use"):
                _enroll_py(py_reg, apk2)
            self.assertEqual(_enroll_py(py_reg, apk1), r1)
            rel = self.call({"op": "release_lease"})
            self.assertTrue(rel["ok"])

            # 2) Python child holds lease -> Rust upgrade fails with lock_busy -> child killed -> Rust upgrade succeeds
            code = (
                "import sys\n"
                "from shiraz.package_registry import PackageRegistry\n"
                "with PackageRegistry(sys.argv[1]).lease('test.lease.pkg', sys.argv[2]):\n"
                "    print('READY', flush=True)\n"
                "    sys.stdin.read()\n"
            )
            env = dict(os.environ, PYTHONPATH=str(SRC_DIR))
            child = subprocess.Popen(
                [sys.executable, "-c", code, str(reg_dir), d1],
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            try:
                self.assertEqual(child.stdout.readline(), b"READY\n")
                blocked = self.call(
                    {
                        "op": "enroll",
                        "root": str(reg_dir),
                        "apk": str(apk2),
                        "signers": [SIGNER_A],
                    }
                )
                self.assertFalse(blocked["ok"])
                self.assertEqual(blocked["error_kind"], "lock_busy")
                child.kill()
                child.wait(timeout=5)
                unblocked = self.call(
                    {
                        "op": "enroll",
                        "root": str(reg_dir),
                        "apk": str(apk2),
                        "signers": [SIGNER_A],
                    }
                )
                self.assertTrue(unblocked["ok"], unblocked)
                self.assertEqual(unblocked["enrolled"]["uid"], r1["uid"])
            finally:
                if child.poll() is None:
                    child.kill()
                child.communicate(timeout=5)

    def test_full_policy_permissions_components_descriptors_and_metadata_parity(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            py_reg = PackageRegistry(root / "py_reg")
            rs_root = str(root / "rs_reg")

            auth_xml = (
                f'<account-authenticator xmlns:android="{ANDROID}" '
                'android:accountType="test.acct" android:customTokens="true"/>'
            ).encode("utf-8")
            sync_xml = (
                f'<sync-adapter xmlns:android="{ANDROID}" '
                'android:contentAuthority="test.auth" android:accountType="test.acct" '
                'android:userVisible="false" android:allowParallelSyncs="true"/>'
            ).encode("utf-8")

            target_body = (
                '<uses-sdk android:minSdkVersion="21" android:targetSdkVersion="33"/>'
                '<permission android:name="test.NORMAL" android:protectionLevel="normal"/>'
                '<permission android:name="test.SIG" android:protectionLevel="signature"/>'
                '<permission android:name="test.DANG" android:protectionLevel="dangerous"/>'
                '<permission android:name="android.permission.INTERNET" android:protectionLevel="normal"/>'
                '<uses-permission android:name="test.SIG"/>'
                '<application>'
                '  <activity android:name=".Main" android:exported="true" android:permission="test.SIG">'
                '    <intent-filter><action android:name="android.intent.action.MAIN"/>'
                '      <category android:name="android.intent.category.LAUNCHER"/></intent-filter>'
                '  </activity>'
                '  <activity-alias android:name=".Alias" android:targetActivity=".Main" android:exported="true"/>'
                '  <service android:name=".Svc" android:exported="true" android:permission="test.SIG">'
                '    <intent-filter android:priority="7"><action android:name="test.ACT"/></intent-filter>'
                '  </service>'
                '  <service android:name=".JobSvc" android:exported="false" android:permission="android.permission.BIND_JOB_SERVICE"/>'
                '  <service android:name=".AuthSvc" android:exported="true">'
                '    <intent-filter><action android:name="android.accounts.AccountAuthenticator"/></intent-filter>'
                '    <meta-data android:name="android.accounts.AccountAuthenticator" android:resource="@xml/auth"/>'
                '  </service>'
                '  <service android:name=".SyncSvc" android:exported="true">'
                '    <intent-filter><action android:name="android.content.SyncAdapter"/></intent-filter>'
                '    <meta-data android:name="android.content.SyncAdapter" android:resource="@xml/sync"/>'
                '  </service>'
                '  <receiver android:name=".Rcv1" android:exported="true" android:permission="test.SIG">'
                '    <intent-filter android:priority="3"><action android:name="test.EV"/><data android:scheme="content" android:mimeType="text/*"/></intent-filter>'
                '  </receiver>'
                '  <receiver android:name=".Rcv2" android:exported="true">'
                '    <intent-filter android:priority="9"><action android:name="test.EV"/><data android:scheme="content" android:mimeType="text/*"/></intent-filter>'
                '  </receiver>'
                '  <provider android:name=".Prov" android:authorities="test.target.prov" android:exported="true" android:readPermission="test.SIG"/>'
                '</application>'
            )
            caller_body = (
                '<uses-permission android:name="test.NORMAL"/>'
                '<uses-permission android:name="test.SIG"/>'
                '<uses-permission android:name="test.DANG"/>'
                '<uses-permission android:name="android.permission.INTERNET"/>'
                '<application/>'
            )

            target_apk, target_sha = _build_apk(
                root / "target.apk",
                "test.target",
                1,
                target_body,
                {"res/xml/auth.xml": auth_xml, "res/xml/sync.xml": sync_xml},
            )
            caller_apk, caller_sha = _build_apk(root / "caller.apk", "test.caller", 1, caller_body)
            other_apk, other_sha = _build_apk(root / "other.apk", "test.other", 1, caller_body)

            py_t = _enroll_py(py_reg, target_apk, SIGNER_A)
            py_c = _enroll_py(py_reg, caller_apk, SIGNER_A)
            py_o = _enroll_py(py_reg, other_apk, SIGNER_B)

            target_result = self.call(
                {"op": "enroll", "root": rs_root, "apk": str(target_apk), "signers": [SIGNER_A]}
            )
            self.assertTrue(target_result["ok"], target_result)
            rs_t = target_result["enrolled"]
            rs_c = self.call(
                {"op": "enroll", "root": rs_root, "apk": str(caller_apk), "signers": [SIGNER_A]}
            )["enrolled"]
            rs_o = self.call(
                {"op": "enroll", "root": rs_root, "apk": str(other_apk), "signers": [SIGNER_B]}
            )["enrolled"]
            self.assertEqual((rs_t, rs_c, rs_o), (py_t, py_c, py_o))

            # Permissions & signatures
            for perm in ("test.NORMAL", "test.SIG", "test.DANG", "android.permission.INTERNET"):
                for subj in (py_c, py_o):
                    py_g = py_reg.check_permission(
                        py_c["uid"], caller_sha, perm, "uid", subj["uid"]
                    )
                    rs_g = self.call(
                        {
                            "op": "check_permission",
                            "root": rs_root,
                            "caller_uid": rs_c["uid"],
                            "caller_sha256": caller_sha,
                            "permission": perm,
                            "kind": "uid",
                            "subject": subj["uid"],
                        }
                    )["grant"]
                    self.assertEqual(rs_g, py_g)

            for second in ("test.caller", "test.other", "test.missing"):
                py_cmp = py_reg.compare_signatures(
                    py_c["uid"], caller_sha, "package", "test.target", second
                )
                rs_cmp = self.call(
                    {
                        "op": "compare_signatures",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "caller_sha256": caller_sha,
                        "kind": "package",
                        "first": "test.target",
                        "second": second,
                    }
                )["verdict"]
                self.assertEqual(rs_cmp, py_cmp)

            # Activity, Launcher, Service, Job, Receiver, Provider
            self.assertEqual(
                self.call(
                    {
                        "op": "resolve_activity",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "caller_sha256": caller_sha,
                        "target_package": "test.target",
                        "component": "test.target.Alias",
                    }
                )["result"],
                py_reg.resolve_activity(
                    py_c["uid"], "test.target", "test.target.Alias", caller_sha256=caller_sha
                ),
            )
            self.assertEqual(
                self.call(
                    {
                        "op": "authorize_launcher",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "target_package": "test.target",
                        "caller_sha256": caller_sha,
                        "target_sha256": target_sha,
                    }
                )["result"],
                py_reg.authorize_launcher(
                    py_c["uid"], "test.target", caller_sha256=caller_sha, target_sha256=target_sha
                ),
            )
            self.assertEqual(
                self.call(
                    {
                        "op": "resolve_service_action",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "target_package": "test.target",
                        "action": "test.ACT",
                        "caller_sha256": caller_sha,
                    }
                )["result"],
                py_reg.resolve_service_action(
                    py_c["uid"], "test.target", "test.ACT", caller_sha256=caller_sha
                ),
            )
            self.assertEqual(
                self.call(
                    {
                        "op": "authorize_job",
                        "root": rs_root,
                        "caller_uid": rs_t["uid"],
                        "caller_sha256": target_sha,
                        "component": "test.target.JobSvc",
                    }
                )["result"],
                py_reg.authorize_job(py_t["uid"], target_sha, "test.target.JobSvc"),
            )
            self.assertEqual(
                self.call(
                    {
                        "op": "query_receivers",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "target_package": "test.target",
                        "action": "test.EV",
                        "caller_sha256": caller_sha,
                        "mime": "text/plain",
                        "scheme": "content",
                        "has_data": True,
                    }
                )["receivers"],
                py_reg.query_receivers(
                    py_c["uid"],
                    "test.target",
                    "test.EV",
                    caller_sha256=caller_sha,
                    mime="text/plain",
                    scheme="content",
                    has_data=True,
                ),
            )
            self.assertEqual(
                self.call(
                    {
                        "op": "authorize_receiver",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "target_package": "test.target",
                        "component": "test.target.Rcv1",
                        "caller_sha256": caller_sha,
                        "target_sha256": target_sha,
                    }
                )["result"],
                py_reg.authorize_receiver(
                    py_c["uid"],
                    "test.target",
                    "test.target.Rcv1",
                    caller_sha256=caller_sha,
                    target_sha256=target_sha,
                ),
            )
            self.assertEqual(
                self.call(
                    {
                        "op": "resolve_provider",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "caller_sha256": caller_sha,
                        "authority": "test.target.prov",
                        "access": "read",
                    }
                )["result"],
                py_reg.resolve_provider(py_c["uid"], caller_sha, "test.target.prov", "read"),
            )

            # Dynamic receivers
            candidates = [
                {
                    "package": "test.target",
                    "uid": py_t["uid"],
                    "apk_sha256": target_sha,
                    "flags": 0,
                    "permission": "test.SIG",
                },
                {
                    "package": "test.other",
                    "uid": py_o["uid"],
                    "apk_sha256": other_sha,
                    "flags": 4,
                    "permission": None,
                },
            ]
            self.assertEqual(
                self.call(
                    {
                        "op": "filter_dynamic_receivers",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "caller_sha256": caller_sha,
                        "candidates": candidates,
                    }
                )["receivers"],
                py_reg.filter_dynamic_receivers(py_c["uid"], caller_sha, candidates),
            )

            # Authenticators & sync adapters
            self.assertEqual(
                self.call(
                    {
                        "op": "list_authenticators",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "caller_sha256": caller_sha,
                    }
                )["authenticators"],
                py_reg.list_authenticators(py_c["uid"], caller_sha),
            )
            self.assertEqual(
                self.call(
                    {
                        "op": "resolve_authenticator",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "caller_sha256": caller_sha,
                        "account_type": "test.acct",
                    }
                )["result"],
                py_reg.resolve_authenticator(py_c["uid"], caller_sha, "test.acct"),
            )
            self.assertEqual(
                self.call(
                    {
                        "op": "resolve_add_account",
                        "root": rs_root,
                        "caller_uid": rs_o["uid"],
                        "caller_sha256": other_sha,
                        "account_type": "test.acct",
                    }
                )["result"],
                py_reg.resolve_add_account(py_o["uid"], other_sha, "test.acct"),
            )
            self.assertEqual(
                self.call(
                    {
                        "op": "list_sync_adapters",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "caller_sha256": caller_sha,
                        "selected_only": True,
                    }
                )["sync_adapters"],
                py_reg.list_sync_adapters(py_c["uid"], caller_sha, selected_only=True),
            )

            # package_metadata parity (compare everything except sourceDir root prefix which differs per reg dir)
            py_meta = py_reg.package_metadata(py_c["uid"], caller_sha, "test.target", stream=False)
            rs_meta = self.call(
                {
                    "op": "package_metadata",
                    "root": rs_root,
                    "caller_uid": rs_c["uid"],
                    "caller_sha256": caller_sha,
                    "package": "test.target",
                    "data_apps_root": str(PY_RUNTIME_ROOT / "data/apps"),
                    "stream": False,
                }
            )["metadata"]
            self.assertIsNotNone(py_meta)
            self.assertIsNotNone(rs_meta)
            py_source = py_meta.pop("sourceDir")
            rs_source = rs_meta.pop("sourceDir")
            self.assertTrue(py_source.endswith(f"/{target_sha}.apk"))
            self.assertTrue(rs_source.endswith(f"/{target_sha}.apk"))
            self.assertEqual(rs_meta, py_meta)

            # Error parity: wrong signer on resolve_provider
            with self.assertRaises(PermissionError):
                py_reg.resolve_provider(py_o["uid"], other_sha, "test.target.prov", "read")
            rs_prov_err = self.call(
                {
                    "op": "resolve_provider",
                    "root": rs_root,
                    "caller_uid": rs_o["uid"],
                    "caller_sha256": other_sha,
                    "authority": "test.target.prov",
                    "access": "read",
                }
            )
            self.assertFalse(rs_prov_err["ok"])
            self.assertEqual(rs_prov_err["error_kind"], "permission")

            # Error parity: ServiceUnavailableError & ReceiverFilteredError
            with self.assertRaises(ServiceUnavailableError):
                py_reg.authorize_service(
                    py_c["uid"], "test.target", "test.target.Missing", caller_sha256=caller_sha
                )
            rs_svc_err = self.call(
                {
                    "op": "authorize_service",
                    "root": rs_root,
                    "caller_uid": rs_c["uid"],
                    "target_package": "test.target",
                    "component": "test.target.Missing",
                    "caller_sha256": caller_sha,
                }
            )
            self.assertEqual(rs_svc_err["error_kind"], "service_unavailable")

            with self.assertRaises(ReceiverFilteredError):
                py_reg.authorize_receiver(
                    py_c["uid"],
                    "test.target",
                    "test.target.Missing",
                    caller_sha256=caller_sha,
                    target_sha256=target_sha,
                )
            rs_rcv_err = self.call(
                {
                    "op": "authorize_receiver",
                    "root": rs_root,
                    "caller_uid": rs_c["uid"],
                    "target_package": "test.target",
                    "component": "test.target.Missing",
                    "caller_sha256": caller_sha,
                    "target_sha256": target_sha,
                }
            )
            self.assertEqual(rs_rcv_err["error_kind"], "receiver_filtered")

    def test_fast_inspect_env_cache_and_tamper_parity(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            reg_dir = root / "reg"
            cache_dir = root / "cache"
            apk, sha = _build_apk(root / "fast.apk", "test.fast.parity", 1, "<application/>")
            proc = self._spawn_example(
                {"SHIRAZ_FAST_INSPECT": "1", "XDG_CACHE_HOME": str(cache_dir)}
            )
            try:
                en = self._call_proc(
                    proc,
                    {"op": "enroll", "root": str(reg_dir), "apk": str(apk), "signers": [SIGNER_A]},
                )
                self.assertTrue(en["ok"], en)
                first = self._call_proc(
                    proc,
                    {
                        "op": "launch_apk",
                        "root": str(reg_dir),
                        "package": "test.fast.parity",
                        "expected_sha256": sha,
                    },
                )
                self.assertTrue(first["ok"], first)
                cache_file = cache_dir / "shiraz" / "verified" / f"{sha}.json"
                self.assertTrue(cache_file.is_file())
                # Tamper stored APK -> stat changes -> re-hash rejects
                stored_apk = Path(first["path"])
                stored_apk.write_bytes(stored_apk.read_bytes() + b"x")
                tampered = self._call_proc(
                    proc,
                    {
                        "op": "launch_apk",
                        "root": str(reg_dir),
                        "package": "test.fast.parity",
                        "expected_sha256": sha,
                    },
                )
                self.assertFalse(tampered["ok"])
                self.assertEqual(tampered["error_kind"], "format")
            finally:
                for stream in (proc.stdin, proc.stdout, proc.stderr):
                    if stream:
                        stream.close()
                proc.wait(timeout=5)

    def test_legacy_migration_v1_v13_and_v21_rejection_parity(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            py_dir = root / "py_mig"
            rs_dir = root / "rs_mig"
            py_reg = PackageRegistry(py_dir)
            rs_open = self.call({"op": "open_and_inspect_schema", "root": str(rs_dir)})
            self.assertTrue(rs_open["ok"], rs_open)

            apk, _ = _build_apk(root / "mig.apk", "test.mig.pkg", 1, "<application/>")
            py_en = _enroll_py(py_reg, apk)
            rs_en = self.call(
                {"op": "enroll", "root": str(rs_dir), "apk": str(apk), "signers": [SIGNER_A]}
            )["enrolled"]
            self.assertEqual(rs_en, py_en)

            # Simulate v1 schema on both
            from contextlib import closing
            import sqlite3

            for db_path in (py_dir / "registry.sqlite", rs_dir / "registry.sqlite"):
                with closing(sqlite3.connect(db_path)) as db:
                    with db:
                        db.execute("DROP TABLE retired_uids")
                        db.execute("PRAGMA user_version=1")

            py_reg2 = PackageRegistry(py_dir)
            rs_snap2 = self.call({"op": "open_and_inspect_schema", "root": str(rs_dir)})
            self.assertTrue(rs_snap2["ok"], rs_snap2)
            self.assertEqual(rs_snap2["user_version"], 20)
            self.assertEqual(
                self.call({"op": "identity", "root": str(rs_dir), "package": "test.mig.pkg"})[
                    "identity"
                ]["uid"],
                py_reg2.identity("test.mig.pkg")["uid"],
            )

            # Unsupported v21 rejected on both
            for db_path in (py_dir / "registry.sqlite", rs_dir / "registry.sqlite"):
                with closing(sqlite3.connect(db_path)) as db:
                    with db:
                        db.execute("PRAGMA user_version=21")
            with self.assertRaises(FormatError):
                PackageRegistry(py_dir)
            rs_v21 = self.call({"op": "open_and_inspect_schema", "root": str(rs_dir)})
            self.assertFalse(rs_v21["ok"])
            self.assertEqual(rs_v21["error_kind"], "format")

    def test_regression_provider_sdk_json_booleans_and_filter_priority_parity(self):
        from contextlib import closing
        import sqlite3

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            py_reg = PackageRegistry(root / "py_reg")
            rs_root = str(root / "rs_reg")

            target_body = (
                '<uses-sdk android:minSdkVersion="15" android:targetSdkVersion="17"/>'
                '<application android:enabled="true" android:debuggable="false">'
                '  <activity android:name=".Main" android:exported="true"/>'
                '  <service android:name=".Svc" android:exported="true" android:isolatedProcess="false">'
                '    <intent-filter android:priority="7"><action android:name="test.ACT"/></intent-filter>'
                '  </service>'
                '  <receiver android:name=".Rcv1" android:exported="true">'
                '    <intent-filter android:priority="3"><action android:name="test.EV"/></intent-filter>'
                '  </receiver>'
                '  <receiver android:name=".Rcv2" android:exported="true">'
                '    <intent-filter android:priority="9"><action android:name="test.EV"/></intent-filter>'
                '  </receiver>'
                '  <provider android:name=".Prov" android:authorities="test.reg.prov"/>'
                '</application>'
            )
            target_apk, _ = _build_apk(root / "target.apk", "test.reg.target", 1, target_body)
            caller_apk, caller_sha = _build_apk(
                root / "caller.apk", "test.reg.caller", 1, "<application/>"
            )

            py_t = _enroll_py(py_reg, target_apk, SIGNER_A)
            py_c = _enroll_py(py_reg, caller_apk, SIGNER_B)
            rs_t = self.call(
                {"op": "enroll", "root": rs_root, "apk": str(target_apk), "signers": [SIGNER_A]}
            )["enrolled"]
            rs_c = self.call(
                {"op": "enroll", "root": rs_root, "apk": str(caller_apk), "signers": [SIGNER_B]}
            )["enrolled"]
            self.assertEqual((rs_t, rs_c), (py_t, py_c))

            def update_both_manifests(mutator):
                for db_path in (
                    root / "py_reg" / "registry.sqlite",
                    Path(rs_root) / "registry.sqlite",
                ):
                    with closing(sqlite3.connect(db_path)) as db:
                        with db:
                            raw = db.execute(
                                "SELECT manifest FROM packages WHERE package='test.reg.target'"
                            ).fetchone()[0]
                            m = json.loads(raw)
                            mutator(m)
                            db.execute(
                                "UPDATE packages SET manifest=? WHERE package='test.reg.target'",
                                (json.dumps(m),),
                            )

            # 1) Non-string target_sdk: 33 & min_sdk: 17 fail closed with FormatError
            for tsdk, msdk in ((33, "15"), (None, 17), (True, "15")):
                update_both_manifests(
                    lambda m, ts=tsdk, ms=msdk: m.update({"target_sdk": ts, "min_sdk": ms})
                )
                with self.assertRaises(FormatError):
                    py_reg.resolve_provider(py_c["uid"], caller_sha, "test.reg.prov", "read")
                rs_res = self.call(
                    {
                        "op": "resolve_provider",
                        "root": rs_root,
                        "caller_uid": rs_c["uid"],
                        "caller_sha256": caller_sha,
                        "authority": "test.reg.prov",
                        "access": "read",
                    }
                )
                self.assertFalse(rs_res["ok"])
                self.assertEqual(rs_res["error_kind"], "format")

            # Huge digit string > u32::MAX -> exported=False (PermissionError, not FormatError)
            update_both_manifests(
                lambda m: m.update({"target_sdk": "99999999999999999999", "min_sdk": "15"})
            )
            with self.assertRaises(PermissionError):
                py_reg.resolve_provider(py_c["uid"], caller_sha, "test.reg.prov", "read")
            rs_huge = self.call(
                {
                    "op": "resolve_provider",
                    "root": rs_root,
                    "caller_uid": rs_c["uid"],
                    "caller_sha256": caller_sha,
                    "authority": "test.reg.prov",
                    "access": "read",
                }
            )
            self.assertFalse(rs_huge["ok"])
            self.assertEqual(rs_huge["error_kind"], "permission")

            # Restore valid target_sdk, inject JSON booleans + whitespace-padded filter priorities
            def set_bools_and_ws(m):
                m["target_sdk"] = "33"
                m["min_sdk"] = "15"
                m["application_enabled"] = True
                m["application_debuggable"] = False
                m["activities"][0]["exported"] = True
                m["services"][0]["exported"] = True
                m["services"][0]["isolated"] = False
                m["services"][0]["filters"][0]["priority"] = " 10 "
                m["receivers"][0]["enabled"] = True
                m["receivers"][0]["filters"][0]["priority"] = " 10 "
                m["receivers"][1]["filters"][0]["priority"] = " 2 "

            update_both_manifests(set_bools_and_ws)

            # 2) package_metadata on JSON-boolean manifest returns identical metadata maps
            py_meta = py_reg.package_metadata(
                py_c["uid"], caller_sha, "test.reg.target", stream=False
            )
            rs_meta_resp = self.call(
                {
                    "op": "package_metadata",
                    "root": rs_root,
                    "caller_uid": rs_c["uid"],
                    "caller_sha256": caller_sha,
                    "package": "test.reg.target",
                    "data_apps_root": str(PY_RUNTIME_ROOT / "data/apps"),
                    "stream": False,
                }
            )
            self.assertTrue(rs_meta_resp["ok"], rs_meta_resp)
            rs_meta = rs_meta_resp["metadata"]
            py_meta.pop("sourceDir")
            rs_meta.pop("sourceDir")
            self.assertEqual(rs_meta, py_meta)

            # 3) query_receivers & resolve_service_action with whitespace-padded priority " 10 "
            py_rcvs = py_reg.query_receivers(
                py_c["uid"], "test.reg.target", "test.EV", caller_sha256=caller_sha
            )
            rs_rcvs_resp = self.call(
                {
                    "op": "query_receivers",
                    "root": rs_root,
                    "caller_uid": rs_c["uid"],
                    "target_package": "test.reg.target",
                    "action": "test.EV",
                    "caller_sha256": caller_sha,
                }
            )
            self.assertTrue(rs_rcvs_resp["ok"], rs_rcvs_resp)
            self.assertEqual(rs_rcvs_resp["receivers"], py_rcvs)
            self.assertEqual(py_rcvs[0]["component"], "test.reg.target.Rcv1")

            py_svc = py_reg.resolve_service_action(
                py_c["uid"], "test.reg.target", "test.ACT", caller_sha256=caller_sha
            )
            rs_svc_resp = self.call(
                {
                    "op": "resolve_service_action",
                    "root": rs_root,
                    "caller_uid": rs_c["uid"],
                    "target_package": "test.reg.target",
                    "action": "test.ACT",
                    "caller_sha256": caller_sha,
                }
            )
            self.assertTrue(rs_svc_resp["ok"], rs_svc_resp)
            self.assertEqual(rs_svc_resp["result"], py_svc)

    def test_real_apk_enrollment_if_present(self):
        real_apks = [p for p in (DELTACHAT_APK, OSMAND_APK) if p.is_file()]
        if not real_apks:
            self.skipTest("No real target APKs present on host")
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            py_reg = PackageRegistry(root / "py_reg")
            rs_root = str(root / "rs_reg")
            for apk in real_apks:
                py_en = _enroll_py(py_reg, apk, SIGNER_A)
                rs_en = self.call(
                    {
                        "op": "enroll",
                        "root": rs_root,
                        "apk": str(apk),
                        "signers": [SIGNER_A],
                    }
                )
                self.assertTrue(rs_en["ok"], rs_en)
                self.assertEqual(rs_en["enrolled"], py_en)


if __name__ == "__main__":
    unittest.main()
