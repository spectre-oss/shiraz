#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Differential parity tests comparing Rust `shiraz-sandbox` & `shiraz-sandbox-exec` against Python."""

import json
import os
from pathlib import Path
import resource
import socket
import subprocess
import sys
import tempfile
import unittest

TESTS_DIR = Path(__file__).resolve().parent
RUST_ROOT = TESTS_DIR.parent.parent
REPO_ROOT = RUST_ROOT.parent
SRC_DIR = REPO_ROOT / "src"
PY_TESTS_DIR = REPO_ROOT / "tests"

for p in (str(SRC_DIR), str(PY_TESTS_DIR)):
    if p not in sys.path:
        sys.path.insert(0, p)

from shiraz import sandbox as py_sandbox  # noqa: E402
from shiraz import sandbox_exec as py_sandbox_exec  # noqa: E402


class SandboxParityTests(unittest.TestCase):
    parity_proc = None
    sandbox_exec_bin: Path

    @classmethod
    def setUpClass(cls) -> None:
        build = subprocess.run(
            [
                "cargo",
                "build",
                "--manifest-path",
                str(RUST_ROOT / "Cargo.toml"),
                "-p",
                "shiraz-sandbox",
                "--example",
                "sandbox_parity",
                "-p",
                "shiraz-sandbox-exec",
                "--bin",
                "shiraz-sandbox-exec",
            ],
            cwd=str(RUST_ROOT),
            capture_output=True,
            text=True,
            check=False,
        )
        if build.returncode != 0:
            raise RuntimeError(f"Failed to build sandbox targets:\n{build.stderr}")
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(RUST_ROOT / "target")))
        exe_ext = ".exe" if os.name == "nt" else ""
        parity_exe = target_dir / "debug" / "examples" / f"sandbox_parity{exe_ext}"
        exec_exe = target_dir / "debug" / f"shiraz-sandbox-exec{exe_ext}"
        if not parity_exe.is_file() or not exec_exe.is_file():
            raise RuntimeError(f"Missing built binaries: {parity_exe}, {exec_exe}")
        cls.sandbox_exec_bin = exec_exe
        cls.parity_proc = subprocess.Popen(
            [str(parity_exe)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            cwd=str(RUST_ROOT),
        )

    @classmethod
    def tearDownClass(cls) -> None:
        if cls.parity_proc is not None:
            try:
                if cls.parity_proc.stdin:
                    cls.parity_proc.stdin.close()
                cls.parity_proc.wait(timeout=5)
            except Exception:
                cls.parity_proc.kill()
                cls.parity_proc.wait(timeout=5)

    def call(self, payload: dict) -> dict:
        assert (
            self.parity_proc is not None
            and self.parity_proc.stdin is not None
            and self.parity_proc.stdout is not None
        )
        self.parity_proc.stdin.write(json.dumps(payload, allow_nan=False) + "\n")
        self.parity_proc.stdin.flush()
        line = self.parity_proc.stdout.readline()
        if not line:
            err = self.parity_proc.stderr.read() if self.parity_proc.stderr else ""
            self.fail(f"sandbox_parity exited prematurely: {err}")
        return json.loads(line)

    def _sample_policy(
        self,
        *,
        allow_network: bool = True,
        allow_jit: bool = True,
        read_only_paths=("/opt/shiraz/runtime", "/opt/shiraz/runtime"),
        extra_rw=("/tmp/extra_rw",),
    ):
        py_pol = py_sandbox.SandboxPolicy(
            package_name="org.shiraz.sample",
            data_dir="/tmp/shiraz/data/org.shiraz.sample",
            cache_dir="/tmp/shiraz/cache/org.shiraz.sample",
            read_only_paths=tuple(read_only_paths),
            extra_read_write_paths=tuple(extra_rw),
            allow_network=allow_network,
            allow_jit=allow_jit,
            memory_limit_mb=1024,
            max_processes=16,
        )
        rs_pol = {
            "package_name": py_pol.package_name,
            "data_dir": py_pol.data_dir,
            "cache_dir": py_pol.cache_dir,
            "read_only_paths": list(py_pol.read_only_paths),
            "extra_read_write_paths": list(py_pol.extra_read_write_paths),
            "allow_network": py_pol.allow_network,
            "allow_jit": py_pol.allow_jit,
            "memory_limit_mb": py_pol.memory_limit_mb,
            "max_processes": py_pol.max_processes,
        }
        return py_pol, rs_pol

    def test_backend_policy_and_plan_parity_all_oses(self):
        for system in ("Linux", "Darwin", "Windows"):
            rs = self.call({"op": "resolve_backend", "system": system})
            self.assertTrue(rs["ok"], rs)
            self.assertEqual(rs["backend"], py_sandbox.resolve_sandbox_backend(system))
        self.assertFalse(self.call({"op": "resolve_backend", "system": "Plan9"})["ok"])

        for net, jit in ((True, True), (False, True), (True, False), (False, False)):
            py_pol, rs_pol = self._sample_policy(allow_network=net, allow_jit=jit)
            for system in ("Linux", "Darwin", "Windows"):
                py_plan = py_sandbox.sandbox_plan(py_pol, system=system)
                rs_res = self.call({"op": "sandbox_plan", "policy": rs_pol, "system": system})
                self.assertTrue(rs_res["ok"], rs_res)
                self.assertEqual(rs_res["plan"], py_plan)

            rs_ent = self.call(
                {"op": "macos_entitlements", "policy": rs_pol, "disable_library_validation": True}
            )
            self.assertEqual(
                rs_ent["entitlements"],
                py_sandbox.build_macos_entitlements(py_pol, disable_library_validation=True),
            )

        # SBPL escaping parity
        py_esc, rs_esc = self._sample_policy(
            read_only_paths=(r'/opt/a"b\c',), extra_rw=(r'/tmp/d"e\f',)
        )
        rs_prof = self.call({"op": "macos_profile", "policy": rs_esc})
        self.assertTrue(rs_prof["ok"], rs_prof)
        self.assertEqual(rs_prof["profile"], py_sandbox.build_macos_seatbelt_profile(py_esc))

        # wrap_macos_seatbelt_command parity
        rs_wrap = self.call(
            {
                "op": "wrap_macos_cmd",
                "command": ["/bin/echo", "hi"],
                "profile_path": "/tmp/app.sb",
            }
        )
        self.assertEqual(
            rs_wrap["command"],
            py_sandbox.wrap_macos_seatbelt_command(["/bin/echo", "hi"], "/tmp/app.sb"),
        )
        self.assertFalse(
            self.call({"op": "wrap_macos_cmd", "command": [], "profile_path": "/tmp/app.sb"})["ok"]
        )
        self.assertFalse(
            self.call(
                {"op": "wrap_macos_cmd", "command": ["/bin/echo"], "profile_path": "/tmp/bad\nsb"}
            )["ok"]
        )

    def test_prepare_sandbox_launch_json_and_sb_parity(self):
        py_pol, rs_pol = self._sample_policy(allow_network=False, allow_jit=True)
        with tempfile.TemporaryDirectory(prefix="shiraz-sb-parity-") as tmp:
            root = Path(tmp)
            for system in ("Linux", "Darwin", "Windows"):
                py_dir = root / f"py_{system}"
                rs_dir = root / f"rs_{system}"
                py_launch = py_sandbox.prepare_sandbox_launch(
                    py_pol, ["/bin/echo", "ok"], py_dir, system=system
                )
                rs_launch = self.call(
                    {
                        "op": "prepare_launch",
                        "policy": rs_pol,
                        "command": ["/bin/echo", "ok"],
                        "work_dir": str(rs_dir),
                        "system": system,
                        "sandbox_exec_path": (
                            "/usr/bin/sandbox-exec"
                            if system == "Darwin"
                            else str(self.sandbox_exec_bin)
                        ),
                    }
                )
                self.assertTrue(rs_launch["ok"], rs_launch)
                self.assertEqual(rs_launch["backend"], py_launch.backend)
                self.assertEqual(rs_launch["env_updates"], py_launch.env_updates)
                self.assertEqual(
                    Path(rs_launch["plan_path"]).read_text(encoding="utf-8"),
                    py_launch.plan_path.read_text(encoding="utf-8"),
                )
                if system == "Darwin":
                    self.assertIsNotNone(py_launch.profile_path)
                    self.assertEqual(
                        Path(rs_launch["profile_path"]).read_text(encoding="utf-8"),
                        py_launch.profile_path.read_text(encoding="utf-8"),
                    )
                    self.assertEqual(
                        rs_launch["command"],
                        [
                            "/usr/bin/sandbox-exec",
                            "-f",
                            rs_launch["profile_path"],
                            "/bin/echo",
                            "ok",
                        ],
                    )
                elif system == "Linux":
                    self.assertEqual(
                        rs_launch["command"],
                        [
                            str(self.sandbox_exec_bin),
                            rs_launch["plan_path"],
                            "--",
                            "/bin/echo",
                            "ok",
                        ],
                    )
                else:
                    self.assertEqual(rs_launch["command"], py_launch.command)

    def test_prepare_sandbox_launch_non_ascii_json_escaping_parity(self):
        py_pol = py_sandbox.SandboxPolicy(
            package_name="org.shiraz.unicode",
            data_dir="/tmp/d_café",
            cache_dir="/tmp/c_café",
            read_only_paths=("/opt/🚀/runtime",),
            extra_read_write_paths=("/tmp/د_extra", "/tmp/🚀_extra"),
            allow_network=False,
            allow_jit=True,
            memory_limit_mb=1024,
            max_processes=16,
        )
        rs_pol = {
            "package_name": py_pol.package_name,
            "data_dir": py_pol.data_dir,
            "cache_dir": py_pol.cache_dir,
            "read_only_paths": list(py_pol.read_only_paths),
            "extra_read_write_paths": list(py_pol.extra_read_write_paths),
            "allow_network": py_pol.allow_network,
            "allow_jit": py_pol.allow_jit,
            "memory_limit_mb": py_pol.memory_limit_mb,
            "max_processes": py_pol.max_processes,
        }
        with tempfile.TemporaryDirectory(prefix="shiraz-sb-utf8-") as tmp:
            root = Path(tmp)
            for system in ("Linux", "Darwin", "Windows"):
                py_dir = root / f"py_{system}"
                rs_dir = root / f"rs_{system}"
                py_launch = py_sandbox.prepare_sandbox_launch(
                    py_pol, ["/bin/echo", "ok"], py_dir, system=system
                )
                rs_launch = self.call(
                    {
                        "op": "prepare_launch",
                        "policy": rs_pol,
                        "command": ["/bin/echo", "ok"],
                        "work_dir": str(rs_dir),
                        "system": system,
                        "sandbox_exec_path": (
                            "/usr/bin/sandbox-exec"
                            if system == "Darwin"
                            else str(self.sandbox_exec_bin)
                        ),
                    }
                )
                self.assertTrue(rs_launch["ok"], rs_launch)
                rs_text = Path(rs_launch["plan_path"]).read_text(encoding="utf-8")
                py_text = py_launch.plan_path.read_text(encoding="utf-8")
                self.assertEqual(rs_text, py_text, system)
                self.assertIn(r"\u00e9", rs_text)
                self.assertIn(r"\ud83d\ude80", rs_text)
                self.assertIn(r"\u062f", rs_text)
                if system == "Darwin":
                    self.assertEqual(
                        Path(rs_launch["profile_path"]).read_text(encoding="utf-8"),
                        py_launch.profile_path.read_text(encoding="utf-8"),
                    )

    def test_sandbox_exec_exit_codes_2_126_127(self):
        # 2: CLI usage errors
        for args in ([], ["only_plan"], ["plan.json", "missing_sep", "/bin/true"]):
            r = subprocess.run([str(self.sandbox_exec_bin), *args], capture_output=True, text=True)
            self.assertEqual(r.returncode, 2, r.stderr)

        with tempfile.TemporaryDirectory(prefix="shiraz-sb-codes-") as tmp:
            root = Path(tmp)
            # 126: missing plan / invalid JSON / zero rlimit
            r_missing = subprocess.run(
                [str(self.sandbox_exec_bin), str(root / "missing.json"), "--", "/bin/true"],
                capture_output=True,
                text=True,
            )
            self.assertEqual(r_missing.returncode, 126)

            bad_plan = root / "bad.json"
            bad_plan.write_text('{"rlimit_as_bytes": 0}\n', encoding="utf-8")
            r_bad = subprocess.run(
                [str(self.sandbox_exec_bin), str(bad_plan), "--", "/bin/true"],
                capture_output=True,
                text=True,
            )
            self.assertEqual(r_bad.returncode, 126)

            # 127: execvp failure on nonexistent command
            ok_plan = root / "ok.json"
            ok_plan.write_text(
                json.dumps(
                    {
                        "read_only_paths": ["/usr", "/lib", "/lib64", "/bin", "/etc"],
                        "read_write_paths": [],
                    }
                ),
                encoding="utf-8",
            )
            r_enoent = subprocess.run(
                [str(self.sandbox_exec_bin), str(ok_plan), "--", "/nonexistent/shiraz_bin_404"],
                capture_output=True,
                text=True,
            )
            self.assertEqual(r_enoent.returncode, 127)

    @unittest.skipUnless(sys.platform == "linux", "Linux live sandbox enforcement test")
    def test_live_landlock_seccomp_rlimit_fd_and_python_crosscheck(self):
        rs_abi = self.call({"op": "landlock_abi"})["abi"]
        py_abi = py_sandbox_exec._landlock_abi_version(py_sandbox_exec._libc())
        self.assertEqual(rs_abi, py_abi)
        if rs_abi <= 0:
            self.skipTest("Kernel does not expose Landlock LSM")

        with tempfile.TemporaryDirectory(prefix="shiraz-sb-live-") as tmp:
            root = Path(tmp).resolve()
            data_dir = root / "data"
            cache_dir = root / "cache"
            ro_dir = root / "ro_dir"
            ro_file_dir = root / "ro_file_dir"
            outside_dir = root / "outside"
            for d in (data_dir, cache_dir, ro_dir, ro_file_dir, outside_dir):
                d.mkdir()
            (ro_dir / "dir_file.txt").write_text("from-ro-dir", encoding="utf-8")
            ro_single_file = ro_file_dir / "single.txt"
            ro_single_file.write_text("from-ro-file", encoding="utf-8")
            (outside_dir / "secret.txt").write_text("secret", encoding="utf-8")

            ro_paths = list(
                dict.fromkeys(
                    [
                        "/usr",
                        "/lib",
                        "/lib64",
                        "/bin",
                        "/etc",
                        "/proc",
                        "/dev",
                        sys.prefix,
                        sys.base_prefix,
                        sys.exec_prefix,
                        str(Path(sys.executable).parent),
                        str(Path(sys.executable).resolve().parent),
                        str(ro_dir),
                        str(ro_single_file),
                    ]
                )
            )
            if Path("/nix/store").is_dir():
                for nix_ro in ("/nix/store", "/run/opengl-driver", "/run/current-system"):
                    if Path(nix_ro).exists():
                        ro_paths.append(nix_ro)

            # Clamp rlimit_nproc to current hard limit so test works under any ulimit -u
            _, hard_nproc = resource.getrlimit(resource.RLIMIT_NPROC)
            target_nproc = 64 if hard_nproc == resource.RLIM_INFINITY else min(64, hard_nproc)
            target_as = 512 * 1024 * 1024

            plan_path = root / "plan.json"
            plan_data = {
                "backend": "landlock-seccomp",
                "no_new_privs": True,
                "read_only_paths": ro_paths,
                "read_write_paths": [str(data_dir), str(cache_dir)],
                "seccomp_deny_network": True,
                "rlimit_as_bytes": target_as,
                "rlimit_nproc": target_nproc,
            }
            plan_path.write_text(json.dumps(plan_data, indent=2, sort_keys=True) + "\n")

            parent_sock, child_sock = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            child_fd = child_sock.fileno()
            probe = f"""
import ctypes, errno, mmap, os, resource, socket, sys
from pathlib import Path

# 1. RW allowed in data_dir and cache_dir
Path({str(data_dir / 'ok.txt')!r}).write_text('ok-data', encoding='utf-8')
Path({str(cache_dir / 'ok.txt')!r}).write_text('ok-cache', encoding='utf-8')

# 2. RO directory & RO single file readable (tests _DIR_ONLY_ACCESS masking), not writable
assert Path({str(ro_dir / 'dir_file.txt')!r}).read_text() == 'from-ro-dir'
assert Path({str(ro_single_file)!r}).read_text() == 'from-ro-file'
try:
    Path({str(ro_dir / 'nope.txt')!r}).write_text('no')
    sys.exit(10)
except PermissionError:
    pass

# 3. Outside directory blocked for both read and write
for op in (
    lambda: Path({str(outside_dir / 'secret.txt')!r}).read_text(),
    lambda: Path({str(outside_dir / 'blocked.txt')!r}).write_text('no'),
):
    try:
        op()
        sys.exit(11)
    except PermissionError:
        pass

# 4. Seccomp: AF_INET / AF_INET6 / socketpair(AF_INET) -> ENETUNREACH; AF_UNIX allowed
for fam in (socket.AF_INET, socket.AF_INET6):
    try:
        s = socket.socket(fam, socket.SOCK_STREAM)
        s.close()
        sys.exit(12)
    except OSError as exc:
        if exc.errno != errno.ENETUNREACH:
            sys.exit(13)

try:
    s1, s2 = socket.socketpair(socket.AF_INET, socket.SOCK_STREAM)
    s1.close(); s2.close()
    sys.exit(14)
except OSError as exc:
    if exc.errno != errno.ENETUNREACH:
        sys.exit(15)

u1, u2 = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
u1.sendall(b'unix-ok')
assert u2.recv(16) == b'unix-ok'
u1.close(); u2.close()

# 5. Seccomp: io_uring_setup (425) -> EPERM
libc = ctypes.CDLL(None, use_errno=True)
libc.syscall.restype = ctypes.c_long
params = (ctypes.c_ubyte * 120)()
ctypes.set_errno(0)
rc = libc.syscall(ctypes.c_long(425), ctypes.c_uint(1), ctypes.byref(params))
assert rc == -1 and ctypes.get_errno() == errno.EPERM, (rc, ctypes.get_errno())

# 6. Inherited AF_UNIX FD preserved across exec
os.write({child_fd}, b'ping')
assert os.read({child_fd}, 16) == b'pong'

# 7. rlimits applied (if enforced)
if {target_as!r}:
    cur_as, _ = resource.getrlimit(resource.RLIMIT_AS)
    if os.environ.get('EXPECT_RLIMIT') == '1':
        assert cur_as == {target_as!r}, (cur_as, {target_as!r})
        try:
            m = mmap.mmap(-1, 600 * 1024 * 1024)
            m.close()
            sys.exit(16)
        except (OSError, MemoryError):
            pass
print('PROBE_OK')
"""

            # Run Rust shiraz-sandbox-exec with inherited FD + EXPECT_RLIMIT=1
            env_rs = dict(os.environ, EXPECT_RLIMIT="1")
            proc = subprocess.Popen(
                [str(self.sandbox_exec_bin), str(plan_path), "--", sys.executable, "-c", probe],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                pass_fds=(child_fd,),
                env=env_rs,
            )
            child_sock.close()
            msg = parent_sock.recv(16)
            self.assertEqual(msg, b"ping")
            parent_sock.sendall(b"pong")
            parent_sock.close()
            stdout, stderr = proc.communicate(timeout=15)
            self.assertEqual(proc.returncode, 0, f"stderr={stderr}\nstdout={stdout}")
            self.assertEqual(stdout.strip(), "PROBE_OK")
            self.assertEqual((data_dir / "ok.txt").read_text(), "ok-data")
            self.assertFalse((outside_dir / "blocked.txt").exists())

            # Cross-check same plan.json with Python sandbox_exec.py
            p2, c2 = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
            c2_fd = c2.fileno()
            probe_py = probe.replace(f"os.write({child_fd}", f"os.write({c2_fd}").replace(
                f"os.read({child_fd}", f"os.read({c2_fd}"
            )
            env_py = dict(os.environ, EXPECT_RLIMIT="0")
            py_proc = subprocess.Popen(
                [
                    sys.executable,
                    str(Path(py_sandbox_exec.__file__)),
                    str(plan_path),
                    "--",
                    sys.executable,
                    "-c",
                    probe_py,
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                pass_fds=(c2_fd,),
                env=env_py,
            )
            c2.close()
            self.assertEqual(p2.recv(16), b"ping")
            p2.sendall(b"pong")
            p2.close()
            py_out, py_err = py_proc.communicate(timeout=15)
            self.assertEqual(py_proc.returncode, 0, f"stderr={py_err}\nstdout={py_out}")
            self.assertEqual(py_out.strip(), stdout.strip())


if __name__ == "__main__":
    unittest.main()
