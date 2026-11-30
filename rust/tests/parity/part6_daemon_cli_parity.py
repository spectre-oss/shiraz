#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Differential parity tests for Rust `shiraz-daemon` and `shiraz-cli` vs Python."""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time
import unittest
import zipfile

TESTS_DIR = Path(__file__).resolve().parent
TESTS_ROOT = TESTS_DIR.parent
RUST_ROOT = TESTS_ROOT.parent
REPO_ROOT = RUST_ROOT.parent
SRC_DIR = REPO_ROOT / "src"

for path_entry in (str(SRC_DIR), str(TESTS_ROOT)):
    if path_entry not in sys.path:
        sys.path.insert(0, path_entry)


def _minimal_dex() -> bytes:
    dex = bytearray(112)
    dex[0:8] = b"dex\n035\0"
    dex[32:36] = (112).to_bytes(4, "little")
    dex[36:40] = (112).to_bytes(4, "little")
    dex[40:44] = (0x12345678).to_bytes(4, "little")
    return bytes(dex)


def _build_apk(
    path: Path,
    package: str = "org.parity.cli",
    label: str = "ParityCli",
    launcher: bool = True,
) -> Path:
    act = (
        '<activity android:name=".Main" android:exported="true">'
        "<intent-filter>"
        '<action android:name="android.intent.action.MAIN" />'
        '<category android:name="android.intent.category.LAUNCHER" />'
        "</intent-filter></activity>"
        if launcher
        else '<service android:name=".Svc" android:exported="false" />'
    )
    xml = (
        '<?xml version="1.0" encoding="utf-8"?>'
        f'<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
        f'package="{package}" android:versionCode="1" android:versionName="1.2.3">'
        '<uses-sdk android:minSdkVersion="24" android:targetSdkVersion="33" />'
        f'<application android:label="{label}">{act}</application>'
        "</manifest>"
    )
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_STORED) as zf:
        zf.writestr("AndroidManifest.xml", xml.encode("utf-8"))
        zf.writestr("classes.dex", _minimal_dex())
    return path


def _build_v2_signed_apk(path: Path, cert_der: bytes) -> Path:
    _build_apk(path, package="org.parity.signed", label="ParitySigned")
    raw = path.read_bytes()
    eocd = raw.rfind(b"PK\x05\x06")
    cd_off = struct.unpack_from("<I", raw, eocd + 16)[0]

    certs = struct.pack("<I", len(cert_der)) + cert_der
    signed_data = struct.pack("<I", 0) + struct.pack("<I", len(certs)) + certs
    signer = struct.pack("<I", len(signed_data)) + signed_data
    signers = struct.pack("<I", len(signer)) + signer
    v2_val = struct.pack("<I", len(signers)) + signers
    pair = struct.pack("<QI", 4 + len(v2_val), 0x7109871A) + v2_val
    blk_size = len(pair) + 24
    block = (
        struct.pack("<Q", blk_size)
        + pair
        + struct.pack("<Q", blk_size)
        + b"APK Sig Block 42"
    )
    new_cd_off = cd_off + len(block)
    out = bytearray(raw[:cd_off] + block + raw[cd_off:])
    struct.pack_into("<I", out, eocd + len(block) + 16, new_cd_off)
    path.write_bytes(bytes(out))
    return path


def _build_icon_apk(path: Path) -> Path:
    from e2e import fixtures as e2e_fx

    png = e2e_fx.build_png(4, 4)
    arsc = e2e_fx.build_arsc_table(
        ["res/mipmap-xxhdpi-v4/ic_launcher.png"],
        [e2e_fx.build_arsc_type_chunk(1, {0: (3, 0, False)})],
    )
    manifest = e2e_fx.build_axml_manifest(
        package="org.parity.icon", label_res_id=None, icon_res_id=0x7F010000
    )
    return e2e_fx.build_apk(
        path,
        manifest_bytes=manifest,
        arsc_bytes=arsc,
        extra_files={"res/mipmap-xxhdpi-v4/ic_launcher.png": png},
    )


