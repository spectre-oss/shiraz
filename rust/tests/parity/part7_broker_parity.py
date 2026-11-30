#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Differential parity and live 1ZHS + SCM_RIGHTS interop tests for Rust `shiraz-broker`
against Python `ServiceBroker`, `broker_wire`, `account_store`, `pending_intent_store`,
`job_*`, and `sync_*`."""

import base64
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

TESTS_DIR = Path(__file__).resolve().parent
RUST_ROOT = TESTS_DIR.parent.parent
REPO_ROOT = RUST_ROOT.parent
SRC_DIR = REPO_ROOT / "src"
PY_TESTS_DIR = REPO_ROOT / "tests"

for p in (str(SRC_DIR), str(PY_TESTS_DIR)):
    if p not in sys.path:
        sys.path.insert(0, p)

from shiraz import account_store, broker_wire, job_clock, job_constraints, job_store, job_work, job_work_wire
from shiraz import pending_intent_store, service_broker, sync_dispatch, sync_requests
from shiraz.manifest import ANDROID
from shiraz.package_registry import PackageRegistry
from shiraz.pending_intent_store import (
    CANCEL_CURRENT,
    CanceledTokenError,
    IMMUTABLE,
    MUTABLE,
    NO_CREATE,
    ONE_SHOT,
    UPDATE_CURRENT,
)

SIGNER_A = "a" * 64
SIGNER_B = "b" * 64


def _minimal_dex() -> bytes:
    dex = bytearray(112)
    dex[0:8] = b"dex\n035\0"
    dex[32:36] = (112).to_bytes(4, "little")
    dex[36:40] = (112).to_bytes(4, "little")
    dex[40:44] = (0x12345678).to_bytes(4, "little")
    return bytes(dex)


def _build_apk(path: Path, package: str, version_code: int, body: str, extra: dict | None = None) -> tuple[Path, str]:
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


class BrokerParityTests(unittest.TestCase):
    proc = None

    @classmethod
    def _build_and_spawn(cls) -> subprocess.Popen:
        cmd = [
            "cargo",
            "build",
            "--manifest-path",
            str(RUST_ROOT / "Cargo.toml"),
            "-p",
            "shiraz-broker",
            "--example",
            "broker_parity",
        ]
        build = subprocess.run(cmd, cwd=str(RUST_ROOT), capture_output=True, text=True, check=False)
        if build.returncode != 0:
            raise RuntimeError(f"Failed to build broker_parity:\n{build.stderr}")
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(RUST_ROOT / "target")))
        bin_path = target_dir / "debug" / "examples" / "broker_parity"
        return subprocess.Popen(
            [str(bin_path)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            cwd=str(RUST_ROOT),
        )

    @classmethod
    def setUpClass(cls) -> None:
        cls.proc = cls._build_and_spawn()

    @classmethod
    def tearDownClass(cls) -> None:
        if cls.proc is not None:
            try:
                cls.call({"op": "broker_stop"})
            except Exception:
                pass
            if cls.proc.stdin:
                cls.proc.stdin.close()
            cls.proc.wait(timeout=5)

    @classmethod
    def call(cls, payload: dict) -> dict:
        assert cls.proc is not None and cls.proc.stdin is not None and cls.proc.stdout is not None
        cls.proc.stdin.write(json.dumps(payload, separators=(",", ":")) + "\n")
        cls.proc.stdin.flush()
        line = cls.proc.stdout.readline()
        if not line:
            stderr = cls.proc.stderr.read() if cls.proc.stderr else ""
            raise RuntimeError(f"broker_parity EOF; stderr:\n{stderr}")
        return json.loads(line)

    def test_1zhs_wire_and_scm_rights_interop(self) -> None:
        with tempfile.TemporaryDirectory(prefix="shiraz-p7-wire-") as tmp:
            os.chmod(tmp, 0o700)
            sock_path = Path(tmp) / "wire.sock"
            srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            srv.bind(str(sock_path))
            srv.listen(1)
            try:
                # Start async-ish echo in Rust? Wait: wire_echo connects cleanly via separate connect,
                # so let's send wire_echo in a thread or listen before calling Rust.
                import threading

                res_box: dict = {}

                def run_rust() -> None:
                    res_box["rust"] = self.call({"op": "wire_echo", "socket_path": str(sock_path)})

                t = threading.Thread(target=run_rust)
                t.start()
                conn, _ = srv.accept()
                try:
                    r_fd, w_fd = os.pipe()
                    try:
                        os.write(w_fd, b"py-fd-payload")
                    finally:
                        os.close(w_fd)
                    try:
                        broker_wire.write_packet(conn, {"msg": "hello-1zhs", "n": 42}, [r_fd])
                    except OSError as exc:
                        t.join(timeout=2)
                        self.fail(f"write_packet failed ({exc}); rust wire_echo={res_box.get('rust')}")
                    finally:
                        os.close(r_fd)

                    reply, fds = broker_wire.read_packet(conn, idle_timeout=5.0, max_descriptors=1)
                    try:
                        self.assertEqual(reply["ok"], True)
                        self.assertEqual(reply["echo"], {"msg": "hello-1zhs", "n": 42})
                        self.assertEqual(
                            [base64.b64decode(x) for x in reply["fd_data_b64"]],
                            [b"py-fd-payload"],
                        )
                        self.assertEqual(len(fds), 1)
                        with os.fdopen(fds[0], "rb") as f:
                            fds.clear()
                            self.assertEqual(f.read(), b"rust-1zhs-ack")
                    finally:
                        for fd in fds:
                            os.close(fd)
                finally:
                    conn.close()
                t.join(timeout=5)
                self.assertTrue(res_box["rust"]["ok"])
            finally:
                srv.close()

    def test_account_store_parity_all_15_actions(self) -> None:
        with tempfile.TemporaryDirectory(prefix="shiraz-p7-acc-") as tmp:
            os.chmod(tmp, 0o700)
            tmp_path = Path(tmp)
            reg_py = PackageRegistry(tmp_path / "reg_py")
            reg_rs = PackageRegistry(tmp_path / "reg_rs")

            auth_xml = (
                f'<account-authenticator xmlns:android="{ANDROID}" '
                'android:accountType="example.sync"/>'
            ).encode("utf-8")
            custom_xml = (
                f'<account-authenticator xmlns:android="{ANDROID}" '
                'android:accountType="example.custom" android:customTokens="true"/>'
            ).encode("utf-8")
            apk, _ = _build_apk(
                tmp_path / "acc.apk",
                "org.p7.acc",
                1,
                "<application android:enabled=\"true\">"
                "<service android:name=\"org.p7.acc.Auth\" android:exported=\"true\">"
                "<intent-filter><action android:name=\"android.accounts.AccountAuthenticator\"/></intent-filter>"
                "<meta-data android:name=\"android.accounts.AccountAuthenticator\" android:resource=\"@xml/auth\"/>"
                "</service>"
                "<service android:name=\"org.p7.acc.Custom\" android:exported=\"true\">"
                "<intent-filter><action android:name=\"android.accounts.AccountAuthenticator\"/></intent-filter>"
                "<meta-data android:name=\"android.accounts.AccountAuthenticator\" android:resource=\"@xml/custom\"/>"
                "</service>"
                "</application>",
                {"res/xml/auth.xml": auth_xml, "res/xml/custom.xml": custom_xml},
            )
            e_py = _enroll_py(reg_py, apk)
            e_rs = _enroll_py(reg_rs, apk)
            self.assertEqual((e_py["uid"], e_py["apk_sha256"]), (e_rs["uid"], e_rs["apk_sha256"]))
            uid, sha = e_py["uid"], e_py["apk_sha256"]

            def both(req: dict) -> tuple:
                r_py = reg_py.account_operation(uid, sha, req)
                r_rs = self.call(
                    {
                        "op": "account_op",
                        "registry_root": str(reg_rs.root),
                        "caller_uid": uid,
                        "caller_sha256": sha,
                        "request": req,
                    }
                )
                self.assertTrue(r_rs["ok"], f"Rust failed on {req}: {r_rs}")
                return r_py, r_rs["result"]

            self.assertEqual(*both({"action": "add", "type": "example.sync", "name": "alice", "password": "pw1", "extras": {"k": "v"}}))
            self.assertEqual(*both({"action": "list", "type": "example.sync"}))

            snap_py, snap_rs = both({"action": "snapshot"})
            self.assertEqual(snap_py["accounts"], snap_rs["accounts"])
            self.assertEqual(len(snap_rs["revision"]), 64)

            self.assertEqual(*both({"action": "get_password", "type": "example.sync", "name": "alice"}))
            self.assertEqual(*both({"action": "set_password", "type": "example.sync", "name": "alice", "value": "pw2"}))
            self.assertEqual(*both({"action": "get_password", "type": "example.sync", "name": "alice"}))
            self.assertEqual(*both({"action": "get_data", "type": "example.sync", "name": "alice", "key": "k"}))
            self.assertEqual(*both({"action": "set_data", "type": "example.sync", "name": "alice", "key": "k2", "value": "v2"}))
            self.assertEqual(*both({"action": "get_data", "type": "example.sync", "name": "alice", "key": "k2"}))

            p_py, p_rs = both({"action": "prepare_token", "type": "example.sync", "name": "alice", "key": "oauth"})
            self.assertEqual(p_py["custom_tokens"], p_rs["custom_tokens"])
            self.assertEqual(
                reg_py.account_operation(
                    uid,
                    sha,
                    {
                        "action": "commit_token",
                        "type": "example.sync",
                        "name": "alice",
                        "key": "oauth",
                        "value": "t1",
                        "expected_uid": uid,
                        "expected_sha256": sha,
                        "revision": p_py["revision"],
                    },
                ),
                self.call(
                    {
                        "op": "account_op",
                        "registry_root": str(reg_rs.root),
                        "caller_uid": uid,
                        "caller_sha256": sha,
                        "request": {
                            "action": "commit_token",
                            "type": "example.sync",
                            "name": "alice",
                            "key": "oauth",
                            "value": "t1",
                            "expected_uid": uid,
                            "expected_sha256": sha,
                            "revision": p_rs["revision"],
                        },
                    }
                )["result"],
            )
            self.assertEqual(*both({"action": "get_token", "type": "example.sync", "name": "alice", "key": "oauth"}))
            self.assertEqual(*both({"action": "set_token", "type": "example.sync", "name": "alice", "key": "oauth", "value": "t2"}))
            self.assertEqual(*both({"action": "invalidate", "type": "example.sync", "value": "t2"}))
            self.assertEqual(*both({"action": "get_token", "type": "example.sync", "name": "alice", "key": "oauth"}))

            # Custom token actions
            self.assertEqual(*both({"action": "add", "type": "example.custom", "name": "bob", "password": None, "extras": {}}))
            pc_py, pc_rs = both({"action": "prepare_custom_token", "type": "example.custom", "name": "bob", "key": "scope"})
            self.assertEqual(pc_py["custom_tokens"], pc_rs["custom_tokens"])
            self.assertTrue(
                reg_py.account_operation(
                    uid,
                    sha,
                    {
                        "action": "commit_custom_token",
                        "type": "example.custom",
                        "name": "bob",
                        "key": "scope",
                        "value": "ct1",
                        "expected_uid": uid,
                        "expected_sha256": sha,
                        "revision": pc_py["revision"],
                        "expires_ms": 4102444800000,
                    },
                )
            )
            self.assertTrue(
                self.call(
                    {
                        "op": "account_op",
                        "registry_root": str(reg_rs.root),
                        "caller_uid": uid,
                        "caller_sha256": sha,
                        "request": {
                            "action": "commit_custom_token",
                            "type": "example.custom",
                            "name": "bob",
                            "key": "scope",
                            "value": "ct1",
                            "expected_uid": uid,
                            "expected_sha256": sha,
                            "revision": pc_rs["revision"],
                            "expires_ms": 4102444800000,
                        },
                    }
                )["result"]
            )
            self.assertEqual(*both({"action": "remove", "type": "example.sync", "name": "alice"}))
            self.assertEqual(*both({"action": "remove", "type": "example.custom", "name": "bob"}))

    def test_pending_intent_store_parity(self) -> None:
        with tempfile.TemporaryDirectory(prefix="shiraz-p7-pi-") as tmp:
            os.chmod(tmp, 0o700)
            tmp_path = Path(tmp)
            reg_py = PackageRegistry(tmp_path / "reg_py")
            reg_rs = PackageRegistry(tmp_path / "reg_rs")
            apk, _ = _build_apk(tmp_path / "pi.apk", "org.p7.pi", 1, "<application android:enabled=\"true\"/>")
            e_py = _enroll_py(reg_py, apk)
            e_rs = _enroll_py(reg_rs, apk)
            uid, sha = e_py["uid"], e_py["apk_sha256"]
            store_py = pending_intent_store.PendingIntentStore(reg_py)

            # NO_CREATE returns None on both
            self.assertIsNone(store_py.obtain(uid, sha, kind=1, request_code=7, identity=b"id", payload=b"p1", flags=IMMUTABLE | NO_CREATE))
            r_nc = self.call(
                {
                    "op": "pi_obtain",
                    "registry_root": str(reg_rs.root),
                    "caller_uid": uid,
                    "caller_sha256": sha,
                    "kind": 1,
                    "request_code": 7,
                    "identity_b64": base64.b64encode(b"id").decode(),
                    "payload_b64": base64.b64encode(b"p1").decode(),
                    "flags": IMMUTABLE | NO_CREATE,
                }
            )
            self.assertIsNone(r_nc["result"])

            # Create ONE_SHOT | MUTABLE -> inspect -> claim_send -> CanceledTokenError on 2nd inspect
            f_py = store_py.obtain(uid, sha, kind=1, request_code=7, identity=b"id", payload=b"p1", flags=MUTABLE | ONE_SHOT)
            f_rs = self.call(
                {
                    "op": "pi_obtain",
                    "registry_root": str(reg_rs.root),
                    "caller_uid": uid,
                    "caller_sha256": sha,
                    "kind": 1,
                    "request_code": 7,
                    "identity_b64": base64.b64encode(b"id").decode(),
                    "payload_b64": base64.b64encode(b"p1").decode(),
                    "flags": MUTABLE | ONE_SHOT,
                }
            )["result"]
            for k in ("package", "uid", "sha256", "kind", "flags"):
                self.assertEqual(f_py[k], f_rs[k])

            # UPDATE_CURRENT keeps same token
            u_py = store_py.obtain(uid, sha, kind=1, request_code=7, identity=b"id", payload=b"p2", flags=MUTABLE | ONE_SHOT | UPDATE_CURRENT)
            u_rs = self.call(
                {
                    "op": "pi_obtain",
                    "registry_root": str(reg_rs.root),
                    "caller_uid": uid,
                    "caller_sha256": sha,
                    "kind": 1,
                    "request_code": 7,
                    "identity_b64": base64.b64encode(b"id").decode(),
                    "payload_b64": base64.b64encode(b"p2").decode(),
                    "flags": MUTABLE | ONE_SHOT | UPDATE_CURRENT,
                }
            )["result"]
            self.assertEqual(u_py["token"], f_py["token"])
            self.assertEqual(u_rs["token"], f_rs["token"])

            # claim_send returns updated payload "p2" and consumes ONE_SHOT
            c_py = store_py.claim_send(uid, sha, u_py["token"])
            c_rs = self.call(
                {
                    "op": "pi_claim_send",
                    "registry_root": str(reg_rs.root),
                    "caller_uid": uid,
                    "caller_sha256": sha,
                    "token": u_rs["token"],
                }
            )["result"]
            self.assertEqual(c_py["payload"], b"p2")
            self.assertEqual(base64.b64decode(c_rs["payload_b64"]), b"p2")

            with self.assertRaises(CanceledTokenError):
                store_py.inspect(uid, sha, u_py["token"])
            miss_rs = self.call(
                {
                    "op": "pi_inspect",
                    "registry_root": str(reg_rs.root),
                    "caller_uid": uid,
                    "caller_sha256": sha,
                    "token": u_rs["token"],
                }
            )
            self.assertEqual(miss_rs["ok"], False)
            self.assertEqual(miss_rs["canceled"], True)

            # CANCEL_CURRENT replaces existing token
            o2_py = store_py.obtain(uid, sha, kind=2, request_code=9, identity=b"id2", payload=b"x", flags=IMMUTABLE)
            r2_py = store_py.obtain(uid, sha, kind=2, request_code=9, identity=b"id2", payload=b"y", flags=IMMUTABLE | CANCEL_CURRENT)
            self.assertNotEqual(o2_py["token"], r2_py["token"])
            o2_rs = self.call(
                {
                    "op": "pi_obtain",
                    "registry_root": str(reg_rs.root),
                    "caller_uid": uid,
                    "caller_sha256": sha,
                    "kind": 2,
                    "request_code": 9,
                    "identity_b64": base64.b64encode(b"id2").decode(),
                    "payload_b64": base64.b64encode(b"x").decode(),
                    "flags": IMMUTABLE,
                }
            )["result"]
            r2_rs = self.call(
                {
                    "op": "pi_obtain",
                    "registry_root": str(reg_rs.root),
                    "caller_uid": uid,
                    "caller_sha256": sha,
                    "kind": 2,
                    "request_code": 9,
                    "identity_b64": base64.b64encode(b"id2").decode(),
                    "payload_b64": base64.b64encode(b"y").decode(),
                    "flags": IMMUTABLE | CANCEL_CURRENT,
                }
            )["result"]
            self.assertNotEqual(o2_rs["token"], r2_rs["token"])

    def test_jobs_store_work_constraints_and_recovery_parity(self) -> None:
        with tempfile.TemporaryDirectory(prefix="shiraz-p7-job-") as tmp:
            os.chmod(tmp, 0o700)
            tmp_path = Path(tmp)
            reg_py = PackageRegistry(tmp_path / "reg_py")
            reg_rs = PackageRegistry(tmp_path / "reg_rs")
            apk, _ = _build_apk(
                tmp_path / "job.apk",
                "org.p7.job",
                1,
                "<uses-permission android:name=\"android.permission.RECEIVE_BOOT_COMPLETED\"/>"
                "<application android:enabled=\"true\">"
                "<service android:name=\"org.p7.job.JobSvc\" android:permission=\"android.permission.BIND_JOB_SERVICE\"/>"
                "</application>",
            )
            e_py = _enroll_py(reg_py, apk)
            e_rs = _enroll_py(reg_rs, apk)
            uid, sha = e_py["uid"], e_py["apk_sha256"]

            job_def = {
                "version": 2,
                "id": 5,
                "component": "org.p7.job.JobSvc",
                "persisted": False,
                "minimum_latency_ms": 0,
                "deadline_ms": None,
                "interval_ms": 0,
                "flex_ms": 0,
                "initial_backoff_ms": 10000,
                "backoff_policy": 0,
                "requires_storage_not_low": True,
                "extras": {"k": {"type": "string", "value": "v"}},
            }
            # Clock & storage parity
            clk_py = job_clock.sample()
            clk_rs = self.call({"op": "job_sample_clock"})
            self.assertEqual(clk_py.boot_id, clk_rs["clock"]["boot_id"])

            obs_py = job_constraints.observe_storage(tmp_path)
            obs_rs = self.call({"op": "job_observe_storage", "path": str(tmp_path)})["storage"]
            self.assertIsNotNone(obs_py)
            self.assertEqual(obs_py.total_bytes, obs_rs["total_bytes"])
            self.assertEqual(obs_py.low_threshold_bytes, obs_rs["low_threshold_bytes"])

            # work_enqueue & handle_job_work parity
            py_j = job_work.enqueue(reg_py, uid, sha, job_def, b"work-1")
            py_wid = py_j["work_id"]
            rs_enq = self.call(
                {
                    "op": "job_work_enqueue",
                    "registry_root": str(reg_rs.root),
                    "caller_uid": uid,
                    "caller_sha256": sha,
                    "definition": job_def,
                    "payload_b64": base64.b64encode(b"work-1").decode(),
                }
            )
            self.assertEqual(len(py_j["revision"]), 32)
            self.assertEqual(len(rs_enq["revision"]), 32)
            self.assertEqual(py_wid, rs_enq["work_id"])

            # Recovery flow + flock check in Rust
            rec_rs = self.call(
                {
                    "op": "job_recovery_flow",
                    "registry_root": str(reg_rs.root),
                    "uid": uid,
                    "sha256": sha,
                    "job_id": 5,
                    "revision": rs_enq["revision"],
                }
            )
            self.assertTrue(rec_rs["ok"])
            self.assertEqual(rec_rs["candidates_before"], 1)
            self.assertFalse(rec_rs["probe_while_held"])
            self.assertFalse(rec_rs["recover_while_held"])
            self.assertTrue(rec_rs["recover_after_close"])
            self.assertEqual(rec_rs["candidates_after"], 0)
            self.assertTrue(rec_rs["retired"])

            # Clean up py claim/dequeue parity check
            cl_py = job_store.claim(reg_py, uid, sha, 5, py_j["revision"], require_due=True)
            self.assertIsNotNone(cl_py)
            dq_py = job_work_wire.handle(reg_py, cl_py, {"op": "work_dequeue"})
            self.assertFalse(dq_py["drained"])
            comp_py = job_work_wire.handle(reg_py, cl_py, {"op": "work_complete", "id": dq_py["item"]["id"]})
            self.assertTrue(comp_py["completed"])
            self.assertTrue(comp_py["drained"])

    def test_sync_requests_and_dispatch_outcome_parity(self) -> None:
        with tempfile.TemporaryDirectory(prefix="shiraz-p7-sync-") as tmp:
            os.chmod(tmp, 0o700)
            tmp_path = Path(tmp)
            reg_py = PackageRegistry(tmp_path / "reg_py")
            reg_rs = PackageRegistry(tmp_path / "reg_rs")
            auth_xml = (
                f'<account-authenticator xmlns:android="{ANDROID}" android:accountType="example.sync"/>'
            ).encode("utf-8")
            sync_xml = (
                f'<sync-adapter xmlns:android="{ANDROID}" '
                'android:contentAuthority="example.auth" android:accountType="example.sync" '
                'android:allowParallelSyncs="true"/>'
            ).encode("utf-8")
            apk, _ = _build_apk(
                tmp_path / "sync.apk",
                "org.p7.sync",
                1,
                "<application android:enabled=\"true\">"
                "<service android:name=\"org.p7.sync.Auth\" android:exported=\"true\">"
                "<intent-filter><action android:name=\"android.accounts.AccountAuthenticator\"/></intent-filter>"
                "<meta-data android:name=\"android.accounts.AccountAuthenticator\" android:resource=\"@xml/auth\"/>"
                "</service>"
                "<service android:name=\"org.p7.sync.Sync\" android:exported=\"true\">"
                "<intent-filter><action android:name=\"android.content.SyncAdapter\"/></intent-filter>"
                "<meta-data android:name=\"android.content.SyncAdapter\" android:resource=\"@xml/sync\"/>"
                "</service>"
                "</application>",
                {"res/xml/auth.xml": auth_xml, "res/xml/sync.xml": sync_xml},
            )
            e_py = _enroll_py(reg_py, apk)
            e_rs = _enroll_py(reg_rs, apk)
            uid, sha = e_py["uid"], e_py["apk_sha256"]

            add_req = {"action": "add", "type": "example.sync", "name": "alice", "password": None, "extras": {}}
            reg_py.account_operation(uid, sha, add_req)
            self.call({"op": "account_op", "registry_root": str(reg_rs.root), "caller_uid": uid, "caller_sha256": sha, "request": add_req})

            # Compare request_id generation + backoff
            sync_req = {
                "authority": "example.auth",
                "account": {"type": "example.sync", "name": "alice"},
                "extras": {"n": {"type": "int", "value": 1}, "f": {"type": "double", "value": 1.0}},
            }
            # Sync account_revision matches on shared DB; test shared DB interop too!
            reg_shared = PackageRegistry(tmp_path / "reg_shared")
            e_sh = _enroll_py(reg_shared, apk)
            uid_s, sha_s = e_sh["uid"], e_sh["apk_sha256"]
            reg_shared.account_operation(uid_s, sha_s, add_req)

            ids_py = reg_shared.request_sync(uid_s, sha_s, sync_req)
            rs_pending = self.call({"op": "sync_pending", "registry_root": str(reg_shared.root)})["pending"]
            self.assertEqual([r["request_id"] for r in rs_pending], ids_py)

            # Re-enqueue same extras via Rust -> deduplicates to EXACT SAME SHA-256 request_id!
            ids_rs = self.call(
                {
                    "op": "sync_enqueue",
                    "registry_root": str(reg_shared.root),
                    "caller_uid": uid_s,
                    "caller_sha256": sha_s,
                    "request": sync_req,
                }
            )["request_ids"]
            self.assertEqual(ids_rs, ids_py)

            # Retry backoff 30_000ms parity
            cl_rs = self.call({"op": "sync_claim", "registry_root": str(reg_shared.root), "request_id": ids_rs[0], "now_ms": 1000})["claim"]
            self.assertIsNotNone(cl_rs)
            self.call(
                {
                    "op": "sync_finish",
                    "registry_root": str(reg_shared.root),
                    "request_id": ids_rs[0],
                    "token": cl_rs["claim_token"],
                    "success": False,
                    "status": "retry",
                    "delay_until": 0,
                    "now_ms": 1000,
                }
            )
            self.assertIsNone(reg_shared.claim_sync_request(ids_rs[0], now_ms=2000))
            cl_py2 = reg_shared.claim_sync_request(ids_rs[0], now_ms=31000)
            self.assertIsNotNone(cl_py2)
            self.assertTrue(reg_shared.finish_sync_request(ids_rs[0], cl_py2["claim_token"], success=True, status="succeeded", now_ms=31000))

            # sync_dispatch.outcome parity
            for sample in (
                {
                    "ok": True,
                    "canceled": False,
                    "hard_error": False,
                    "soft_error": False,
                    "full_sync_requested": False,
                    "more_records": False,
                    "partial_sync_unavailable": False,
                    "delay_until": 0,
                    "already_in_progress": False,
                },
                {
                    "ok": True,
                    "canceled": False,
                    "hard_error": True,
                    "soft_error": False,
                    "full_sync_requested": False,
                    "more_records": False,
                    "partial_sync_unavailable": False,
                    "delay_until": 500,
                    "already_in_progress": False,
                },
                {
                    "ok": True,
                    "canceled": False,
                    "hard_error": False,
                    "soft_error": True,
                    "full_sync_requested": False,
                    "more_records": False,
                    "partial_sync_unavailable": False,
                    "delay_until": 0,
                    "already_in_progress": False,
                },
            ):
                py_out = sync_dispatch.outcome(sample)
                rs_out = self.call({"op": "sync_parse_outcome", "reply": sample})
                self.assertEqual(rs_out["status"], py_out)

    def test_live_python_client_against_rust_service_broker(self) -> None:
        with tempfile.TemporaryDirectory(prefix="shiraz-p7-live-") as tmp:
            os.chmod(tmp, 0o700)
            tmp_path = Path(tmp)
            reg_py = PackageRegistry(tmp_path / "reg_py")
            reg_rs = PackageRegistry(tmp_path / "reg_rs")

            auth_xml = (
                f'<account-authenticator xmlns:android="{ANDROID}" android:accountType="example.sync"/>'
            ).encode("utf-8")
            sync_xml = (
                f'<sync-adapter xmlns:android="{ANDROID}" '
                'android:contentAuthority="example.auth" android:accountType="example.sync"/>'
            ).encode("utf-8")
            apk_a, _ = _build_apk(
                tmp_path / "alpha.apk",
                "org.p7.alpha",
                1,
                "<uses-permission android:name=\"android.permission.RECEIVE_BOOT_COMPLETED\"/>"
                "<application android:enabled=\"true\">"
                "<activity android:name=\"org.p7.alpha.Main\" android:exported=\"true\"/>"
                "<provider android:name=\"org.p7.alpha.Prov\" android:authorities=\"org.p7.alpha.prov\" android:exported=\"true\"/>"
                "<service android:name=\"org.p7.alpha.JobSvc\" android:permission=\"android.permission.BIND_JOB_SERVICE\"/>"
                "<service android:name=\"org.p7.alpha.Auth\" android:exported=\"true\">"
                "<intent-filter><action android:name=\"android.accounts.AccountAuthenticator\"/></intent-filter>"
                "<meta-data android:name=\"android.accounts.AccountAuthenticator\" android:resource=\"@xml/auth\"/>"
                "</service>"
                "<service android:name=\"org.p7.alpha.Sync\" android:exported=\"true\">"
                "<intent-filter><action android:name=\"android.content.SyncAdapter\"/></intent-filter>"
                "<meta-data android:name=\"android.content.SyncAdapter\" android:resource=\"@xml/sync\"/>"
                "</service>"
                "</application>",
                {"res/xml/auth.xml": auth_xml, "res/xml/sync.xml": sync_xml},
            )
            e_py = _enroll_py(reg_py, apk_a)
            e_rs = _enroll_py(reg_rs, apk_a)
            uid, sha = e_py["uid"], e_py["apk_sha256"]

            sock_path = tmp_path / "broker.sock"
            self.assertTrue(
                self.call({"op": "broker_start", "registry_root": str(reg_rs.root), "socket_path": str(sock_path)})["ok"]
            )

            def open_rust_session(pkg: str, digest: str, proc_name: str | None = None) -> socket.socket:
                cli = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                cli.connect(str(sock_path))
                try:
                    broker_wire.write_packet(
                        cli,
                        {"package": pkg, "apk_sha256": digest, "process_name": proc_name},
                    )
                    rep, fds = broker_wire.read_packet(cli, idle_timeout=5.0, max_descriptors=1)
                    self.assertTrue(rep["ok"], f"open_session failed: {rep}")
                    self.assertEqual(len(fds), 1)
                    return socket.socket(fileno=fds[0])
                finally:
                    cli.close()

            def py_act_launcher(_ident, _act):
                a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
                try:
                    b.sendall(b"activity-ok")
                finally:
                    b.close()
                return a

            def py_terminator(_ident, pid):
                if pid == 9999:
                    raise PermissionError("Rejected pid")

            try:
                with service_broker.ServiceBroker(
                    reg_py,
                    activity_launcher=py_act_launcher,
                    process_terminator=py_terminator,
                ) as py_broker:
                    with (
                        py_broker.open_session("org.p7.alpha", sha, process_name="org.p7.alpha:main") as py_sock,
                        open_rust_session("org.p7.alpha", sha, "org.p7.alpha:main") as rs_sock,
                    ):
                        def call_both(req: dict, expect_fd: bool = False):
                            broker_wire.write_packet(py_sock, req)
                            broker_wire.write_packet(rs_sock, req)
                            r_py, f_py = broker_wire.read_packet(py_sock, idle_timeout=5.0, max_descriptors=1)
                            r_rs, f_rs = broker_wire.read_packet(rs_sock, idle_timeout=5.0, max_descriptors=1)
                            if not expect_fd:
                                for fd in f_py + f_rs:
                                    os.close(fd)
                            return r_py, f_py, r_rs, f_rs

                        # Differential JSON ops
                        def norm_meta(resp: dict, root: Path) -> dict:
                            copied = json.loads(json.dumps(resp))
                            meta = copied.get("metadata")
                            if isinstance(meta, dict):
                                if "dataDir" in meta:
                                    meta["dataDir"] = "<DATA_APPS>/" + meta["dataDir"].split("/data/apps/", 1)[-1]
                                if "sourceDir" in meta:
                                    meta["sourceDir"] = meta["sourceDir"].replace(str(root), "<REG>")
                            return copied

                        for req in (
                            {"op": "terminate_process", "pid": 42},
                            {"op": "terminate_process", "pid": 9999},
                            {"op": "list_packages"},
                            {"op": "lookup_package", "uid": uid},
                            {"op": "compare_signatures", "kind": "uid", "first": uid, "second": uid},
                            {"op": "check_permission", "permission": "android.permission.INTERNET", "kind": "package", "subject": "org.p7.alpha"},
                            {"op": "package_metadata", "package": "org.p7.alpha"},
                            {"op": "resolve_provider", "authority": "org.p7.alpha.prov", "access": "read"},
                            {"op": "resolve_activity", "package": "org.p7.alpha", "component": "org.p7.alpha.Main"},
                            {"op": "list_authenticators"},
                            {"op": "list_sync_adapters"},
                            {"op": "list_selected_sync_adapters"},
                        ):
                            rp, _, rr, _ = call_both(req)
                            if req["op"] == "package_metadata":
                                rp = norm_meta(rp, reg_py.root)
                                rr = norm_meta(rr, reg_rs.root)
                            self.assertEqual(rp, rr, f"Mismatch for {req}:\npy={rp}\nrs={rr}")

                        # open_activity SCM_RIGHTS FD + release_activity
                        oa_req = {
                            "op": "open_activity",
                            "package": "org.p7.alpha",
                            "component": "org.p7.alpha.Main",
                            "expected_uid": uid,
                            "expected_sha256": sha,
                        }
                        rp, fp, rr, fr = call_both(oa_req, expect_fd=True)
                        self.assertTrue(rp["ok"] and rr["ok"])
                        self.assertEqual(rp["activity"], rr["activity"])
                        self.assertEqual(len(fp), 1)
                        self.assertEqual(len(fr), 1)
                        with socket.socket(fileno=fp[0]) as sp, socket.socket(fileno=fr[0]) as sr:
                            self.assertEqual(sp.recv(64), b"activity-ok")
                            self.assertEqual(sr.recv(64), b"activity-ok")
                        broker_wire.write_packet(py_sock, {"op": "release_activity", "lease": rp["lease"]})
                        rel_py, _ = broker_wire.read_packet(py_sock, idle_timeout=5.0)
                        broker_wire.write_packet(rs_sock, {"op": "release_activity", "lease": rr["lease"]})
                        rel_rs, _ = broker_wire.read_packet(rs_sock, idle_timeout=5.0)
                        self.assertEqual(rel_py, rel_rs)

                        # Dynamic receivers register -> query -> unregister (compare py & rs!)
                        dyn_id = "c" * 32
                        reg_req = {
                            "op": "register_dynamic_receiver",
                            "receiver": dyn_id,
                            "filter": {
                                "action": ["org.p7.DYN"],
                                "category": [],
                                "scheme": [],
                                "mime": [],
                                "priority": 5,
                            },
                            "permission": None,
                            "flags": 2,
                        }
                        rp_reg, _, rr_reg, _ = call_both(reg_req)
                        self.assertTrue(rp_reg["ok"] and rr_reg["ok"], f"py={rp_reg} rs={rr_reg}")
                        self.assertEqual(len(rp_reg["registration"]), 32)
                        self.assertEqual(len(rr_reg["registration"]), 32)
                        with (
                            py_broker.open_session("org.p7.alpha", sha) as py_caller,
                            open_rust_session("org.p7.alpha", sha) as rs_caller,
                        ):
                            q_req = {"op": "query_dynamic_receivers", "action": "org.p7.DYN"}
                            broker_wire.write_packet(py_caller, q_req)
                            broker_wire.write_packet(rs_caller, q_req)
                            rp_q, _ = broker_wire.read_packet(py_caller, idle_timeout=5.0)
                            rr_q, _ = broker_wire.read_packet(rs_caller, idle_timeout=5.0)
                            self.assertEqual(len(rp_q["receivers"]), 1)
                            self.assertEqual(len(rr_q["receivers"]), 1)
                            self.assertEqual(rp_q["receivers"][0]["process"], rr_q["receivers"][0]["process"])
                            self.assertEqual(rp_q["receivers"][0]["receiver"], rr_q["receivers"][0]["receiver"])
                        rp_unreg, _, rr_unreg, _ = call_both({"op": "unregister_dynamic_receiver", "receiver": dyn_id})
                        self.assertEqual(rp_unreg, rr_unreg)
                        self.assertTrue(rr_unreg["ok"])

                        # "categories": null parity on query_receivers & resolve_service_action
                        for null_cat_req in (
                            {"op": "query_receivers", "package": "org.p7.alpha", "action": "org.p7.NONE", "categories": None},
                            {"op": "resolve_service_action", "package": "org.p7.alpha", "action": "org.p7.NONE", "categories": None},
                        ):
                            rp_nc, _, rr_nc, _ = call_both(null_cat_req)
                            self.assertEqual(rp_nc, rr_nc, f"categories=None mismatch for {null_cat_req}")

                        # Non-ASCII dynamic receiver byte limit (18000 UTF-8 bytes < 32768, > 36000 ASCII-escaped bytes)
                        snow_chunk = "\u2603" * 2000
                        ascii_over_req = {
                            "op": "register_dynamic_receiver",
                            "receiver": "e" * 32,
                            "filter": {
                                "action": [f"a{snow_chunk}", f"b{snow_chunk}", f"c{snow_chunk}"],
                                "category": [],
                                "scheme": [],
                                "mime": [],
                                "priority": 0,
                            },
                            "permission": None,
                            "flags": 2,
                        }
                        rp_ov, _, rr_ov, _ = call_both(ascii_over_req)
                        self.assertEqual(rp_ov, rr_ov)
                        self.assertEqual(rr_ov["ok"], False)
                        self.assertEqual(rr_ov["error"], "Dynamic receiver registration byte limit")

                        # watch_accounts + add notice + unwatch_accounts
                        broker_wire.write_packet(rs_sock, {"op": "watch_accounts"})
                        rw, w_fds = broker_wire.read_packet(rs_sock, idle_timeout=5.0, max_descriptors=1)
                        self.assertTrue(rw["ok"])
                        watch_sock = socket.socket(fileno=w_fds[0])
                        try:
                            broker_wire.write_packet(
                                rs_sock,
                                {
                                    "op": "account_operation",
                                    "request": {
                                        "action": "add",
                                        "type": "example.sync",
                                        "name": "live_u",
                                        "password": None,
                                        "extras": {},
                                    },
                                },
                            )
                            add_rep, _ = broker_wire.read_packet(rs_sock, idle_timeout=5.0)
                            self.assertTrue(add_rep["result"])
                            notice, _ = broker_wire.read_packet(watch_sock, idle_timeout=5.0)
                            self.assertNotEqual(notice["revision"], rw["revision"])
                            broker_wire.write_packet(rs_sock, {"op": "unwatch_accounts", "lease": rw["lease"]})
                            uw_rep, _ = broker_wire.read_packet(rs_sock, idle_timeout=5.0)
                            self.assertTrue(uw_rep["ok"])
                        finally:
                            watch_sock.close()

                        # Quiesce -> verify live session closed & new session rejected -> Resume -> verify restored
                        q_res = self.call({"op": "broker_quiesce", "package": "org.p7.alpha", "expected_sha256": sha, "expected_uid": uid})
                        self.assertTrue(q_res["changed"])
                        with self.assertRaises((EOFError, OSError)):
                            broker_wire.write_packet(rs_sock, {"op": "resolve_activity", "package": "org.p7.alpha", "component": "org.p7.alpha.Main"})
                            broker_wire.read_packet(rs_sock, idle_timeout=2.0)

                        # Wait for broker_resume -> new session works again!
                        res_res = self.call({"op": "broker_resume", "package": "org.p7.alpha", "expected_sha256": sha, "expected_uid": uid})
                        self.assertTrue(res_res["changed"])
                        with open_rust_session("org.p7.alpha", sha) as rs_sock2:
                            broker_wire.write_packet(rs_sock2, {"op": "resolve_activity", "package": "org.p7.alpha", "component": "org.p7.alpha.Main"})
                            r_rep, _ = broker_wire.read_packet(rs_sock2, idle_timeout=5.0)
                            self.assertTrue(r_rep["ok"])
            finally:
                self.assertTrue(self.call({"op": "broker_stop"})["ok"])

    def test_oversized_reply_parity_keeps_session_open(self) -> None:
        with tempfile.TemporaryDirectory(prefix="shiraz-p7-big-") as tmp:
            os.chmod(tmp, 0o700)
            tmp_path = Path(tmp)
            reg_py = PackageRegistry(tmp_path / "reg_py")
            reg_rs = PackageRegistry(tmp_path / "reg_rs")
            pad = "a" * 310
            receivers_xml = "".join(
                f'<receiver android:name="org.p7.big.R{i:03d}_{pad}" android:exported="true">'
                f'<intent-filter><action android:name="org.p7.BIG_ACT"/></intent-filter></receiver>'
                for i in range(210)
            )
            apk_big, _ = _build_apk(
                tmp_path / "big.apk",
                "org.p7.big",
                1,
                f'<application android:enabled="true">{receivers_xml}</application>',
            )
            e_py = _enroll_py(reg_py, apk_big)
            e_rs = _enroll_py(reg_rs, apk_big)
            sha = e_py["apk_sha256"]
            self.assertEqual(sha, e_rs["apk_sha256"])

            sock_path = tmp_path / "broker.sock"
            self.assertTrue(
                self.call({"op": "broker_start", "registry_root": str(reg_rs.root), "socket_path": str(sock_path)})["ok"]
            )
            try:
                cli = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                cli.connect(str(sock_path))
                try:
                    broker_wire.write_packet(cli, {"package": "org.p7.big", "apk_sha256": sha, "process_name": None})
                    rep, fds = broker_wire.read_packet(cli, idle_timeout=5.0, max_descriptors=1)
                    self.assertTrue(rep["ok"])
                    rs_sock = socket.socket(fileno=fds[0])
                finally:
                    cli.close()

                with service_broker.ServiceBroker(reg_py) as py_broker, py_broker.open_session("org.p7.big", sha) as py_sock, rs_sock:
                    big_req = {"op": "query_receivers", "package": "org.p7.big", "action": "org.p7.BIG_ACT"}
                    broker_wire.write_packet(py_sock, big_req)
                    broker_wire.write_packet(rs_sock, big_req)
                    rp_big, _ = broker_wire.read_packet(py_sock, idle_timeout=5.0)
                    rr_big, _ = broker_wire.read_packet(rs_sock, idle_timeout=5.0)
                    self.assertEqual(rp_big, rr_big)
                    self.assertEqual(rr_big["ok"], False)
                    self.assertEqual(rr_big["error"], "Broker reply size or descriptor count")

                    # Session must still be alive on both Python and Rust!
                    broker_wire.write_packet(py_sock, {"op": "list_packages"})
                    broker_wire.write_packet(rs_sock, {"op": "list_packages"})
                    rp_lp, _ = broker_wire.read_packet(py_sock, idle_timeout=5.0)
                    rr_lp, _ = broker_wire.read_packet(rs_sock, idle_timeout=5.0)
                    self.assertEqual(rp_lp, rr_lp)
                    self.assertTrue(rr_lp["ok"])
            finally:
                self.assertTrue(self.call({"op": "broker_stop"})["ok"])


if __name__ == "__main__":
    unittest.main()
