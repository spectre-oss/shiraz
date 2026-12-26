#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Differential parity tests for Rust `shiraz-art` and `shiraz-session` against Python."""

from __future__ import annotations

import hashlib
import io
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch
import zipfile

TESTS_DIR = Path(__file__).resolve().parent
RUST_ROOT = TESTS_DIR.parent.parent
REPO_ROOT = RUST_ROOT.parent
SRC_DIR = REPO_ROOT / "src"
PY_TESTS_DIR = REPO_ROOT / "tests"

for entry in (str(SRC_DIR), str(PY_TESTS_DIR), str(RUST_ROOT)):
    if entry not in sys.path:
        sys.path.insert(0, entry)

from shiraz import foreground_admission as py_admission  # noqa: E402
from shiraz import host_control as py_host_control  # noqa: E402
from shiraz import host_session as py_host_session  # noqa: E402
from shiraz import native_payload as py_native  # noqa: E402
from shiraz import runtime as py_runtime  # noqa: E402
from shiraz import sandbox as py_sandbox  # noqa: E402
from shiraz import warm_pool as py_warm_pool  # noqa: E402
from shiraz.apk import FormatError  # noqa: E402
from shiraz.host_layout import host_out_dir  # noqa: E402
from shiraz.manifest import ANDROID  # noqa: E402
from shiraz.package_registry import PackageRegistry  # noqa: E402


def _minimal_dex() -> bytes:
    dex = bytearray(112)
    dex[0:8] = b"dex\n035\0"
    dex[32:36] = (112).to_bytes(4, "little")
    dex[36:40] = (112).to_bytes(4, "little")
    dex[40:44] = (0x12345678).to_bytes(4, "little")
    return bytes(dex)


def _minimal_elf64(machine: int) -> bytes:
    elf = bytearray(128)
    elf[0:6] = b"\x7fELF\x02\x01"
    elf[6] = 1
    struct.pack_into("<HHI", elf, 16, 3, machine, 1)
    struct.pack_into("<HHH", elf, 52, 64, 56, 64)
    return bytes(elf)


def _build_apk(
    path: Path,
    package: str = "org.parity.app",
    extra: dict[str, bytes] | None = None,
    extra_activities: str = "",
) -> Path:
    xml = (
        f'<manifest xmlns:android="{ANDROID}" package="{package}" '
        'android:versionCode="1" android:versionName="1.0">'
        '<uses-sdk android:minSdkVersion="24" android:targetSdkVersion="27" />'
        '<application android:label="ParityApp">'
        '<activity android:name=".Main" android:exported="true">'
        '<intent-filter>'
        '<action android:name="android.intent.action.MAIN" />'
        '<category android:name="android.intent.category.LAUNCHER" />'
        '</intent-filter></activity>'
        f'{extra_activities}</application></manifest>'
    )
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_STORED) as zf:
        zf.writestr("AndroidManifest.xml", xml.encode("utf-8"))
        zf.writestr("classes.dex", _minimal_dex())
        if extra:
            for k, v in extra.items():
                zf.writestr(k, v)
    return path


def _sdk32_environment(legacy: dict[str, str]) -> dict[str, str]:
    """Rust defaults to Android 12. The reference reports Android 8.1."""
    release = legacy["SHIRAZ_ANDROID_RELEASE"]
    fingerprint = legacy["SHIRAZ_ANDROID_FINGERPRINT"]
    return {
        **legacy,
        "SHIRAZ_USE_SDK": "32",
        "SHIRAZ_ANDROID_RELEASE": "12",
        "SHIRAZ_ANDROID_FINGERPRINT": fingerprint.replace(f":{release}/", ":12/", 1),
    }


def _launch_environment(legacy: dict[str, str], package: str) -> dict[str, str]:
    """The Rust launcher sets the package and matching Wayland identity before SDL starts."""
    return {
        **_sdk32_environment(legacy),
        "SHIRAZ_PACKAGE": package,
        "SHIRAZ_DESKTOP_ENTRY": f"{package}.Shiraz",
        "SDL_VIDEO_WAYLAND_WMCLASS": f"{package}.Shiraz",
    }


def _mock_loader(root: Path) -> dict[str, str]:
    """Keep NixOS host discovery out of both sides of command comparisons."""
    loader = root / "ld-linux.so"
    loader.write_bytes(b"elf")
    return {
        "SHIRAZ_RUNTIME_LOADER": str(loader),
        "SHIRAZ_PREPEND_LIBRARY_PATH": "/nix/store/core/lib",
    }