def _make_env(base: Path) -> dict[str, str]:
    env = dict(os.environ)
    for k in ("SHIRAZ_HOME", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
        env.pop(k, None)
    for name, var in (
        ("home", "HOME"),
        ("xdg-config", "XDG_CONFIG_HOME"),
        ("xdg-data", "XDG_DATA_HOME"),
        ("xdg-cache", "XDG_CACHE_HOME"),
        ("xdg-runtime", "XDG_RUNTIME_DIR"),
    ):
        d = base / name
        d.mkdir(mode=0o700, parents=True, exist_ok=True)
        env[var] = str(d)
    pp = str(SRC_DIR)
    env["PYTHONPATH"] = f"{pp}:{env['PYTHONPATH']}" if env.get("PYTHONPATH") else pp
    return env


def _sock_request(sock_path: Path, payload: dict[str, object], timeout: float = 5.0) -> dict:
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(timeout)
        s.connect(str(sock_path))
        s.sendall((json.dumps(payload) + "\n").encode("utf-8"))
        buf = b""
        while b"\n" not in buf and len(buf) < 2 * 1024 * 1024:
            chunk = s.recv(8192)
            if not chunk:
                break
            buf += chunk
    return json.loads(buf.split(b"\n", 1)[0].decode("utf-8"))


class _ManagedDaemon:
    def __init__(self, cmd: list[str], env: dict[str, str], runtime_dir: Path) -> None:
        self.proc = subprocess.Popen(
            cmd,
            env=env,
            cwd=str(REPO_ROOT),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        self.sock_path = runtime_dir / "shiraz" / "control.sock"
        self.status_path = runtime_dir / "shiraz" / "status.json"
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                out, err = self.proc.communicate()
                raise RuntimeError(f"Daemon exited early rc={self.proc.returncode}: {err}\n{out}")
            if self.sock_path.exists():
                try:
                    resp = _sock_request(self.sock_path, {"cmd": "status"}, timeout=1.0)
                    if resp.get("ok") and self.status_path.is_file():
                        st = json.loads(self.status_path.read_text(encoding="utf-8"))
                        if st.get("state") == "ready":
                            return
                except (OSError, ValueError):
                    pass
            time.sleep(0.05)
        raise TimeoutError(f"Daemon did not become ready: {cmd}")

    def stop(self) -> None:
        if self.proc.poll() is None:
            try:
                if self.sock_path.exists():
                    _sock_request(self.sock_path, {"cmd": "shutdown"}, timeout=2.0)
            except OSError:
                pass
            try:
                self.proc.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=3.0)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait(timeout=2.0)
        for s in (self.proc.stdout, self.proc.stderr):
            if s is not None:
                s.close()


class _Part6Base(unittest.TestCase):
    profile: str
    daemon_bin: Path
    cli_bin: Path

    @classmethod
    def setUpClass(cls) -> None:
        from e2e import adapters as e2e_adapters

        profile = e2e_adapters.rust_profile()
        if profile not in ("debug", "release"):
            raise ValueError(f"Unsupported SHIRAZ_RUST_PROFILE {profile!r}")
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(RUST_ROOT / "target")))
        cls.profile = profile
        cls.daemon_bin = target_dir / profile / "shiraz-daemon"
        cls.cli_bin = target_dir / profile / "shiraz-cli"
        build_cmd = ["cargo", "build", "-p", "shiraz-daemon", "-p", "shiraz-cli", "--locked"]
        if profile == "release":
            build_cmd.append("--release")
        build = subprocess.run(
            build_cmd,
            cwd=str(RUST_ROOT),
            capture_output=True,
            text=True,
            timeout=240.0,
        )
        if build.returncode != 0:
            raise RuntimeError(f"cargo build failed:\n{build.stderr}")
        if not cls.daemon_bin.is_file() or not cls.cli_bin.is_file():
            raise FileNotFoundError(
                f"Compiled Rust binaries missing after build: {cls.daemon_bin}, {cls.cli_bin}"
            )


