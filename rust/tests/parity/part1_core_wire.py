#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Differential parity tests comparing Rust `shiraz-types` & `shiraz-wire` against Python/Java/C++."""

import base64
import json
import math
import os
from pathlib import Path
import random
import struct
import subprocess
import sys
import unittest

TESTS_DIR = Path(__file__).resolve().parent
RUST_ROOT = TESTS_DIR.parent.parent
REPO_ROOT = RUST_ROOT.parent
SRC_DIR = REPO_ROOT / "src"
PY_TESTS_DIR = REPO_ROOT / "tests"
SCRIPTS_DIR = REPO_ROOT / "scripts"

for p in (str(SRC_DIR), str(PY_TESTS_DIR), str(SCRIPTS_DIR)):
    if p not in sys.path:
        sys.path.insert(0, p)

from shiraz import architecture, broker_wire, job_definition, launch_settings, platform_paths, runtime, sync_dispatch_wire, sync_requests, warm_pool
from shiraz.apk import FormatError
from shiraz.pending_intent_dispatch import LIVE_PREFIX, live_reference
from shiraz.pending_intent_wire import blob as pi_blob
from shiraz.sandbox import SandboxPolicy
import darwin_cache_mapping_catalog as darwin_cat


def _ref_spr_filename(name: str) -> str:
    units = []
    raw = name.encode("utf-16-be")
    for i in range(0, len(raw), 2):
        units.append(struct.unpack(">H", raw[i : i + 2])[0])
    if len(units) > 512:
        raise ValueError("Preference name too long")
    out = ["n"]
    for idx, unit in enumerate(units):
        if idx != 0 and idx % 30 == 0:
            out.append("/n")
        out.append(f"{unit:04x}")
    out.append(".spr")
    return "".join(out)