def _build_mock_art_tree(root: Path, system: str = "Linux") -> Path:
    (root / "VERSION").write_text("9.9.9\n", encoding="ascii")
    host = host_out_dir(root / "context/art_standalone", system=system)
    _, _, _, required, _ = py_runtime.runtime_inputs(system, root, host, "jit")
    for p in required:
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b"stub")
    (host / "bin").mkdir(parents=True, exist_ok=True)
    (host / "bin" / "dex2oat").write_bytes(b"stub")
    return host


class _RustExampleClient:
    def __init__(self, crate: str, example: str) -> None:
        self.crate = crate
        self.example = example
        self.proc: subprocess.Popen[str] | None = None

    def start(self) -> None:
        build = subprocess.run(
            [
                "cargo",
                "build",
                "--manifest-path",
                str(RUST_ROOT / "Cargo.toml"),
                "-p",
                self.crate,
                "--example",
                self.example,
                "--locked",
            ],
            cwd=str(RUST_ROOT),
            capture_output=True,
            text=True,
            check=False,
        )
        if build.returncode != 0:
            raise RuntimeError(f"Failed to build {self.example}:\n{build.stderr}")
        tdir = Path(os.environ.get("CARGO_TARGET_DIR", str(RUST_ROOT / "target")))
        exe = tdir / "debug" / "examples" / self.example
        self.proc = subprocess.Popen(
            [str(exe)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            cwd=str(RUST_ROOT),
        )
        assert self.call({"op": "ping"})["ok"]

    def call(self, payload: dict) -> dict:
        assert self.proc and self.proc.stdin and self.proc.stdout
        self.proc.stdin.write(json.dumps(payload, allow_nan=False) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            err = self.proc.stderr.read() if self.proc.stderr else ""
            raise RuntimeError(f"{self.example} exited prematurely: {err}")
        return json.loads(line)

    def stop(self) -> None:
        if self.proc is None:
            return
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
            self.proc.wait(timeout=5)
        except Exception:
            self.proc.kill()
            self.proc.wait(timeout=5)
        finally:
            for stream in (self.proc.stdout, self.proc.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except OSError:
                        pass
            self.proc = None


class ArtAndWarmPoolParityTests(unittest.TestCase):
    client: _RustExampleClient

    @classmethod
    def setUpClass(cls) -> None:
        cls.client = _RustExampleClient("shiraz-art", "art_parity")
        cls.client.start()

    @classmethod
    def tearDownClass(cls) -> None:
        cls.client.stop()

    def test_execution_options_and_runtime_inputs_parity(self) -> None:
        for mode in ("interpreter", "jit"):
            py_opts = py_runtime.art_execution_options(mode)
            rs_res = self.client.call({"op": "art_execution_options", "mode": mode})
            self.assertEqual(rs_res["options"], py_opts)
        bad = self.client.call({"op": "art_execution_options", "mode": "bad"})
        self.assertFalse(bad["ok"])

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            for sys_name in ("Linux", "Darwin"):
                host = _build_mock_art_tree(root, sys_name)
                py_vm, py_fw, py_res, py_req, py_opt = py_runtime.runtime_inputs(
                    sys_name, root, host, "jit"
                )
                rs_inp = self.client.call(
                    {
                        "op": "runtime_inputs",
                        "system": sys_name.lower(),
                        "root": str(root),
                        "host": str(host),
                        "execution_mode": "jit",
                    }
                )
                self.assertTrue(rs_inp["ok"])
                self.assertEqual(rs_inp["vm"], str(py_vm))
                self.assertEqual(rs_inp["framework"], str(py_fw))
                self.assertEqual(rs_inp["framework_resources"], str(py_res))
                self.assertEqual(rs_inp["required"], [str(p) for p in py_req])
                self.assertEqual(rs_inp["optional"], [str(p) for p in py_opt])

    def test_launch_command_linux_parity(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            host = _build_mock_art_tree(root, "Linux")
            work = root / "build/runs/work"
            data = root / "data/apps/sample.app"
            app_lib = work / "app_lib"
            meta = work / "application.properties"
            environ = {
                "PATH": "/usr/bin:/bin",
                "HOME": str(root / "home"),
                "XDG_CONFIG_HOME": str(root / "cfg"),
                "SHIRAZ_FAST_GC": "1",
                "SHIRAZ_ART_HEAP_MB": "256",
                "SHIRAZ_ART_INIT_HEAP_MB": "64",
                "SHIRAZ_CHECK_JNI": "0",
                "SHIRAZ_TRACE_AOT": "1",
                "SHIRAZ_JAVA_TRUST_STORE": "/etc/ssl/cacerts.jks",
                **_mock_loader(root),
                "SDL_VIDEODRIVER": "wayland",
                "SDL_RENDER_DRIVER": "opengles2",
                "SHIRAZ_FORM_FACTOR": "mobile",
                "SHIRAZ_DESKTOP_ENTRY": "sample.app.Shiraz",
                "SDL_VIDEO_WAYLAND_WMCLASS": "sample.app.Shiraz",
            }
            with (
                patch.object(py_runtime, "ROOT", root),
                patch.object(py_runtime, "ensure_nix_runtime_env"),
            ):
                py_cmd, py_env = py_runtime.launch_command(
                    "Linux",
                    root=root,
                    host=host,
                    environ=environ,
                    vm=host / "bin/dalvikvm64",
                    classpath=f"{root}/build/shiraz-framework.jar:{root}/app.apk",
                    framework_resources=root / "build/framework-res/framework-res.apk",
                    work=work,
                    data=data,
                    app_lib=app_lib,
                    metadata=meta,
                    package="sample.app",
                    app="android.app.Application",
                    activity="sample.app.Main",
                    width=480,
                    height=800,
                    frames=None,
                    snapshot=None,
                    log_level="INFO",
                    execution_options=["-Xusejit:true"],
                    device_profile=None,
                    profile_values={},
                    digitalis=None,
                    version="9.9.9",
                )
            rs_res = self.client.call(
                {
                    "op": "launch_command",
                    "system": "linux",
                    "root": str(root),
                    "host": str(host),
                    "environ": environ,
                    "vm": str(host / "bin/dalvikvm64"),
                    "classpath": f"{root}/build/shiraz-framework.jar:{root}/app.apk",
                    "framework_resources": str(root / "build/framework-res/framework-res.apk"),
                    "work": str(work),
                    "data": str(data),
                    "app_lib": str(app_lib),
                    "metadata": str(meta),
                    "package": "sample.app",
                    "app": "android.app.Application",
                    "activity": "sample.app.Main",
                    "width": 480,
                    "height": 800,
                    "log_level": "INFO",
                    "execution_options": ["-Xusejit:true"],
                    "version": "9.9.9",
                    "machine": os.uname().machine,
                }
            )
            self.assertTrue(rs_res["ok"], rs_res)
            self.assertEqual(rs_res["argv"], py_cmd)
            self.assertEqual(rs_res["env"], _launch_environment(py_env, "sample.app"))

    def test_device_profile_and_build_env_parity(self) -> None:
        tmpl = REPO_ROOT / "config/app.properties"
        with patch("shiraz.runtime.native_abi", return_value="x86_64"):
            py_vals = py_runtime.validate_device_profile(tmpl)
        rs_res = self.client.call(
            {
                "op": "validate_device_profile",
                "path": str(tmpl),
                "expected_abi": "x86_64",
            }
        )
        self.assertTrue(rs_res["ok"], rs_res)
        self.assertEqual(rs_res["values"], py_vals)

        rs_mismatch = self.client.call(
            {
                "op": "validate_device_profile",
                "path": str(tmpl),
                "expected_abi": "arm64-v8a",
            }
        )
        self.assertFalse(rs_mismatch["ok"])

        ver = (REPO_ROOT / "VERSION").read_text(encoding="ascii").strip()
        mach = os.uname().machine
        py_build_env = py_runtime.native_build_environment(py_vals)
        rs_build_env = self.client.call(
            {
                "op": "native_build_environment",
                "profile_values": py_vals,
                "version": ver,
                "machine": mach,
            }
        )
        self.assertEqual(rs_build_env["env"], _sdk32_environment(py_build_env))

    def test_package_session_cross_process_flock_and_timestamps_parity(self) -> None:
        d1 = "a" * 64
        d2 = "b" * 64
        with tempfile.TemporaryDirectory() as td:
            data = Path(td)
            with py_runtime.package_session(data, d1, "test.app") as py_ts:
                # Shared worker process on same generation succeeds across processes
                ok_worker = self.client.call(
                    {
                        "op": "package_session_probe",
                        "data": str(data),
                        "digest": d1,
                        "process": "test.app:worker",
                    }
                )
                self.assertTrue(ok_worker["ok"], ok_worker)
                self.assertEqual(ok_worker["firstInstallTime"], py_ts["firstInstallTime"])
                self.assertEqual(ok_worker["lastUpdateTime"], py_ts["lastUpdateTime"])

                # Same process rejected
                dup = self.client.call(
                    {
                        "op": "package_session_probe",
                        "data": str(data),
                        "digest": d1,
                        "process": "test.app",
                    }
                )
                self.assertFalse(dup["ok"])
                self.assertIn("already has a running", dup["error"])

                # Different generation rejected
                diff_gen = self.client.call(
                    {
                        "op": "package_session_probe",
                        "data": str(data),
                        "digest": d2,
                        "process": "test.app:other",
                    }
                )
                self.assertFalse(diff_gen["ok"])
                self.assertIn("Another APK generation", diff_gen["error"])

            # Malformed .package-install.json left untouched
            ts_file = data / ".package-install.json"
            ts_file.write_text('{"version": true}', encoding="utf-8")
            with self.assertRaises(FormatError):
                py_runtime.package_timestamps(data, d1)
            rs_bad = self.client.call({"op": "package_timestamps", "data": str(data), "digest": d1})
            self.assertFalse(rs_bad["ok"])
            self.assertEqual(ts_file.read_text(encoding="utf-8"), '{"version": true}')

    def test_extract_native_parity(self) -> None:
        elf = _minimal_elf64(62)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            apk = _build_apk(root / "n.apk", extra={"lib/x86_64/libdemo.so": elf})
            py_out = py_native.extract_native(apk, root / "py_libs", "x86_64")
            rs_res = self.client.call(
                {
                    "op": "extract_native",
                    "apk": str(apk),
                    "destination": str(root / "rs_libs"),
                    "architecture": "x86_64",
                }
            )
            self.assertTrue(rs_res["ok"], rs_res)
            self.assertEqual(rs_res["extracted"], py_out)

            # Symlink built via zipfile external_attr must be rejected by both
            sym_apk = root / "sym.apk"
            with zipfile.ZipFile(sym_apk, "w") as zf:
                info = zipfile.ZipInfo("lib/x86_64/libalias.so")
                info.external_attr = 0o120777 << 16
                zf.writestr(info, elf)
            with self.assertRaises(ValueError):
                py_native.extract_native(sym_apk, root / "py_sym", "x86_64")
            rs_sym = self.client.call(
                {
                    "op": "extract_native",
                    "apk": str(sym_apk),
                    "destination": str(root / "rs_sym"),
                    "architecture": "x86_64",
                }
            )
            self.assertFalse(rs_sym["ok"])

    def test_diagnostics_and_warm_pool_parity(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            log = root / "stderr.log"
            log.write_text(
                "preamble\nSHIRAZ_RUNTIME_FATAL\n"
                'Exception in thread "main" java.lang.NoSuchMethodError: '
                "No virtual method bar(I)V in class Landroid/view/View;\n"
                "\tat x(X.java:1)\n"
                "\tSuppressed: java.lang.RuntimeException: s\n"
                "\t\tat y(Y.java:2)\n",
                encoding="utf-8",
            )
            rs_diag = self.client.call({"op": "failure_diagnostics", "path": str(log)})
            self.assertTrue(rs_diag["ok"])
            self.assertEqual(rs_diag["tail"], py_runtime.failure_log_tail(log))
            self.assertEqual(
                rs_diag["missing_framework_class"],
                py_runtime.missing_framework_class(log),
            )
            self.assertEqual(
                rs_diag["missing_framework_method"],
                py_runtime.missing_framework_method(log),
            )

            host = _build_mock_art_tree(root, "Linux")
            jar = self.client.call({"op": "framework_fixture"})
            self.assertTrue(jar["ok"], jar)
            (root / "build/shiraz-framework.jar").write_bytes(bytes(jar["jar"]))
            (root / "build/libshiraz-warm-pool.so").write_bytes(b"so")
            self.assertEqual(
                self.client.call({"op": "warm_pool_available", "root": str(root)})["available"],
                py_warm_pool.warm_pool_available(root),
            )

            env_in = {"PATH": "/usr/bin", "HOME": str(root), **_mock_loader(root)}
            with patch.object(py_warm_pool, "ensure_nix_runtime_env"):
                py_cmd, py_env = py_warm_pool.build_standby_command(
                    root=root, host=host, environ=env_in, control_fd=9, system="Linux"
                )
            rs_sb = self.client.call(
                {
                    "op": "build_standby_command",
                    "root": str(root),
                    "host": str(host),
                    "environ": env_in,
                    "control_fd": 9,
                    "system": "linux",
                    "machine": os.uname().machine,
                }
            )
            self.assertTrue(rs_sb["ok"], rs_sb)
            overlay = root / "build/warm-pool/sdk-32.dex"
            self.assertTrue(overlay.read_bytes().startswith(b"dex\n"))
            framework = str(root / "build/shiraz-framework.jar")
            py_cmd[py_cmd.index(framework)] = f"{overlay}:{framework}"
            self.assertEqual(rs_sb["argv"], py_cmd)
            self.assertEqual(
                rs_sb["env"], {**py_env, "SHIRAZ_ANDROID_RELEASE": "12", "SHIRAZ_USE_SDK": "32"}
            )

            py_payload = py_warm_pool.encode_handoff_payload(
                data_dir="/d",
                app_lib_dir="/l",
                cp_apk="/a.apk",
                env_pairs=[("K", "V")],
                prop_pairs=[("log.tag", "INFO")],
                activity_args=["org.app", "Main"],
            )
            rs_hex = self.client.call(
                {
                    "op": "encode_handoff_payload",
                    "data_dir": "/d",
                    "app_lib_dir": "/l",
                    "cp_apk": "/a.apk",
                    "env_pairs": [["K", "V"]],
                    "prop_pairs": [["log.tag", "INFO"]],
                    "activity_args": ["org.app", "Main"],
                }
            )["hex"]
            self.assertEqual(rs_hex, py_payload.hex())

    def test_prepare_direct_activity_parity(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            host = _build_mock_art_tree(root, "Linux")
            jar = self.client.call({"op": "framework_fixture"})
            self.assertTrue(jar["ok"], jar)
            (root / "build/shiraz-framework.jar").write_bytes(bytes(jar["jar"]))
            reg_dir = root / "reg"
            reg = PackageRegistry(reg_dir)
            apk = _build_apk(root / "src.apk", "org.prep.app")
            dig = hashlib.sha256(apk.read_bytes()).hexdigest()
            with patch(
                "shiraz.package_registry.verify_signatures",
                return_value={"apk_sha256": dig, "verified_signers_sha256": ["a" * 64]},
            ):
                rec = reg.enroll(apk)
            enrolled_apk = reg.launch_apk("org.prep.app", dig)
            rs_prep = self.client.call(
                {
                    "op": "prepare_direct_activity",
                    "root": str(root),
                    "host": str(host),
                    "apk": str(enrolled_apk),
                    "broker_fd": 5,
                    "package_uid": rec["uid"],
                    "environ": {"PATH": "/usr/bin", "XDG_CONFIG_HOME": str(root / "cfg")},
                    "system": "linux",
                    "machine": os.uname().machine,
                }
            )
            self.assertTrue(rs_prep["ok"], rs_prep)
            self.assertIn("shiraz.runtime.ActivityRunner", rs_prep["command"])
            self.assertEqual(rs_prep["env"]["SHIRAZ_PACKAGE_UID"], str(rec["uid"]))
            self.assertTrue(Path(rs_prep["work_dir"], "application.properties").is_file())

    def test_diagnostics_non_framework_before_framework_parity(self) -> None:
        cases = [
            (
                "ncdf",
                "java.lang.RuntimeException: outer\n"
                "Caused by: java.lang.NoClassDefFoundError: Failed resolution of: Lcom/myapp/Helper;\n"
                "Caused by: java.lang.NoClassDefFoundError: Failed resolution of: Landroid/os/PersistableBundle;\n",
            ),
            (
                "cnf",
                "java.lang.ClassNotFoundException: com.myapp.Helper\n"
                "Caused by: java.lang.ClassNotFoundException: android.os.PersistableBundle\n",
            ),
            (
                "nsm",
                "java.lang.NoSuchMethodError: No virtual method helper()V in class Lcom/myapp/Helper;\n"
                "Caused by: java.lang.NoSuchMethodError: No virtual method bar(I)V in class Landroid/view/View;\n",
            ),
            (
                "nsm_order",
                "java.lang.NoSuchMethodError: No static method first()V in class Landroid/app/A;\n"
                "Caused by: java.lang.NoSuchMethodError: No virtual method second()V in class Landroid/app/B;\n",
            ),
        ]
        with tempfile.TemporaryDirectory() as td:
            for name, content in cases:
                log = Path(td) / f"{name}.log"
                log.write_text(content, encoding="utf-8")
                rs_diag = self.client.call({"op": "failure_diagnostics", "path": str(log)})
                self.assertTrue(rs_diag["ok"], rs_diag)
                self.assertEqual(
                    rs_diag["missing_framework_class"],
                    py_runtime.missing_framework_class(log),
                    name,
                )
                self.assertEqual(
                    rs_diag["missing_framework_method"],
                    py_runtime.missing_framework_method(log),
                    name,
                )

    def test_init_heap_mb_overflow_parity(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            host = _build_mock_art_tree(root, "Linux")
            work = root / "build/runs/work"
            data = root / "data/apps/sample.app"
            app_lib = work / "app_lib"
            meta = work / "application.properties"
            for init_val in ("99999999999999999999", "9" * 50, "abc", ""):
                environ = {
                    "PATH": "/usr/bin:/bin",
                    "HOME": str(root / "home"),
                    "XDG_CONFIG_HOME": str(root / "cfg"),
                    "SHIRAZ_FAST_GC": "1",
                    "SHIRAZ_ART_HEAP_MB": "",
                    "SHIRAZ_ART_INIT_HEAP_MB": init_val,
                    **_mock_loader(root),
                }
                with (
                    patch.object(py_runtime, "ROOT", root),
                    patch.object(py_runtime, "ensure_nix_runtime_env"),
                ):
                    py_cmd, py_env = py_runtime.launch_command(
                        "Linux",
                        root=root,
                        host=host,
                        environ=environ,
                        vm=host / "bin/dalvikvm64",
                        classpath=f"{root}/build/shiraz-framework.jar:{root}/app.apk",
                        framework_resources=root / "build/framework-res/framework-res.apk",
                        work=work,
                        data=data,
                        app_lib=app_lib,
                        metadata=meta,
                        package="sample.app",
                        app="android.app.Application",
                        activity="sample.app.Main",
                        width=360,
                        height=640,
                        frames=None,
                        snapshot=None,
                        log_level="INFO",
                        execution_options=["-Xusejit:true"],
                        device_profile=None,
                        profile_values={},
                        digitalis=None,
                        version="9.9.9",
                    )
                rs_res = self.client.call(
                    {
                        "op": "launch_command",
                        "system": "linux",
                        "root": str(root),
                        "host": str(host),
                        "environ": environ,
                        "vm": str(host / "bin/dalvikvm64"),
                        "classpath": f"{root}/build/shiraz-framework.jar:{root}/app.apk",
                        "framework_resources": str(root / "build/framework-res/framework-res.apk"),
                        "work": str(work),
                        "data": str(data),
                        "app_lib": str(app_lib),
                        "metadata": str(meta),
                        "package": "sample.app",
                        "app": "android.app.Application",
                        "activity": "sample.app.Main",
                        "width": 360,
                        "height": 640,
                        "log_level": "INFO",
                        "execution_options": ["-Xusejit:true"],
                        "version": "9.9.9",
                        "machine": os.uname().machine,
                    }
                )
                self.assertTrue(rs_res["ok"], rs_res)
                self.assertEqual(rs_res["argv"], py_cmd, f"init_val={init_val!r}")
                self.assertEqual(
                    rs_res["env"],
                    _launch_environment(py_env, "sample.app"),
                    f"init_val={init_val!r}",
                )


class SessionAndControlParityTests(unittest.TestCase):
    client: _RustExampleClient

    @classmethod
    def setUpClass(cls) -> None:
        cls.client = _RustExampleClient("shiraz-session", "session_parity")
        cls.client.start()

    @classmethod
    def tearDownClass(cls) -> None:
        cls.client.stop()

    def test_session_exit_status_parity(self) -> None:
        cases = [
            [{"exit_status": 0}],
            [{"exit_status": -9, "termination_reason": "package_request"}],
            [{"exit_status": 1}],
            [{"exit_status": -9, "termination_reason": "crash"}],
        ]
        for apps in cases:
            py_rc = py_host_session.session_exit_status({"apps": apps})
            rs_rc = self.client.call({"op": "session_exit_status", "apps": apps})["status"]
            self.assertEqual(rs_rc, py_rc)

    def test_process_control_and_supervise_parity(self) -> None:
        rs_pc = self.client.call({"op": "process_control_probe", "pid": 31337})
        self.assertTrue(rs_pc["ok"], rs_pc)
        self.assertEqual(rs_pc["reported_pid"], 31337)
        self.assertEqual(rs_pc["cmd"], "K")
        self.assertTrue(rs_pc["group_termination_requested"])

        # Non-dedicated session rejected by both (run Python check in a child process)
        py_probe = subprocess.run(
            [
                sys.executable,
                "-c",
                "import socket\n"
                "from shiraz.process_control import supervise_process\n"
                "a, b = socket.socketpair()\n"
                "try:\n"
                "    with supervise_process(a, type('P', (), {'pid': 123})()):\n"
                "        pass\n"
                "except RuntimeError as e:\n"
                "    print(str(e))\n"
                "finally:\n"
                "    a.close(); b.close()\n",
            ],
            env={**os.environ, "PYTHONPATH": str(SRC_DIR)},
            capture_output=True,
            text=True,
            check=True,
        )
        rs_non = self.client.call({"op": "process_control_supervise_non_session"})
        self.assertFalse(rs_non["ok"])
        self.assertEqual(rs_non["error"], py_probe.stdout.strip())

    def test_foreground_admission_reserve_parity(self) -> None:
        sha = "a" * 64
        actions: list[str] = []

        class FakeDispatch:
            worker = type(
                "W",
                (),
                {"service": {"package": "org.fg.app", "apk_sha256": sha, "process": ":bg"}},
            )()

            def stop_for_foreground(self) -> None:
                actions.append("stop")

            def drain(self, _timeout: float) -> None:
                actions.append("drain")

        broker = type(
            "B",
            (),
            {
                "lock": threading.RLock(),
                "closed": False,
                "quiesced": set(),
                "foreground_admissions": {},
                "job_dispatches": {FakeDispatch()},
            },
        )()
        with py_admission.reserve(broker, "org.fg.app", sha, "org.fg.app:bg", timeout=5):
            py_inside = len(broker.foreground_admissions)
        py_after = len(broker.foreground_admissions)

        rs_adm = self.client.call(
            {
                "op": "admission_reserve_probe",
                "package": "org.fg.app",
                "sha256": sha,
                "process": "org.fg.app:bg",
            }
        )
        self.assertTrue(rs_adm["ok"], rs_adm)
        self.assertEqual(rs_adm["inside_count"], py_inside)
        self.assertEqual(rs_adm["after_count"], py_after)
        self.assertEqual(rs_adm["actions"], actions)

    def test_host_control_serve_framing_parity(self) -> None:
        class PyFakeHost:
            def __init__(self, _reg, library=None) -> None:
                self.apps: dict = {}
                self.launch_ids: dict = {}
                self.inboxes: dict = {}
                self.broker = type(
                    "B",
                    (),
                    {
                        "lock": threading.RLock(),
                        "pending_retirements": {},
                        "quiesced": set(),
                    },
                )()
                self.registry = type(
                    "R",
                    (),
                    {"identity": lambda _s, _p: (_ for _ in ()).throw(PermissionError("no"))},
                )()

            def __enter__(self):
                return self

            def __exit__(self, *_):
                pass

            def collect(self):
                return []

            def start(self, pkg, expected_sha256=None, settings=None, requester=None):
                proc = type("P", (), {"pid": 4242})()
                self.apps[pkg] = (proc, Path("/w"))
                self.launch_ids[proc] = "abcdef0123456789abcdef0123456789"
                self.inboxes[proc] = Path("/w/inbox")
                return proc

            def stop(self, pkg, _lid):
                return self.apps.pop(pkg, None) is not None

            def close(self):
                pass

        req_lines = (
            '{"op":"start","op":"start"}\n'
            f'{{"op":"start","package":"org.demo.app","sha256":"{"a" * 64}"}}\n'
            '{"op":"status"}\n'
            '{"op":"identity","package":"org.demo.app"}\n'
            '{"op":"stop","package":"org.demo.app",'
            '"launch_id":"abcdef0123456789abcdef0123456789"}\n'
            '{"op":"shutdown"}\n'
        )
        py_out = io.StringIO()
        py_host_control.serve(
            Path("/tmp/reg"),
            io.BytesIO(req_lines.encode("utf-8")),
            py_out,
            host_factory=PyFakeHost,
            library=Path("/tmp/lib"),
        )
        rs_res = self.client.call(
            {"op": "host_control_serve", "input": req_lines, "has_library": True}
        )
        self.assertTrue(rs_res["ok"], rs_res)
        py_objs = [json.loads(line) for line in py_out.getvalue().splitlines()]
        rs_objs = [json.loads(line) for line in rs_res["output"].splitlines()]
        self.assertEqual(rs_objs, py_objs)

        # Oversized frame > 4096 bytes terminates immediately in both
        huge = f'{{"op":"{"x" * 4100}"}}\n'
        py_out2 = io.StringIO()
        py_host_control.serve(
            Path("/tmp/reg"),
            io.BytesIO(huge.encode("utf-8")),
            py_out2,
            host_factory=PyFakeHost,
        )
        rs_res2 = self.client.call(
            {"op": "host_control_serve", "input": huge, "has_library": False}
        )
        self.assertEqual(
            [json.loads(l) for l in rs_res2["output"].splitlines()],
            [json.loads(l) for l in py_out2.getvalue().splitlines()],
        )

    def test_host_session_lifecycle_parity(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            reg_dir = root / "reg"
            reg = PackageRegistry(reg_dir)
            apk = _build_apk(root / "app.apk", "org.sess.app")
            dig = hashlib.sha256(apk.read_bytes()).hexdigest()
            with patch(
                "shiraz.package_registry.verify_signatures",
                return_value={"apk_sha256": dig, "verified_signers_sha256": ["a" * 64]},
            ):
                rec = reg.enroll(apk)
            rs_life = self.client.call(
                {
                    "op": "host_session_lifecycle",
                    "registry": str(reg_dir),
                    "package": "org.sess.app",
                    "sha256": dig,
                    "uid": rec["uid"],
                }
            )
            self.assertTrue(rs_life["ok"], rs_life)
            self.assertEqual(rs_life["running"], ["org.sess.app"])
            self.assertTrue(rs_life["stopped"])
            self.assertEqual(rs_life["events_count"], 1)
            self.assertTrue(rs_life["quiesced"])
            self.assertTrue(rs_life["resumed"])
            self.assertTrue(rs_life["retired"])

    def test_host_session_explicit_activity_and_terminate_parity(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            reg_dir = root / "reg"
            reg = PackageRegistry(reg_dir)
            caller_apk = _build_apk(
                root / "caller.apk",
                "org.caller.parity",
                extra_activities='<activity android:name=".Sibling" android:exported="false" android:process=":sibling" />',
            )
            target_apk = _build_apk(
                root / "target.apk",
                "org.target.parity",
                extra_activities='<activity android:name=".Second" android:exported="true" android:process=":second" />',
            )
            caller_dig = hashlib.sha256(caller_apk.read_bytes()).hexdigest()
            target_dig = hashlib.sha256(target_apk.read_bytes()).hexdigest()
            with patch(
                "shiraz.package_registry.verify_signatures",
                side_effect=[
                    {"apk_sha256": caller_dig, "verified_signers_sha256": ["a" * 64]},
                    {"apk_sha256": target_dig, "verified_signers_sha256": ["a" * 64]},
                ],
            ):
                reg.enroll(caller_apk)
                target_rec = reg.enroll(target_apk)

            profile_path = str(root / "config/app.properties")
            snapshot_path = str(root / "snap.ppm")
            embed_in = str(root / "embed_in.bin")
            embed_frame = str(root / "embed_frame.bin")
            rs_res = self.client.call(
                {
                    "op": "host_session_explicit_activity_and_terminate",
                    "registry": str(reg_dir),
                    "caller_package": "org.caller.parity",
                    "caller_sha256": caller_dig,
                    "target_package": "org.target.parity",
                    "target_sha256": target_dig,
                    "target_uid": target_rec["uid"],
                    "target_component": "org.target.parity.Second",
                    "sibling_component": "org.caller.parity.Sibling",
                    "profile_path": profile_path,
                    "snapshot_path": snapshot_path,
                    "embed_in": embed_in,
                    "embed_frame": embed_frame,
                }
            )
            self.assertTrue(rs_res["ok"], rs_res)
            self.assertTrue(rs_res["direct_stopped"])
            self.assertTrue(rs_res["open_reply"]["ok"], rs_res["open_reply"])
            self.assertEqual(rs_res["admitted_component"], "org.target.parity.Second")
            self.assertTrue(rs_res["admitted_has_launch_channel"])

            # Presentation and network restrictions propagate without diagnostic paths.
            admitted_settings = rs_res["admitted_settings"]
            self.assertEqual(admitted_settings["width"], 720)
            self.assertEqual(admitted_settings["height"], 1280)
            self.assertEqual(admitted_settings["log_level"], "DEBUG")
            self.assertTrue(admitted_settings["native_code"])
            self.assertEqual(admitted_settings["device_profile"], profile_path)
            self.assertIsNone(admitted_settings.get("frames"))
            self.assertIsNone(admitted_settings.get("snapshot"))
            self.assertIsNone(admitted_settings.get("timeout"))
            self.assertTrue(admitted_settings["sandbox"])
            self.assertFalse(admitted_settings["allow_network"])
            self.assertIsNone(admitted_settings.get("embed"))

            self.assertTrue(rs_res["terminate_reply"]["ok"], rs_res["terminate_reply"])
            self.assertEqual(rs_res["sibling_exit_status"], -9)
            self.assertEqual(rs_res["sibling_termination_reason"], "package_request")
            py_sess_rc = py_host_session.session_exit_status(
                {
                    "apps": [
                        {
                            "exit_status": rs_res["sibling_exit_status"],
                            "termination_reason": rs_res["sibling_termination_reason"],
                        }
                    ]
                }
            )
            self.assertEqual(rs_res["sibling_session_exit_status"], py_sess_rc)
            self.assertEqual(py_sess_rc, 0)

    def test_rlimit_nproc_policy_parity(self) -> None:
        py_pol = py_sandbox.SandboxPolicy(
            package_name="org.example.app", data_dir="/tmp/d", cache_dir="/tmp/c"
        )
        rs_res = self.client.call({"op": "art_sandbox_nproc_policy"})
        self.assertTrue(rs_res["ok"])
        self.assertEqual(rs_res["default_policy_max_processes"], py_pol.max_processes)
        self.assertGreater(rs_res["live_art_max_processes"], 0)


if __name__ == "__main__":
    unittest.main()