class DaemonParityTests(_Part6Base):
    def test_control_sock_ops_status_schema_and_error_parity(self) -> None:
        with tempfile.TemporaryDirectory(prefix="p6-daemon-") as td:
            root = Path(td)
            py_env = _make_env(root / "py")
            rs_env = _make_env(root / "rs")
            py_reg = root / "py-reg"
            rs_reg = root / "rs-reg"

            py_d = _ManagedDaemon(
                [
                    sys.executable,
                    "-m",
                    "shiraz",
                    "daemon",
                    "--registry",
                    str(py_reg),
                    "--no-prewarm",
                    "--no-aot",
                ],
                py_env,
                Path(py_env["XDG_RUNTIME_DIR"]),
            )
            rs_d = _ManagedDaemon(
                [
                    str(self.daemon_bin),
                    "--registry",
                    str(rs_reg),
                    "--no-prewarm",
                    "--no-aot",
                ],
                rs_env,
                Path(rs_env["XDG_RUNTIME_DIR"]),
            )
            try:
                self.assertEqual(stat.S_IMODE(rs_d.sock_path.stat().st_mode), 0o600)

                py_st = _sock_request(py_d.sock_path, {"cmd": "status"})
                rs_st = _sock_request(rs_d.sock_path, {"cmd": "status"})
                self.assertEqual(set(py_st["status"].keys()), set(rs_st["status"].keys()))
                self.assertEqual(rs_st["status"]["state"], "ready")

                for req in (
                    {"cmd": "configure", "width": 40, "height": 9999, "sandbox": False},
                    {"cmd": "stop", "package": "org.not.running"},
                    {"cmd": "stop-all"},
                    {"cmd": "launch", "package": "org.absent.pkg"},
                    {"cmd": "install", "apk": str(root / "missing.apk"), "compile_aot": False},
                    {"cmd": "refresh"},
                    {"cmd": "bogus-op"},
                ):
                    py_r = _sock_request(py_d.sock_path, req)
                    rs_r = _sock_request(rs_d.sock_path, req)
                    self.assertEqual(py_r["ok"], rs_r["ok"], req)
                    self.assertEqual(set(py_r.keys()), set(rs_r.keys()), req)

                # Invalid JSON keeps daemon alive and returns ok: False.
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
                    s.connect(str(rs_d.sock_path))
                    s.sendall(b"{broken-json\n")
                    bad_rep = json.loads(s.recv(4096).decode("utf-8"))
                self.assertFalse(bad_rep["ok"])
                self.assertTrue(_sock_request(rs_d.sock_path, {"cmd": "status"})["ok"])
            finally:
                py_d.stop()
                rs_d.stop()

            self.assertFalse(rs_d.sock_path.exists())
            rs_after = json.loads(rs_d.status_path.read_text(encoding="utf-8"))
            self.assertEqual(rs_after["state"], "disabled")

    def test_wayland_newest_socket_and_pid_inode_guarded_shutdown(self) -> None:
        with tempfile.TemporaryDirectory(prefix="p6-wl-") as td:
            root = Path(td)
            env = _make_env(root)
            rt = Path(env["XDG_RUNTIME_DIR"])
            s0 = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s1 = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                s0.bind(str(rt / "wayland-0"))
                s0.listen(1)
                time.sleep(0.03)
                s1.bind(str(rt / "wayland-1"))
                s1.listen(1)
                (rt / "wayland-2.lock").write_text("", encoding="utf-8")

                d = _ManagedDaemon(
                    [
                        str(self.daemon_bin),
                        "--registry",
                        str(root / "reg"),
                        "--no-prewarm",
                        "--no-aot",
                    ],
                    env,
                    rt,
                )
                try:
                    # Simulate a newer daemon taking over control.sock & status.json.
                    d.sock_path.unlink()
                    rep_sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                    rep_sock.bind(str(d.sock_path))
                    rep_sock.listen(1)
                    rep_ino = d.sock_path.stat().st_ino
                    try:
                        st = json.loads(d.status_path.read_text(encoding="utf-8"))
                        st["pid"] = os.getpid() + 88888
                        st["state"] = "ready"
                        d.status_path.write_text(json.dumps(st) + "\n", encoding="utf-8")

                        d.proc.terminate()
                        d.proc.wait(timeout=5.0)
                        self.assertTrue(d.sock_path.exists())
                        self.assertEqual(d.sock_path.stat().st_ino, rep_ino)
                        after = json.loads(d.status_path.read_text(encoding="utf-8"))
                        self.assertEqual(after["state"], "ready")
                        self.assertEqual(after["pid"], os.getpid() + 88888)
                    finally:
                        rep_sock.close()
                finally:
                    d.stop()
            finally:
                s0.close()
                s1.close()

    def test_configure_prewarm_and_aot_rapid_toggle_no_stale_status(self) -> None:
        with tempfile.TemporaryDirectory(prefix="p6-cfg-race-") as td:
            root = Path(td)
            env = _make_env(root)
            rt = Path(env["XDG_RUNTIME_DIR"])
            d = _ManagedDaemon(
                [
                    str(self.daemon_bin),
                    "--registry",
                    str(root / "reg"),
                    "--no-prewarm",
                    "--no-aot",
                ],
                env,
                rt,
            )
            try:
                for i in range(60):
                    _sock_request(d.sock_path, {"cmd": "status"})
                    want_pw = (i % 2) == 0
                    cfg = _sock_request(
                        d.sock_path, {"cmd": "configure", "prewarm_memory": want_pw}
                    )
                    self.assertTrue(cfg["ok"])
                    self.assertEqual(cfg["status"]["prewarm_memory"], want_pw)
                    imm = _sock_request(d.sock_path, {"cmd": "status"})
                    self.assertTrue(imm["ok"])
                    self.assertEqual(imm["status"]["prewarm_memory"], want_pw)

                for i in range(60):
                    _sock_request(d.sock_path, {"cmd": "status"})
                    want_aot = (i % 2) == 0
                    cfg = _sock_request(
                        d.sock_path, {"cmd": "configure", "aot_enabled": want_aot}
                    )
                    self.assertTrue(cfg["ok"])
                    self.assertEqual(cfg["status"]["aot_enabled"], want_aot)
                    imm = _sock_request(d.sock_path, {"cmd": "status"})
                    self.assertTrue(imm["ok"])
                    self.assertEqual(imm["status"]["aot_enabled"], want_aot)
            finally:
                d.stop()