def _ref_spr_encode(entries: dict) -> bytes:
    buf = bytearray(struct.pack(">Ii", 0x53505231, len(entries)))

    def write_u16_str(text):
        if text is None:
            buf.extend(struct.pack(">i", -1))
            return
        raw = text.encode("utf-16-be")
        buf.extend(struct.pack(">i", len(raw) // 2))
        buf.extend(raw)

    for k, node in sorted(entries.items()):
        write_u16_str(k)
        kind, val = node["type"], node["value"]
        if kind == "string":
            buf.append(1)
            write_u16_str(val)
        elif kind == "int":
            buf.append(2)
            buf.extend(struct.pack(">i", val))
        elif kind == "long":
            buf.append(3)
            buf.extend(struct.pack(">q", val))
        elif kind == "float_bits":
            buf.append(4)
            buf.extend(struct.pack(">I", val))
        elif kind == "boolean":
            buf.extend(bytes([5, 1 if val else 0]))
        elif kind == "string_set":
            buf.append(6)
            buf.extend(struct.pack(">i", len(val)))
            for item in val:
                write_u16_str(item)
        else:
            raise ValueError(kind)
    return bytes(buf)


class CoreWireParityTests(unittest.TestCase):
    proc = None

    @classmethod
    def setUpClass(cls) -> None:
        build = subprocess.run(
            [
                "cargo",
                "build",
                "--manifest-path",
                str(RUST_ROOT / "Cargo.toml"),
                "-p",
                "shiraz-wire",
                "--example",
                "wire_parity",
            ],
            cwd=str(RUST_ROOT),
            capture_output=True,
            text=True,
            check=False,
        )
        if build.returncode != 0:
            raise RuntimeError(f"Failed to build wire_parity example:\n{build.stderr}")
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(RUST_ROOT / "target")))
        exe = target_dir / "debug" / "examples" / ("wire_parity.exe" if os.name == "nt" else "wire_parity")
        if not exe.is_file():
            raise RuntimeError(f"Missing wire_parity binary at {exe}")
        cls.proc = subprocess.Popen(
            [str(exe)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            cwd=str(RUST_ROOT),
        )

    @classmethod
    def tearDownClass(cls) -> None:
        if cls.proc is not None:
            try:
                if cls.proc.stdin:
                    cls.proc.stdin.close()
                cls.proc.wait(timeout=5)
            except Exception:
                cls.proc.kill()
                cls.proc.wait(timeout=5)

    def call(self, payload: dict) -> dict:
        assert self.proc is not None and self.proc.stdin is not None and self.proc.stdout is not None
        self.proc.stdin.write(json.dumps(payload, allow_nan=False) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            err = self.proc.stderr.read() if self.proc.stderr else ""
            self.fail(f"wire_parity exited prematurely: {err}")
        return json.loads(line)

    def test_types_ids_abi_settings_sandbox_and_profile(self):
        # PackageName parity against platform_paths._PACKAGE_RE
        for pkg in ("com.example.app", "org.foss.app_1"):
            res = self.call({"op": "types_package_name", "value": pkg})
            self.assertTrue(res["ok"])
            self.assertEqual(res["value"], pkg)
            self.assertIsNotNone(platform_paths._PACKAGE_RE.fullmatch(pkg))
        for bad in ("", "noperiod", "../escape", "com.example/evil", "invalid"):
            res = self.call({"op": "types_package_name", "value": bad})
            self.assertFalse(res["ok"])
            self.assertIsNone(platform_paths._PACKAGE_RE.fullmatch(bad))

        # ProcessName normalization parity
        for raw in (":restart", "shared.worker"):
            py = runtime.normalize_process_name("sample.app", raw)
            rs = self.call({"op": "types_process_normalize", "package": "sample.app", "raw": raw})
            self.assertTrue(rs["ok"])
            self.assertEqual(rs["value"], py)
        for bad in ("", ":", "../worker", "sample.app:one:two", "foreign:worker", "name\n-Dextra=x"):
            with self.assertRaises(FormatError):
                runtime.normalize_process_name("sample.app", bad)
            rs = self.call({"op": "types_process_normalize", "package": "sample.app", "raw": bad})
            self.assertFalse(rs["ok"])
        # Challenger #4: ProcessName::normalize rejects normalized len > 1024
        self.assertFalse(
            self.call({"op": "types_process_normalize", "package": "a" * 600, "raw": ":" + "b" * 600})["ok"]
        )

        # ComponentName qualify & Uid parity (previously uncalled wire_parity ops)
        for pkg, raw, exp in [
            ("com.example", ".MainActivity", "com.example.MainActivity"),
            ("com.example", "MainActivity", "com.example.MainActivity"),
            ("com.example", "other.pkg.Act", "other.pkg.Act"),
        ]:
            rs_comp = self.call({"op": "types_component_qualify", "package": pkg, "raw": raw})
            self.assertTrue(rs_comp["ok"])
            self.assertEqual(rs_comp["value"], exp)
        self.assertFalse(self.call({"op": "types_component_qualify", "package": "com.example", "raw": "..Bad"})["ok"])

        self.assertEqual(self.call({"op": "types_uid", "value": 10000})["value"], 10000)
        for bad_uid in (True, 9999, 20000, "10000", None):
            self.assertFalse(self.call({"op": "types_uid", "value": bad_uid})["ok"])

        # HostOs & Abi & PageSize parity
        for system in ("Linux", "Darwin", "macOS", "MINGW64_NT"):
            rs = self.call({"op": "types_host_os", "system": system})
            self.assertTrue(rs["ok"])
            self.assertEqual(rs["os"], platform_paths.host_os(system))
        for machine in ("x86_64", "amd64", "aarch64", "arm64", "riscv64"):
            rs = self.call({"op": "types_abi", "machine": machine, "abis": ["arm64-v8a"]})
            self.assertEqual(rs["abi"], architecture.native_abi(machine))
            self.assertEqual(rs["supports"], architecture.supports_native_abis(["arm64-v8a"], machine))
        for system, machine, p_align in [("Darwin", "arm64", 4096), ("Darwin", "arm64", 16384), ("Linux", "x86_64", 4096)]:
            rs = self.call({"op": "types_page_size", "system": system, "machine": machine, "p_align": p_align})
            ps = architecture.host_page_size(system, machine)
            self.assertEqual(rs["page_size"], ps)
            self.assertEqual(rs["copy_load"], architecture.elf_needs_copy_load(p_align, ps))

        # LaunchSettings parity
        self.assertEqual(
            self.call({"op": "types_normalize_settings", "settings": None})["settings"],
            launch_settings.normalize_settings(None),
        )
        valid_s = {"width": 480, "height": 800, "sandbox": True, "allow_network": False, "log_level": "DEBUG", "frames": 10}
        self.assertEqual(
            self.call({"op": "types_normalize_settings", "settings": valid_s})["settings"],
            launch_settings.normalize_settings(valid_s),
        )
        for bad_s in (
            [],
            {"width": True},
            {"height": 0},
            {"width": 8193},
            {"width": 8192, "height": 8192},
            {"timeout": True},
            {"timeout": 0},
            {"timeout": 2**31},
            {"frames": True},
            {"frames": 601},
            {"snapshot": "relative.ppm"},
            {"snapshot": "///foo"},
            {"snapshot": "/foo//bar"},
            {"device_profile": "/tmp/../profile.json"},
            {"native_code": 1},
            {"sandbox": 1},
            {"allow_network": 0},
            {"sandbox": False, "allow_network": False},
            {"log_level": "unknown"},
            {"classpath": "/tmp"},
        ):
            with self.assertRaises(FormatError):
                launch_settings.normalize_settings(bad_s)
            self.assertFalse(self.call({"op": "types_normalize_settings", "settings": bad_s})["ok"])
            if isinstance(bad_s, dict):
                self.assertFalse(self.call({"op": "types_launch_settings_serde", "settings": bad_s})["ok"])

        # Challenger #5: POSIX os.path.normpath preserves leading "//" and "//foo"
        for ds_path in ("//", "//foo", "//foo/bar"):
            for key in ("snapshot", "device_profile"):
                py_ds = launch_settings.normalize_settings({key: ds_path})
                rs_ds = self.call({"op": "types_normalize_settings", "settings": {key: ds_path}})
                self.assertTrue(rs_ds["ok"], f"Rust rejected {key}={ds_path!r}: {rs_ds}")
                self.assertEqual(rs_ds["settings"][key], py_ds[key])

        # SandboxPolicy parity
        py_sp = SandboxPolicy(package_name="com.example.app", data_dir="/data/app", cache_dir="/cache/app")
        rs_sp = self.call(
            {
                "op": "types_sandbox_policy",
                "policy": {"package_name": "com.example.app", "data_dir": "/data/app", "cache_dir": "/cache/app"},
            }
        )
        self.assertTrue(rs_sp["ok"])
        self.assertEqual(rs_sp["policy"]["memory_limit_mb"], py_sp.memory_limit_mb)
        self.assertEqual(rs_sp["policy"]["max_processes"], py_sp.max_processes)
        for bad_sp in (
            {"package_name": "invalid", "data_dir": "/data", "cache_dir": "/cache"},
            {"package_name": "com.example.app", "data_dir": "/data\n", "cache_dir": "/cache"},
            {"package_name": "com.example.app", "data_dir": "/data", "cache_dir": ""},
            {"package_name": "com.example.app", "data_dir": "/data", "cache_dir": "/cache", "memory_limit_mb": 0},
            {"package_name": "com.example.app", "data_dir": "/data", "cache_dir": "/cache", "max_processes": 0},
        ):
            self.assertFalse(self.call({"op": "types_sandbox_policy", "policy": bad_sp})["ok"])

        # DeviceProfile parity against config/app.properties and config/app-arm64.properties
        x86_text = (REPO_ROOT / "config/app.properties").read_text(encoding="utf-8")
        arm64_text = (REPO_ROOT / "config/app-arm64.properties").read_text(encoding="utf-8")
        from unittest.mock import patch

        with patch("shiraz.runtime.native_abi", return_value="x86_64"):
            py_prof = runtime.validate_device_profile(REPO_ROOT / "config/app.properties")
        rs_prof = self.call({"op": "types_device_profile", "text": x86_text, "expected_abi": "x86_64"})
        self.assertTrue(rs_prof["ok"])
        self.assertEqual(rs_prof["values"], py_prof)

        # Bare \r line endings matching Python .splitlines()
        rs_prof_cr = self.call(
            {"op": "types_device_profile", "text": x86_text.replace("\n", "\r"), "expected_abi": "x86_64"}
        )
        self.assertTrue(rs_prof_cr["ok"])
        self.assertEqual(rs_prof_cr["values"], py_prof)

        with patch("shiraz.runtime.native_abi", return_value="arm64-v8a"):
            py_arm = runtime.validate_device_profile(REPO_ROOT / "config/app-arm64.properties")
        rs_arm = self.call({"op": "types_device_profile", "text": arm64_text, "expected_abi": "arm64-v8a"})
        self.assertTrue(rs_arm["ok"])
        self.assertEqual(rs_arm["values"], py_arm)
        self.assertFalse(self.call({"op": "types_device_profile", "text": arm64_text, "expected_abi": "x86_64"})["ok"])

    def test_1zhs_broker_wire_parity(self):
        # Single-key object: exact full-frame byte-for-byte parity
        single = {"ok": True}
        py_single = broker_wire.HEADER.pack(broker_wire.MAGIC, 11, 1) + b'{"ok":true}'
        rs_single = self.call({"op": "1zhs_encode", "value": single, "fd_count": 1, "max_bytes": broker_wire.MAX_FRAME})
        self.assertTrue(rs_single["ok"])
        self.assertEqual(bytes.fromhex(rs_single["hex"]), py_single)

        # Multi-key object: exact 12B LE header + compact JSON payload parity
        payload_obj = {"op": "launch", "uid": 10001, "ok": True}
        py_body = json.dumps(payload_obj, separators=(",", ":"), sort_keys=True, allow_nan=False).encode("utf-8")
        py_frame = broker_wire.HEADER.pack(broker_wire.MAGIC, len(py_body), 1) + py_body
        rs_enc = self.call({"op": "1zhs_encode", "value": payload_obj, "fd_count": 1, "max_bytes": broker_wire.MAX_FRAME})
        self.assertTrue(rs_enc["ok"])
        rs_bytes = bytes.fromhex(rs_enc["hex"])
        self.assertEqual(rs_bytes[:12], py_frame[:12])
        self.assertEqual(rs_bytes, py_frame)
        self.assertEqual(json.loads(rs_bytes[12:]), payload_obj)

        rs_dec = self.call({"op": "1zhs_decode", "hex": py_frame.hex(), "max_bytes": broker_wire.MAX_FRAME, "max_descriptors": 1})
        self.assertTrue(rs_dec["ok"])
        self.assertEqual(rs_dec["value"], payload_obj)
        self.assertEqual(rs_dec["fd_count"], 1)

        # Duplicate JSON key & bad header/UTF-8 rejection
        for body, magic, sz, cnt in [
            (b'{"ok":true,"ok":false}', broker_wire.MAGIC, 22, 1),
            (b"\xff", broker_wire.MAGIC, 1, 1),
            (b"{}", 0, 2, 0),
            (b"{}", broker_wire.MAGIC, 2, 2),
        ]:
            frame = broker_wire.HEADER.pack(magic, sz, cnt) + body
            self.assertFalse(
                self.call({"op": "1zhs_decode", "hex": frame.hex(), "max_bytes": 65536, "max_descriptors": 1})["ok"]
            )

    def test_warm_pool_byte_for_byte_parity(self):
        args = dict(
            data_dir="/home/user/.local/share/shiraz/apps/com.example",
            app_lib_dir="/home/user/lib/arm64",
            cp_apk="/home/user/base.apk",
            env_pairs=[("LANG", "C.UTF-8"), ("EMPTY", ""), ("UNICODE", "سلام")],
            prop_pairs=[("ro.product.model", "Shiraz"), ("shiraz.uid", "10000")],
            activity_args=["com.example.MainActivity", "--flag"],
        )
        py_bytes = warm_pool.encode_handoff_payload(**args)
        rs_enc = self.call({"op": "warm_pool_encode", **args})
        self.assertTrue(rs_enc["ok"])
        self.assertEqual(bytes.fromhex(rs_enc["hex"]), py_bytes)

        rs_dec = self.call({"op": "warm_pool_decode", "hex": py_bytes.hex()})
        self.assertTrue(rs_dec["ok"])
        self.assertEqual(rs_dec["data_dir"], args["data_dir"])
        self.assertEqual([tuple(p) for p in rs_dec["env_pairs"]], args["env_pairs"])
        self.assertEqual([tuple(p) for p in rs_dec["prop_pairs"]], args["prop_pairs"])
        self.assertEqual(rs_dec["activity_args"], args["activity_args"])

        # Reject trailing byte and >256 env pairs
        self.assertFalse(self.call({"op": "warm_pool_decode", "hex": (py_bytes + b"\x00").hex()})["ok"])
        self.assertFalse(
            self.call(
                {
                    "op": "warm_pool_encode",
                    "data_dir": "a",
                    "app_lib_dir": "b",
                    "cp_apk": "c",
                    "env_pairs": [(f"K{i}", "V") for i in range(257)],
                    "prop_pairs": [],
                    "activity_args": [],
                }
            )["ok"]
        )

    def test_daemon_ipc_and_host_control_and_process_ctl_parity(self):
        status = {
            "available": True,
            "state": "ready",
            "pid": 4242,
            "warm_ram_mb": 128,
            "warm_files": 25,
            "warm_pool_ready": True,
            "aot_boot_ready": True,
            "aot_framework_ready": False,
            "prewarm_memory": True,
            "aot_enabled": True,
            "sandbox": True,
            "last_launch_ms": 18,
            "error": "",
            "running_packages": ["com.example.app"],
            "installed_apps": [
                {
                    "package": "com.example.app",
                    "label": "Example",
                    "desktop_id": "shiraz-com.example.app.desktop",
                    "version": "1.0",
                    "apk_sha256": "a" * 64,
                    "aot_compiled": True,
                    "running": True,
                }
            ],
        }
        py_status_text = json.dumps(status, indent=2, sort_keys=True) + "\n"
        rs_status = self.call({"op": "daemon_status_encode", "status": status})
        self.assertTrue(rs_status["ok"])
        self.assertEqual(rs_status["text"], py_status_text)
        rs_status_dec = self.call({"op": "daemon_status_decode", "text": py_status_text})
        self.assertTrue(rs_status_dec["ok"])
        self.assertEqual(rs_status_dec["status"], status)

        for cmd_line in (
            '{"cmd":"status"}',
            '{"cmd":"configure","width":50,"height":9000,"sandbox":true}',
            '{"cmd":"launch","package":"com.example.app"}',
            '{"cmd":"stop","package":"com.example.app"}',
            '{"cmd":"stop-all"}',
            '{"cmd":"stop_all"}',
            '{"cmd":"install","apk":"/tmp/app.apk"}',
            '{"cmd":"install","apk":"/tmp/app.apk","compile_aot":null}',
            '{"cmd":"uninstall","package":"com.example.app"}',
            '{"cmd":"refresh"}',
            '{"cmd":"shutdown"}',
        ):
            self.assertTrue(self.call({"op": "daemon_request_roundtrip", "line": cmd_line})["ok"])
        self.assertEqual(
            self.call({"op": "daemon_request_roundtrip", "line": '{"cmd":"install","apk":"/tmp/app.apk","compile_aot":null}'})["value"],
            {"cmd": "install", "apk": "/tmp/app.apk", "compile_aot": False},
        )
        # daemon_ipc negative cases: empty, duplicate key, >64 KiB
        for bad_daemon_line in ("", "   ", '{"cmd":"status","cmd":"shutdown"}', '{"cmd":"status","pad":"' + "x" * 65536 + '"}'):
            self.assertFalse(self.call({"op": "daemon_request_roundtrip", "line": bad_daemon_line})["ok"])

        for rep_req in (
            {"op": "daemon_reply_roundtrip", "kind": "error", "error": "boom"},
            {"op": "daemon_reply_roundtrip", "kind": "shutdown"},
            {"op": "daemon_reply_roundtrip", "kind": "stop_all"},
            {
                "op": "daemon_reply_roundtrip",
                "kind": "install",
                "installed": {
                    "package": "com.example.app",
                    "label": "App",
                    "version": "1",
                    "apk_sha256": "a" * 64,
                    "uid": 10000,
                    "desktop_id": "shiraz-com.example.app.desktop",
                    "desktop_file": "/tmp/a.desktop",
                    "icon_file": "/tmp/a.png",
                    "aot_compiled": True,
                    "aot_error": None,
                },
            },
            {
                "op": "daemon_reply_roundtrip",
                "kind": "uninstall",
                "uninstalled": {"package": "com.example.app", "retired": True, "removed": ["/tmp/a.desktop"]},
            },
        ):
            self.assertTrue(self.call(rep_req)["ok"])

        # host_control
        sha = "a" * 64
        lid = "b" * 32
        ok_line = json.dumps({"op": "start", "package": "test.app", "sha256": sha, "requester": {"package": "caller.app", "launch_id": lid}}).encode() + b"\n"
        self.assertTrue(self.call({"op": "host_control_decode", "line_hex": ok_line.hex()})["ok"])
        ds_line = json.dumps({"op": "start", "package": "test.app", "sha256": sha, "settings": {"snapshot": "//foo"}}).encode() + b"\n"
        self.assertTrue(self.call({"op": "host_control_decode", "line_hex": ds_line.hex()})["ok"])
        self.assertTrue(self.call({"op": "host_control_reply", "kind": "identity"})["ok"])
        hc_err = self.call({"op": "host_control_reply", "kind": "error", "error": "x" * 600})
        self.assertTrue(hc_err["ok"])
        self.assertEqual(len(json.loads(hc_err["line"])["error"]), 512)
        for bad_req in (
            b"[]\n",
            b'{"op":"start"}\n',
            b'{"op":"status","op":"shutdown"}\n',
            b'{"op":"status","extra":1}\n',
            b"\xff\n",
            json.dumps({"op": "retire", "package": "test.app", "sha256": sha, "uid": True}).encode() + b"\n",
        ):
            r = self.call({"op": "host_control_decode", "line_hex": bad_req.hex()})
            self.assertFalse(r["ok"])
            self.assertEqual(r["error_kind"], "request")
        for bad_frame in (b'{"op":"status"}', b"x" * 4097 + b"\n"):
            r = self.call({"op": "host_control_decode", "line_hex": bad_frame.hex()})
            self.assertFalse(r["ok"])
            self.assertEqual(r["error_kind"], "frame")

        # ProcessControl
        py_pid = struct.pack("!I", 12345)
        rs_pid = self.call({"op": "process_ctl_encode_pid", "pid": 12345})
        self.assertEqual(bytes.fromhex(rs_pid["hex"]), py_pid)
        rs_chunks = self.call({"op": "process_ctl_decode_chunks", "chunks_hex": [py_pid[:2].hex(), py_pid[2:].hex()]})
        self.assertEqual(rs_chunks["pid"], 12345)
        self.assertFalse(self.call({"op": "process_ctl_encode_pid", "pid": 0})["ok"])
        self.assertFalse(self.call({"op": "process_ctl_encode_pid", "pid": 0x80000000})["ok"])

    def test_pending_intent_sync_dispatch_job_work_job_definition_parity(self):
        # Canonical base64
        for raw in (b"x", b"hi", b"hello world!"):
            b64 = base64.b64encode(raw).decode("ascii")
            self.assertEqual(self.call({"op": "pending_intent_b64_encode", "hex": raw.hex()})["b64"], b64)
            self.assertEqual(
                bytes.fromhex(self.call({"op": "pending_intent_b64_decode", "b64": b64, "limit": 8192})["hex"]),
                pi_blob(b64, 8192),
            )
        for bad_b64 in ("", "aGl=", "aGk= ", "aG-=", "===="):
            with self.assertRaises(ValueError):
                pi_blob(bad_b64, 8192)
            self.assertFalse(self.call({"op": "pending_intent_b64_decode", "b64": bad_b64, "limit": 8192})["ok"])

        live = LIVE_PREFIX + ("1" * 64 + ":" + "2" * 64).encode("ascii")
        self.assertEqual(
            tuple(self.call({"op": "pending_intent_live_ref", "payload_hex": live.hex()})["ref"]),
            live_reference(live),
        )
        self.assertEqual(
            self.call({"op": "pending_intent_status_decode", "json": '{"ok":true}', "delivery": True})["code"],
            0,
        )
        self.assertEqual(
            self.call({"op": "pending_intent_status_decode", "json": '{"ok":false,"canceled":false,"uncertain":true}', "delivery": True})["code"],
            3,
        )
        self.assertTrue(
            self.call({"op": "pending_intent_reply_decode", "json": '{"ok":true,"pending_intent":null}'})["ok"]
        )
        self.assertFalse(
            self.call({"op": "pending_intent_reply_decode", "json": '{"ok":true,"ok":false,"pending_intent":null}'})["ok"]
        )
        pi_req = json.dumps(
            {
                "op": "pending_intent_obtain",
                "kind": 0,
                "request_code": 7,
                "identity": base64.b64encode(b"id").decode("ascii"),
                "payload": base64.b64encode(live).decode("ascii"),
                "flags": 0x0400_0000,
            }
        )
        self.assertTrue(self.call({"op": "pending_intent_request_decode", "json": pi_req})["ok"])
        self.assertFalse(
            self.call({"op": "pending_intent_request_decode", "json": '{"op":"pending_intent_inspect","token":"bad"}'})["ok"]
        )

        # sync_dispatch_wire byte-for-byte across all 8 tags
        claim = {
            "request_id": "a" * 64,
            "adapter": {
                "package": "com.example",
                "component": "com.example.SyncService",
                "authority": "com.example.provider",
            },
            "account": {"name": "alice@example.com", "type": "com.example"},
            "extras": {
                "z_str": {"type": "string", "value": ""},
                "a_null": {"type": "null", "value": None},
                "b_bool": {"type": "boolean", "value": True},
                "c_int": {"type": "int", "value": -42},
                "d_long": {"type": "long", "value": 2**40},
                "e_float": {"type": "float", "value": 1.5},
                "f_double": {"type": "double", "value": -2.25},
                "g_acct": {"type": "account", "value": {"name": "bob", "type": "com.other"}},
            },
        }
        py_sync = sync_dispatch_wire.encode(claim)
        rs_sync = self.call({"op": "sync_dispatch_encode", "claim": claim})
        self.assertTrue(rs_sync["ok"])
        self.assertEqual(bytes.fromhex(rs_sync["hex"]), py_sync)
        rs_sync_dec = self.call({"op": "sync_dispatch_decode", "hex": py_sync.hex()})
        self.assertTrue(rs_sync_dec["ok"])
        self.assertEqual(rs_sync_dec["claim"]["request_id"], claim["request_id"])

        # Challenger #1: SyncExtra::Float(f32::MAX) roundtrip, NaN rejection, Python f32::MAX JSON parity
        f32_max_res = self.call({"op": "sync_extra_f32_edge", "mode": "f32_max_roundtrip"})
        self.assertTrue(f32_max_res["ok"])
        self.assertTrue(f32_max_res["roundtrip_eq"])
        nan_ser = self.call({"op": "sync_extra_f32_edge", "mode": "f32_nan_serialize"})
        self.assertFalse(nan_ser["ok"])
        max_claim = json.loads(json.dumps(claim))
        max_claim["extras"] = {"f": {"type": "float", "value": 3.4028234663852886e38}}
        py_max_sync = sync_dispatch_wire.encode(max_claim)
        rs_max_sync = self.call({"op": "sync_dispatch_encode", "claim": max_claim})
        self.assertTrue(rs_max_sync["ok"], rs_max_sync)
        self.assertEqual(bytes.fromhex(rs_max_sync["hex"]), py_max_sync)
        self.assertFalse(
            self.call({"op": "sync_extra_f32_edge", "mode": "decode_json", "json": '{"type":"float","value":1e39}'})["ok"]
        )
        self.assertFalse(
            self.call({"op": "sync_extra_f32_edge", "mode": "decode_json", "json": '{"type":"int","value":1,"extra":1}'})["ok"]
        )

        # Challenger #2: MAX_SYNC_REQUEST_JSON_BYTES (32_768) cap + sync_dispatch negative cases
        over_claim = json.loads(json.dumps(claim))
        over_claim["extras"] = {
            "k1": {"type": "string", "value": "a" * 16384},
            "k2": {"type": "string", "value": "b" * 16384},
        }
        with self.assertRaises(ValueError):
            sync_dispatch_wire.encode(over_claim)
        self.assertFalse(self.call({"op": "sync_dispatch_encode", "claim": over_claim})["ok"])

        # Challenger Iter 2 #2: SyncDispatchClaim 32_768 limit separator & ensure_ascii=True parity vs sync_requests.validate
        def _to_sync_request(c: dict) -> dict:
            return {"account": c["account"], "authority": c["adapter"]["authority"], "extras": c["extras"]}

        base_req_len = len(json.dumps(_to_sync_request({**claim, "extras": {"k1": {"type": "string", "value": ""}, "k2": {"type": "string", "value": ""}}}), allow_nan=False).encode())
        rem = 32768 - base_req_len
        n1 = rem // 2
        n2 = rem - n1
        sep_ok_claim = json.loads(json.dumps(claim))
        sep_ok_claim["extras"] = {"k1": {"type": "string", "value": "a" * n1}, "k2": {"type": "string", "value": "b" * n2}}
        self.assertEqual(len(json.dumps(_to_sync_request(sep_ok_claim), allow_nan=False).encode()), 32768)
        sync_requests.validate(_to_sync_request(sep_ok_claim))
        self.assertTrue(self.call({"op": "sync_dispatch_encode", "claim": sep_ok_claim})["ok"])

        sep_over_claim = json.loads(json.dumps(sep_ok_claim))
        sep_over_claim["extras"]["k2"]["value"] = "b" * (n2 + 1)
        self.assertEqual(len(json.dumps(_to_sync_request(sep_over_claim), allow_nan=False).encode()), 32769)
        self.assertLessEqual(len(json.dumps(_to_sync_request(sep_over_claim), separators=(",", ":"), allow_nan=False).encode()), 32768)
        with self.assertRaises(ValueError):
            sync_requests.validate(_to_sync_request(sep_over_claim))
        self.assertFalse(self.call({"op": "sync_dispatch_encode", "claim": sep_over_claim})["ok"])

        euro_ok_claim = json.loads(json.dumps(claim))
        euro_ok_claim["extras"] = {"s": {"type": "string", "value": "€" * 5400}}
        sync_requests.validate(_to_sync_request(euro_ok_claim))
        self.assertTrue(self.call({"op": "sync_dispatch_encode", "claim": euro_ok_claim})["ok"])

        for bad_str in ("€" * 6000, "😀" * 3000, "\x7f" * 5500):
            non_ascii_over = json.loads(json.dumps(claim))
            non_ascii_over["extras"] = {"s": {"type": "string", "value": bad_str}}
            with self.assertRaises(ValueError):
                sync_requests.validate(_to_sync_request(non_ascii_over))
            self.assertFalse(self.call({"op": "sync_dispatch_encode", "claim": non_ascii_over})["ok"])

        too_many_extras = json.loads(json.dumps(claim))
        too_many_extras["extras"] = {f"k{i}": {"type": "int", "value": i} for i in range(129)}
        with self.assertRaises(ValueError):
            sync_dispatch_wire.encode(too_many_extras)
        self.assertFalse(self.call({"op": "sync_dispatch_encode", "claim": too_many_extras})["ok"])
        self.assertFalse(self.call({"op": "sync_dispatch_decode", "hex": (py_sync + b"\x00").hex()})["ok"])
        # NaN in SyncDispatch binary frame rejected
        nan_frame = bytearray(sync_dispatch_wire.encode({**claim, "extras": {"x": {"type": "double", "value": 1.0}}}))
        nan_frame[-8:] = struct.pack("!d", float("nan"))
        self.assertFalse(self.call({"op": "sync_dispatch_decode", "hex": bytes(nan_frame).hex()})["ok"])

        # Job work (requests + replies)
        self.assertTrue(self.call({"op": "job_work_request_decode", "json": '{"op":"work_dequeue"}'})["ok"])
        self.assertTrue(self.call({"op": "job_work_request_decode", "json": '{"op":"work_complete","id":42}'})["ok"])
        self.assertFalse(self.call({"op": "job_work_request_decode", "json": '{"op":"work_complete","id":0}'})["ok"])
        self.assertTrue(
            self.call(
                {
                    "op": "job_work_reply_roundtrip",
                    "kind": "dequeue",
                    "drained": False,
                    "item": {"id": 1, "deliveries": 2, "payload_hex": b"hello".hex()},
                }
            )["ok"]
        )
        self.assertTrue(
            self.call({"op": "job_work_reply_roundtrip", "kind": "complete", "completed": True, "drained": True})["ok"]
        )

        # Job definition fixture byte-for-byte parity
        fixture_text = (PY_TESTS_DIR / "fixtures/job-definition-v1.json").read_text(encoding="utf-8").rstrip("\n")
        py_job = json.dumps(
            job_definition.validate(json.loads(fixture_text)),
            sort_keys=True,
            separators=(",", ":"),
            ensure_ascii=False,
            allow_nan=False,
        )
        rs_job = self.call({"op": "job_definition_validate", "json": fixture_text})
        self.assertTrue(rs_job["ok"])
        self.assertEqual(rs_job["canonical_json"], py_job)

        # Periodic timing & v2 storage constraint
        v2_ok = json.loads(fixture_text)
        v2_ok["version"] = 2
        v2_ok["requires_storage_not_low"] = True
        v2_ok["interval_ms"] = 900000
        v2_ok["flex_ms"] = 300000
        v2_ok["minimum_latency_ms"] = 0
        v2_ok["deadline_ms"] = None
        v2_str = json.dumps(v2_ok, ensure_ascii=False)
        py_v2 = json.dumps(job_definition.validate(v2_ok), sort_keys=True, separators=(",", ":"), ensure_ascii=False)
        rs_v2 = self.call({"op": "job_definition_validate", "json": v2_str})
        self.assertTrue(rs_v2["ok"])
        self.assertEqual(rs_v2["canonical_json"], py_v2)

        v2_bad_flex = dict(v2_ok, flex_ms=299999)
        with self.assertRaises(ValueError):
            job_definition.validate(v2_bad_flex)
        self.assertFalse(self.call({"op": "job_definition_validate", "json": json.dumps(v2_bad_flex)})["ok"])

        # Challenger #3: JobDefinition canonical JSON byte parity for double / double[]
        double_job = json.loads(fixture_text)
        double_job["extras"] = {
            "d_int": {"type": "double", "value": 1},
            "d_arr": {"type": "double[]", "value": [1, 2.5, 0.0, -0.0, 1e-4, 1e-5, 1e-6, 1e15, 1e16, 1e20, -1.23e-5]},
            "d_neg_zero": {"type": "double", "value": -0.0},
            "d_1e_5": {"type": "double", "value": 1e-5},
            "d_1e_6": {"type": "double", "value": 1e-6},
            "d_1e16": {"type": "double", "value": 1e16},
        }
        double_job_str = json.dumps(double_job, ensure_ascii=False)
        py_double_job = json.dumps(
            job_definition.validate(double_job),
            sort_keys=True,
            separators=(",", ":"),
            ensure_ascii=False,
            allow_nan=False,
        )
        rs_double_job = self.call({"op": "job_definition_validate", "json": double_job_str})
        self.assertTrue(rs_double_job["ok"], rs_double_job)
        self.assertEqual(rs_double_job["canonical_json"], py_double_job)

        # Challenger Iter 2 #1: 1,000-random finite IEEE-754 f64 differential sweep (JobDefinition + SyncExtra::Double)
        rng = random.Random(20261127)
        edge_doubles = [
            0.0,
            -0.0,
            5e-324,
            2.2250738585072014e-308,
            1.7976931348623157e308,
            9.999999999999999e-05,
            1.0000000000000003e-05,
            999999999999999.9,
            9.999999999999997e-308,
            -3.141592653589793e-308,
        ]
        random_doubles = []
        while len(random_doubles) < 1000:
            bits = rng.getrandbits(64)
            (val,) = struct.unpack("<d", struct.pack("<Q", bits))
            if math.isfinite(val):
                random_doubles.append(val)

        sweep_job = json.loads(fixture_text)
        for idx, val in enumerate(edge_doubles + random_doubles):
            sweep_job["extras"] = {"d": {"type": "double", "value": val}}
            sweep_str = json.dumps(sweep_job, ensure_ascii=False, allow_nan=False)
            py_canon = json.dumps(
                job_definition.validate(sweep_job),
                sort_keys=True,
                separators=(",", ":"),
                ensure_ascii=False,
                allow_nan=False,
            )
            rs_canon = self.call({"op": "job_definition_validate", "json": sweep_str})
            self.assertTrue(rs_canon["ok"], f"idx={idx} val={val!r} failed: {rs_canon}")
            self.assertEqual(
                rs_canon["canonical_json"],
                py_canon,
                f"JobDefinition ULP drift at idx={idx} val={val!r}",
            )

            extra_str = json.dumps({"type": "double", "value": val}, allow_nan=False)
            rs_extra = self.call({"op": "sync_extra_double_roundtrip", "json": extra_str})
            self.assertTrue(rs_extra["ok"], f"SyncExtra idx={idx} val={val!r} failed: {rs_extra}")
            self.assertTrue(rs_extra["roundtrip_eq"], f"SyncExtra roundtrip_eq false at idx={idx} val={val!r}")
            back_val = json.loads(rs_extra["serialized"])["value"]
            self.assertEqual(
                struct.pack("<d", back_val),
                struct.pack("<d", val),
                f"SyncExtra::Double bit mismatch at idx={idx} val={val!r} serialized={rs_extra['serialized']}",
            )

        # JobLaunch validate (previously uncalled wire_parity op)
        launch_obj = {"version": 1, "definition": v2_ok, "deadline_expired": False}
        self.assertTrue(
            self.call({"op": "job_launch_validate", "json": json.dumps(launch_obj, ensure_ascii=False)})["ok"]
        )
        bad_launch = {"version": 1, "definition": v2_ok, "deadline_expired": True}
        self.assertFalse(
            self.call({"op": "job_launch_validate", "json": json.dumps(bad_launch, ensure_ascii=False)})["ok"]
        )

        # PersistableBundle exhaustion negative parity (depth > 8, >4096 elements, UTF-8 string_bytes > 32768)
        deep = {}
        cur = deep
        for _ in range(9):
            nxt = {}
            cur["n"] = {"type": "bundle", "value": nxt}
            cur = nxt
        deep_job = dict(json.loads(fixture_text), extras=deep)
        with self.assertRaises(ValueError):
            job_definition.validate(deep_job)
        self.assertFalse(self.call({"op": "job_definition_validate", "json": json.dumps(deep_job)})["ok"])

        budget_job = json.loads(fixture_text)
        budget_job["extras"] = {f"k{i}": {"type": "int[]", "value": [1] * 1024} for i in range(4)}
        budget_job["extras"]["extra"] = {"type": "int", "value": 1}
        with self.assertRaises(ValueError):
            job_definition.validate(budget_job)
        self.assertFalse(self.call({"op": "job_definition_validate", "json": json.dumps(budget_job)})["ok"])

        utf8_job = json.loads(fixture_text)
        utf8_job["extras"] = {"s": {"type": "string", "value": "€" * 11000}}
        with self.assertRaises(ValueError):
            job_definition.validate(utf8_job)
        self.assertFalse(self.call({"op": "job_definition_validate", "json": json.dumps(utf8_job, ensure_ascii=False)})["ok"])

    def test_properties_spr_shzmap_shzf_byte_for_byte_parity(self):
        # properties_text
        prop_values = {
            "b key": "val=1:2#3!4\\",
            "a\n\r\t\f": "line\n\x01\x1fسلام",
            "omitted": None,
        }
        py_props = runtime.properties_text(prop_values)
        rs_props = self.call({"op": "properties_text", "entries": list(prop_values.items())})
        self.assertTrue(rs_props["ok"])
        self.assertEqual(rs_props["text"], py_props)

        # .spr
        for name in ("", "prefs", "a" * 35):
            rs_fn = self.call({"op": "spr_filename", "name": name})
            self.assertEqual(rs_fn["filename"], _ref_spr_filename(name))
        self.assertFalse(self.call({"op": "spr_filename", "name": "x" * 513})["ok"])

        spr_entries = {
            "a_str": {"type": "string", "value": "hello😀"},
            "b_int": {"type": "int", "value": -12345},
            "c_long": {"type": "long", "value": 9876543210123},
            "d_float": {"type": "float_bits", "value": 0x40490FDB},
            "e_bool": {"type": "boolean", "value": True},
            "f_set": {"type": "string_set", "value": ["alpha", None]},
        }
        py_spr = _ref_spr_encode(spr_entries)
        rs_spr = self.call({"op": "spr_encode", "entries": spr_entries})
        self.assertTrue(rs_spr["ok"])
        self.assertEqual(bytes.fromhex(rs_spr["hex"]), py_spr)
        rs_spr_dec = self.call({"op": "spr_decode", "hex": py_spr.hex()})
        self.assertTrue(rs_spr_dec["ok"])
        self.assertEqual(rs_spr_dec["entries"], spr_entries)
        self.assertFalse(self.call({"op": "spr_decode", "hex": (py_spr + b"\x00").hex()})["ok"])

        # SHZMAP2
        uuid = bytes(range(1, 17))
        mappings = [(0x180000000, 0x40000, 0, 16777220, 998877)]
        paths = [b"/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld/dyld_shared_cache_arm64e"]
        py_map = darwin_cat.named_catalog(uuid, mappings, paths)
        rs_map = self.call(
            {
                "op": "shzmap_encode",
                "uuid_hex": uuid.hex(),
                "mappings": [
                    {
                        "vm_start": m[0],
                        "size": m[1],
                        "file_offset": m[2],
                        "st_dev": m[3],
                        "st_ino": m[4],
                        "path_hex": p.hex(),
                    }
                    for m, p in zip(mappings, paths)
                ],
            }
        )
        self.assertTrue(rs_map["ok"])
        self.assertEqual(bytes.fromhex(rs_map["hex"]), py_map)
        self.assertTrue(self.call({"op": "shzmap_decode", "hex": py_map.hex()})["ok"])
        # shzmap negative cases: zero UUID, st_ino == 0, relative path
        self.assertFalse(
            self.call(
                {
                    "op": "shzmap_encode",
                    "uuid_hex": "00" * 16,
                    "mappings": [{"vm_start": 0x1000, "size": 0x1000, "file_offset": 0, "st_dev": 1, "st_ino": 1, "path_hex": b"/a".hex()}],
                }
            )["ok"]
        )
        self.assertFalse(
            self.call(
                {
                    "op": "shzmap_encode",
                    "uuid_hex": uuid.hex(),
                    "mappings": [{"vm_start": 0x1000, "size": 0x1000, "file_offset": 0, "st_dev": 1, "st_ino": 0, "path_hex": b"/a".hex()}],
                }
            )["ok"]
        )
        self.assertFalse(
            self.call(
                {
                    "op": "shzmap_encode",
                    "uuid_hex": uuid.hex(),
                    "mappings": [{"vm_start": 0x1000, "size": 0x1000, "file_offset": 0, "st_dev": 1, "st_ino": 1, "path_hex": b"rel/a".hex()}],
                }
            )["ok"]
        )

        # SHZF
        hdr = {"version": 1, "revision": 7, "width": 360, "height": 640, "stride": 360 * 4, "flags": 1, "pid": 4321}
        py_shzf = bytearray(4096)
        struct.pack_into("<IIQIIIII", py_shzf, 0, 0x465A4853, 1, 7, 360, 640, 360 * 4, 1, 4321)
        rs_shzf = self.call({"op": "shzf_encode", "header": hdr})
        self.assertTrue(rs_shzf["ok"])
        self.assertEqual(bytes.fromhex(rs_shzf["hex"]), bytes(py_shzf))
        self.assertEqual(self.call({"op": "shzf_decode", "hex": py_shzf.hex()})["header"], hdr)
        py_shzf[4000] = 9
        self.assertFalse(self.call({"op": "shzf_decode", "hex": py_shzf.hex()})["ok"])


if __name__ == "__main__":
    unittest.main()