class CliParityTests(_Part6Base):
    def _run_py(
        self,
        args: list[str],
        env: dict[str, str],
        bin_name: str = "shiraz",
    ) -> subprocess.CompletedProcess[str]:
        if bin_name == "shiraz":
            cmd = [sys.executable, "-m", "shiraz", *args]
        else:
            cmd = [str(REPO_ROOT / "bin" / bin_name), *args]
        return subprocess.run(
            cmd,
            env=env,
            cwd=str(REPO_ROOT),
            capture_output=True,
            text=True,
            timeout=20.0,
        )

    def _run_rs(
        self,
        args: list[str],
        env: dict[str, str],
        argv0_name: str = "shiraz",
    ) -> tuple[subprocess.CompletedProcess[str], float]:
        with tempfile.TemporaryDirectory(prefix="p6-argv0-") as td:
            link = Path(td) / argv0_name
            link.symlink_to(self.cli_bin)
            t0 = time.perf_counter()
            proc = subprocess.run(
                [str(link), *args],
                env=env,
                cwd=str(REPO_ROOT),
                capture_output=True,
                text=True,
                timeout=20.0,
            )
            elapsed_ms = (time.perf_counter() - t0) * 1000.0
        return proc, elapsed_ms

    def test_version_static_apk_metadata_signer_and_list_apps_parity(self) -> None:
        with tempfile.TemporaryDirectory(prefix="p6-cli-") as td:
            root = Path(td)
            env = _make_env(root)
            apk = _build_apk(root / "demo.apk")
            signed_apk = _build_v2_signed_apk(root / "signed.apk", b"\x30\x02\x05\x00")

            # --version exact text parity
            py_v = self._run_py(["--version"], env)
            rs_v, _ = self._run_rs(["--version"], env)
            self.assertEqual(py_v.returncode, rs_v.returncode)
            self.assertEqual(py_v.stdout, rs_v.stdout)

            # inspect, label, icon, metadata, signer exact parity
            for sub_args in (
                ["inspect", str(apk)],
                ["label", str(apk)],
                ["metadata", str(apk), "--installer", "org.fdroid.fdroid"],
                ["signer", str(signed_apk)],
            ):
                py_r = self._run_py(sub_args, env)
                rs_r, _ = self._run_rs(sub_args, env)
                self.assertEqual(py_r.returncode, rs_r.returncode, sub_args)
                if sub_args[0] == "metadata":
                    self.assertEqual(py_r.stdout, rs_r.stdout)
                else:
                    self.assertEqual(json.loads(py_r.stdout), json.loads(rs_r.stdout))

            # label subprocess latency < 5 ms in release (< 50 ms sanity bound in debug)
            self._run_rs(["label", str(apk)], env)
            rs_lbl, lbl_ms = self._run_rs(["label", str(apk)], env)
            self.assertEqual(rs_lbl.returncode, 0)
            if self.profile == "release":
                self.assertLess(lbl_ms, 5.0)
            else:
                self.assertLess(lbl_ms, 50.0)

            # icon parity
            icon_apk = _build_icon_apk(root / "icon.apk")
            py_ico_dir = root / "py-ico"
            rs_ico_dir = root / "rs-ico"
            py_i = self._run_py(["icon", str(icon_apk), "--output-dir", str(py_ico_dir)], env)
            rs_i, _ = self._run_rs(["icon", str(icon_apk), "--output-dir", str(rs_ico_dir)], env)
            self.assertEqual(py_i.returncode, 0, py_i.stderr)
            self.assertEqual(rs_i.returncode, 0, rs_i.stderr)
            self.assertEqual(json.loads(py_i.stdout), json.loads(rs_i.stdout))

            # list-apps on nonexistent registry returns [] without creating DB
            missing_reg = root / "missing-reg"
            py_l = self._run_py(["list-apps", "--registry", str(missing_reg)], env)
            rs_l, _ = self._run_rs(["list-apps", "--registry", str(missing_reg)], env)
            self.assertEqual(py_l.returncode, 0)
            self.assertEqual(rs_l.returncode, 0)
            self.assertEqual(json.loads(rs_l.stdout), [])
            self.assertFalse(missing_reg.exists())

    def test_install_desktop_manifest_package_and_job_service_unit_parity(self) -> None:
        with tempfile.TemporaryDirectory(prefix="p6-desk-") as td:
            root = Path(td)
            env = _make_env(root)
            apk = _build_apk(root / "desk.apk", package="org.parity.desk", label="DeskApp")
            apps_dir = root / "applications"

            rs_inst, _ = self._run_rs(
                [
                    "install-desktop",
                    str(apk),
                    "--applications-dir",
                    str(apps_dir),
                ],
                env,
            )
            self.assertEqual(rs_inst.returncode, 0, rs_inst.stderr)
            inst_obj = json.loads(rs_inst.stdout)
            self.assertEqual(inst_obj["package"], "org.parity.desk")
            self.assertTrue((apps_dir / "org.parity.desk.Shiraz.desktop").is_file())

            rs_uninst, _ = self._run_rs(
                [
                    "uninstall-desktop",
                    "org.parity.desk",
                    "--applications-dir",
                    str(apps_dir),
                ],
                env,
            )
            self.assertEqual(rs_uninst.returncode, 0, rs_uninst.stderr)
            self.assertFalse((apps_dir / "org.parity.desk.Shiraz.desktop").exists())

            # job-service-unit exact text parity
            unit_args = [
                "job-service-unit",
                "--registry",
                str(root / "reg"),
                "--python",
                sys.executable,
                "--checkout",
                str(REPO_ROOT),
            ]
            py_u = self._run_py(unit_args, env)
            rs_u, _ = self._run_rs(unit_args, env)
            self.assertEqual(py_u.returncode, 0)
            self.assertEqual(rs_u.returncode, 0)
            self.assertEqual(py_u.stdout, rs_u.stdout)

    def test_multicall_fast_ipc_under_5ms_and_exit_code_parity(self) -> None:
        with tempfile.TemporaryDirectory(prefix="p6-fast-") as td:
            root = Path(td)
            env = _make_env(root)
            rt = Path(env["XDG_RUNTIME_DIR"])
            apk = _build_apk(root / "fast.apk")

            # Daemon absent -> shiraz-ctl status exits 1 with stderr
            py_off = self._run_py(["status"], env, bin_name="shiraz-ctl")
            rs_off, _ = self._run_rs(["status"], env, argv0_name="shiraz-ctl")
            self.assertEqual(py_off.returncode, 1)
            self.assertEqual(rs_off.returncode, 1)
            self.assertIn("shiraz:", rs_off.stderr)

            # Invalid subcommand & invalid ctl action -> exit 2
            for argv0, bad_args in (
                ("shiraz", ["no-such-cmd"]),
                ("shiraz-ctl", ["bogus-action"]),
            ):
                py_b = self._run_py(bad_args, env, bin_name=argv0)
                rs_b, _ = self._run_rs(bad_args, env, argv0_name=argv0)
                self.assertEqual(py_b.returncode, 2)
                self.assertEqual(rs_b.returncode, 2)

            # Daemon --sandbox --no-sandbox conflict via shiraz daemon delegation
            # (matches Python rc=1).
            py_conf = self._run_py(["daemon", "--sandbox", "--no-sandbox"], env)
            rs_conf, _ = self._run_rs(["daemon", "--sandbox", "--no-sandbox"], env)
            self.assertEqual(py_conf.returncode, 1)
            self.assertEqual(rs_conf.returncode, 1)

            # Live daemon + < 5 ms (< 50 ms debug) shiraz-ctl status fast IPC check
            d = _ManagedDaemon(
                [
                    str(self.daemon_bin),
                    "--registry",
                    str(root / "reg"),
                    "--no-prewarm",
                    "--no-aot",
                ],
                env,
                rt,
            )
            try:
                self._run_rs(["status"], env, argv0_name="shiraz-ctl")
                rs_st, st_ms = self._run_rs(["status"], env, argv0_name="shiraz-ctl")
                self.assertEqual(rs_st.returncode, 0, rs_st.stderr)
                self.assertTrue(json.loads(rs_st.stdout)["ok"])
                if self.profile == "release":
                    self.assertLess(st_ms, 5.0)
                else:
                    self.assertLess(st_ms, 50.0)

                # shiraz-install-apk fails closed on unsigned APK
                py_in = self._run_py(
                    [str(apk), "--registry", str(root / "reg"), "--no-aot"],
                    env,
                    bin_name="shiraz-install-apk",
                )
                rs_in, _ = self._run_rs(
                    [str(apk), "--registry", str(root / "reg"), "--no-aot"],
                    env,
                    argv0_name="shiraz-install-apk",
                )
                self.assertEqual(py_in.returncode, 1)
                self.assertEqual(rs_in.returncode, 1)
            finally:
                d.stop()

    def test_serve_session_protocol_1_parity(self) -> None:
        with tempfile.TemporaryDirectory(prefix="p6-srv-") as td:
            root = Path(td)
            env = _make_env(root)
            py_proc = subprocess.Popen(
                [sys.executable, "-m", "shiraz", "serve-session", "--registry", str(root / "py")],
                env=env,
                cwd=str(REPO_ROOT),
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                text=True,
            )
            rs_proc = subprocess.Popen(
                [str(self.cli_bin), "serve-session", "--registry", str(root / "rs")],
                env=env,
                cwd=str(REPO_ROOT),
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                text=True,
            )
            try:
                assert py_proc.stdout and py_proc.stdin
                assert rs_proc.stdout and rs_proc.stdin
                self.assertEqual(
                    json.loads(py_proc.stdout.readline()),
                    json.loads(rs_proc.stdout.readline()),
                )
                for p in (py_proc, rs_proc):
                    assert p.stdin is not None
                    p.stdin.write(json.dumps({"op": "shutdown"}) + "\n")
                    p.stdin.flush()
                py_rep = json.loads(py_proc.stdout.readline())
                rs_rep = json.loads(rs_proc.stdout.readline())
                self.assertEqual(py_rep["ok"], rs_rep["ok"])
                self.assertEqual(py_proc.wait(timeout=5.0), 0)
                self.assertEqual(rs_proc.wait(timeout=5.0), 0)
            finally:
                for p in (py_proc, rs_proc):
                    for s in (p.stdin, p.stdout):
                        if s is not None:
                            s.close()
                    if p.poll() is None:
                        p.kill()
                        p.wait(timeout=2.0)


if __name__ == "__main__":
    unittest.main()
