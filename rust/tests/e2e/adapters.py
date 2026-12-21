# SPDX-License-Identifier: GPL-3.0-only
"""Opaque-box drivers, mode adapters, decorators, and hygiene probes for E2E tests."""

from __future__ import annotations

import ast
import atexit
import ctypes
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from typing import Any, Callable, Dict, List, Mapping, Optional, Sequence, Tuple, Union

SHIRAZ_ROOT = Path(__file__).resolve().parents[3]
RUST_ROOT = SHIRAZ_ROOT / 'rust'
E2E_DIR = Path(__file__).resolve().parent
SRC_DIR = SHIRAZ_ROOT / 'src'
PY_TESTS_DIR = SHIRAZ_ROOT / 'tests'
SCRIPTS_DIR = SHIRAZ_ROOT / 'scripts'

VALID_MODES = ('python', 'rust', 'parity', 'dry-run')
_ACTIVE_MODE: str = os.environ.get('SHIRAZ_E2E_MODE', 'python').strip().lower() or 'python'

_CRATE_VERIFY_CACHE: Dict[str, Optional[str]] = {}
_PARITY_SCRIPT_CACHE: Dict[str, Optional[str]] = {}
_WIRE_PARITY_PROC: Optional[subprocess.Popen[str]] = None

_CARGO_RESULT_RE = re.compile(
    r'^test result:\s+(ok|FAILED)\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored;',
    re.MULTILINE,
)

_CRATE_PARITY_SCRIPTS: Dict[str, str] = {
    'shiraz-types': 'part1_core_wire.py',
    'shiraz-wire': 'part1_core_wire.py',
    'shiraz-platform': 'part1_wire_platform.py',
    'shiraz-apk': 'part2_apk_parity.py',
    'shiraz-aot': 'part2_aot_desktop_parity.py',
    'shiraz-desktop': 'part2_aot_desktop_parity.py',
    'shiraz-sandbox': 'part3_sandbox_parity.py',
    'shiraz-registry': 'part4_registry_parity.py',
    'shiraz-art': 'part5_runtime_parity.py',
    'shiraz-session': 'part5_runtime_parity.py',
    'shiraz-daemon': 'part6_daemon_cli_parity.py',
    'shiraz-cli': 'part6_daemon_cli_parity.py',
    'shiraz-broker': 'part7_broker_parity.py',
}

_MODE_ADAPTER_METHODS = frozenset(
    {
        'run_cli',
        'popen_cli',
        'run_sandbox_exec',
        'start_daemon',
        'require_rust_crate_verified',
        'call_wire_parity',
    }
)

_SUT_EVIDENCE_MODULES = frozenset(
    {
        'shiraz',
        'darwin_cache_mapping_catalog',
    }
)


def ensure_python_path() -> None:
    """Ensure Shiraz Python source, tests, and scripts are importable."""
    for entry in (str(SRC_DIR), str(PY_TESTS_DIR), str(SCRIPTS_DIR)):
        if entry not in sys.path:
            sys.path.insert(0, entry)


def get_active_mode() -> str:
    return _ACTIVE_MODE


def set_active_mode(mode: str) -> str:
    global _ACTIVE_MODE
    normalized = mode.strip().lower()
    if normalized not in VALID_MODES:
        raise ValueError(f'Unsupported E2E mode {mode!r}; expected one of {VALID_MODES}')
    _ACTIVE_MODE = normalized
    os.environ['SHIRAZ_E2E_MODE'] = normalized
    return _ACTIVE_MODE


def modes_for_active_mode() -> Tuple[str, ...]:
    """Return concrete execution modes required by the active E2E mode."""
    mode = get_active_mode()
    if mode in ('python', 'dry-run'):
        return ('python',)
    if mode == 'rust':
        return ('rust',)
    if mode == 'parity':
        return ('python', 'rust')
    raise ValueError(f'Unsupported active mode: {mode!r}')


def tier(level: int) -> Callable[[Any], Any]:
    """Tag a TestCase class or test method with an E2E tier (1..4)."""
    if level not in (1, 2, 3, 4):
        raise ValueError(f'Tier must be 1..4, got {level!r}')

    def decorator(obj: Any) -> Any:
        obj._e2e_tier = level
        return obj

    return decorator


def feature(number: int) -> Callable[[Any], Any]:
    """Tag a TestCase class or test method with a PROJECT.md Feature # (1..30)."""
    if not 1 <= number <= 30:
        raise ValueError(f'Feature number must be 1..30, got {number!r}')

    def decorator(obj: Any) -> Any:
        obj._e2e_feature = number
        return obj

    return decorator


def get_test_tags(test_case: Any) -> Tuple[Optional[int], Optional[int]]:
    """Return (tier, feature) metadata for a unittest.TestCase instance."""
    method_name = getattr(test_case, '_testMethodName', None)
    method = getattr(test_case, method_name, None) if method_name else None
    t = getattr(method, '_e2e_tier', None)
    if t is None:
        t = getattr(type(test_case), '_e2e_tier', None)
    f = getattr(method, '_e2e_feature', None)
    if f is None:
        f = getattr(type(test_case), '_e2e_feature', None)
    return t, f


@dataclass(frozen=True)
class CliResult:
    returncode: int
    stdout: str
    stderr: str
    elapsed_ms: float
    argv: Tuple[str, ...]
    mode: str


def rust_profile() -> str:
    """Return active Rust Cargo build profile ('debug' or 'release')."""
    return os.environ.get('SHIRAZ_RUST_PROFILE', 'debug').strip().lower() or 'debug'


def rust_target_dir() -> Path:
    """Resolve paths the same way as Cargo launched from the Rust workspace."""
    return RUST_ROOT / (os.environ.get('CARGO_TARGET_DIR') or 'target')


def rust_binary_path(name: str) -> Path:
    """Return expected path to a compiled Rust debug (or release) binary."""
    return rust_target_dir() / rust_profile() / name


def rust_binaries_available() -> bool:
    return all(
        rust_binary_path(n).is_file()
        for n in ('shiraz-cli', 'shiraz-daemon', 'shiraz-sandbox-exec')
    )


def require_rust_crate_verified(*crate_names: str) -> None:
    """Verify Rust crates via `cargo test --locked` (and parity script in `parity` mode)."""
    active = get_active_mode()
    if active not in ('rust', 'parity'):
        return

    for crate in crate_names:
        if crate in _CRATE_VERIFY_CACHE:
            cached = _CRATE_VERIFY_CACHE[crate]
            if cached is not None:
                raise AssertionError(cached)
        else:
            proc = subprocess.run(
                ['cargo', 'test', '-p', crate, '--locked'],
                cwd=str(RUST_ROOT),
                capture_output=True,
                text=True,
                timeout=180.0,
            )
            matches = list(_CARGO_RESULT_RE.finditer(proc.stdout))
            total_passed = sum(int(m.group(2)) for m in matches)
            total_failed = sum(int(m.group(3)) for m in matches)
            any_failed = any(m.group(1) != 'ok' for m in matches)
            err: Optional[str] = None
            if proc.returncode != 0:
                # libtest prints failing assertions on stdout. Cargo's stderr
                # alone reports only which test binary to run again.
                tail = '\n'.join((proc.stdout.strip()[-1800:], proc.stderr.strip()[-600:]))
                err = f'cargo test -p {crate} --locked failed (rc={proc.returncode}): {tail}'
            elif not matches:
                err = f'cargo test -p {crate} --locked emitted no test result lines'
            elif any_failed or total_failed > 0:
                err = f'cargo test -p {crate} --locked had {total_failed} failing test(s)'
            elif total_passed == 0:
                err = f'Rust crate {crate} has 0 passing tests (M1 stub / unimplemented)'
            _CRATE_VERIFY_CACHE[crate] = err
            if err is not None:
                raise AssertionError(err)

        if active == 'parity':
            script_name = _CRATE_PARITY_SCRIPTS.get(crate)
            if script_name:
                script_path = RUST_ROOT / 'tests' / 'parity' / script_name
                if script_path.is_file():
                    body = script_path.read_text(encoding='utf-8', errors='replace')
                    if 'Dummy parity test placeholder' not in body:
                        if script_name in _PARITY_SCRIPT_CACHE:
                            perr = _PARITY_SCRIPT_CACHE[script_name]
                            if perr is not None:
                                raise AssertionError(perr)
                        else:
                            p_proc = subprocess.run(
                                [sys.executable, str(script_path)],
                                cwd=str(RUST_ROOT),
                                capture_output=True,
                                text=True,
                                timeout=180.0,
                            )
                            perr = None
                            if p_proc.returncode != 0:
                                tail = (p_proc.stderr or p_proc.stdout).strip()[-1000:]
                                perr = (
                                    f'Parity script {script_name} failed '
                                    f'(rc={p_proc.returncode}): {tail}'
                                )
                            _PARITY_SCRIPT_CACHE[script_name] = perr
                            if perr is not None:
                                raise AssertionError(perr)


def _close_wire_parity() -> None:
    global _WIRE_PARITY_PROC
    proc = _WIRE_PARITY_PROC
    _WIRE_PARITY_PROC = None
    if proc is None:
        return
    try:
        if proc.stdin:
            proc.stdin.close()
        proc.wait(timeout=3.0)
    except Exception:
        try:
            proc.kill()
            proc.wait(timeout=2.0)
        except Exception:
            pass
    for stream in (proc.stdout, proc.stderr):
        if stream is not None:
            try:
                stream.close()
            except OSError:
                pass


atexit.register(_close_wire_parity)


def _ensure_wire_parity_proc() -> subprocess.Popen[str]:
    global _WIRE_PARITY_PROC
    if _WIRE_PARITY_PROC is not None and _WIRE_PARITY_PROC.poll() is None:
        return _WIRE_PARITY_PROC
    build = subprocess.run(
        [
            'cargo',
            'build',
            '--manifest-path',
            str(RUST_ROOT / 'Cargo.toml'),
            '-p',
            'shiraz-wire',
            '--example',
            'wire_parity',
        ],
        cwd=str(RUST_ROOT),
        capture_output=True,
        text=True,
        timeout=180.0,
    )
    if build.returncode != 0:
        raise RuntimeError(f'Failed to build wire_parity example:\n{build.stderr}')
    target_dir = rust_target_dir()
    exe_name = 'wire_parity.exe' if os.name == 'nt' else 'wire_parity'
    exe = target_dir / 'debug' / 'examples' / exe_name
    if not exe.is_file():
        raise FileNotFoundError(f'Missing wire_parity binary at {exe}')
    _WIRE_PARITY_PROC = subprocess.Popen(
        [str(exe)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        cwd=str(RUST_ROOT),
    )
    return _WIRE_PARITY_PROC


def call_wire_parity(payload: Mapping[str, Any]) -> Dict[str, Any]:
    """Send a JSON parity request to `shiraz-wire` `wire_parity` example."""
    proc = _ensure_wire_parity_proc()
    assert proc.stdin is not None and proc.stdout is not None
    proc.stdin.write(json.dumps(dict(payload), allow_nan=False) + '\n')
    proc.stdin.flush()
    line = proc.stdout.readline()
    if not line:
        err = proc.stderr.read() if proc.stderr else ''
        _close_wire_parity()
        raise RuntimeError(f'wire_parity exited prematurely: {err}')
    return json.loads(line)


def _python_subprocess_env(env: Optional[Mapping[str, str]] = None) -> Dict[str, str]:
    merged = dict(os.environ if env is None else env)
    pp = merged.get('PYTHONPATH', '')
    parts = [p for p in pp.split(os.pathsep) if p]
    for needed in (str(SRC_DIR), str(PY_TESTS_DIR)):
        if needed not in parts:
            parts.insert(0, needed)
    merged['PYTHONPATH'] = os.pathsep.join(parts)
    merged.setdefault('SHIRAZ_HOME', str(SHIRAZ_ROOT))
    return merged


def _run_cli_single(
    args: Sequence[str],
    *,
    mode: str,
    argv0_name: str = 'shiraz',
    env: Optional[Mapping[str, str]] = None,
    cwd: Optional[Union[str, Path]] = None,
    timeout: float = 30.0,
) -> CliResult:
    arg_list = [str(a) for a in args]
    if mode == 'python':
        run_env = _python_subprocess_env(env)
        if argv0_name == 'shiraz':
            cmd = [sys.executable, '-m', 'shiraz', *arg_list]
        else:
            bin_script = SHIRAZ_ROOT / 'bin' / argv0_name
            if not bin_script.is_file():
                raise FileNotFoundError(f'Missing Shiraz wrapper script: {bin_script}')
            cmd = [str(bin_script), *arg_list]
        t0 = time.perf_counter()
        proc = subprocess.run(
            cmd,
            env=run_env,
            cwd=str(cwd or SHIRAZ_ROOT),
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        elapsed = (time.perf_counter() - t0) * 1000.0
        return CliResult(
            returncode=proc.returncode,
            stdout=proc.stdout,
            stderr=proc.stderr,
            elapsed_ms=elapsed,
            argv=tuple(cmd),
            mode='python',
        )

    if mode == 'rust':
        run_env = dict(os.environ if env is None else env)
        if argv0_name == 'shiraz-daemon':
            target_bin = rust_binary_path('shiraz-daemon')
        elif argv0_name == 'shiraz' and arg_list and arg_list[0] == 'daemon':
            target_bin = rust_binary_path('shiraz-daemon')
            arg_list = arg_list[1:]
        else:
            target_bin = rust_binary_path('shiraz-cli')
        if not target_bin.is_file():
            raise FileNotFoundError(f'Compiled Rust binary missing: {target_bin}')
        with tempfile.TemporaryDirectory(prefix='shiraz-argv0-') as tmpdir:
            link_path = Path(tmpdir) / argv0_name
            link_path.symlink_to(target_bin)
            cmd = [str(link_path), *arg_list]
            t0 = time.perf_counter()
            proc = subprocess.run(
                cmd,
                env=run_env,
                cwd=str(cwd or SHIRAZ_ROOT),
                capture_output=True,
                text=True,
                timeout=timeout,
            )
            elapsed = (time.perf_counter() - t0) * 1000.0
        return CliResult(
            returncode=proc.returncode,
            stdout=proc.stdout,
            stderr=proc.stderr,
            elapsed_ms=elapsed,
            argv=tuple(cmd),
            mode='rust',
        )

    raise ValueError(f'Invalid single CLI mode: {mode!r}')


def _compare_cli_parity(
    arg_list: Sequence[str],
    argv0_name: str,
    py_res: CliResult,
    rs_res: CliResult,
    compare_stdout: str,
) -> None:
    if py_res.returncode != rs_res.returncode:
        raise AssertionError(
            f'CLI parity returncode mismatch for {argv0_name} {list(arg_list)}: '
            f'python={py_res.returncode} rust={rs_res.returncode}\n'
            f'py_stderr={py_res.stderr!r}\nrs_stderr={rs_res.stderr!r}'
        )
    if py_res.returncode != 0:
        if not py_res.stderr.strip() or not rs_res.stderr.strip():
            raise AssertionError(
                f'CLI parity expected non-empty stderr on rc={py_res.returncode}: '
                f'py={py_res.stderr!r} rs={rs_res.stderr!r}'
            )
        return

    mode = compare_stdout
    if mode == 'none':
        return
    if mode == 'auto':
        sub = arg_list[0] if arg_list else ''
        if '--help' in arg_list or '-h' in arg_list:
            mode = 'nonempty'
        elif sub in ('inspect', 'label', 'icon', 'list-apps'):
            mode = 'json'
        elif argv0_name == 'shiraz-ctl' and sub in ('stop-all', 'shutdown'):
            mode = 'json'
        elif sub == 'ctl' and len(arg_list) > 1 and arg_list[1] in ('stop-all', 'shutdown'):
            mode = 'json'
        elif sub in ('uninstall-app', 'uninstall-desktop', 'install-desktop'):
            mode = 'json_keys'
        elif argv0_name == 'shiraz-ctl' and sub in (
            'status',
            'refresh',
            'autostart-on',
            'autostart-off',
        ):
            mode = 'json_keys'
        elif (
            sub == 'ctl'
            and len(arg_list) > 1
            and arg_list[1]
            in (
                'status',
                'refresh',
                'autostart-on',
                'autostart-off',
            )
        ):
            mode = 'json_keys'
        elif sub in ('metadata', '--version'):
            mode = 'text'
        elif sub == 'job-service-unit':
            mode = 'unit'
        else:
            mode = 'nonempty'

    if mode == 'nonempty':
        if not py_res.stdout.strip() or not rs_res.stdout.strip():
            raise AssertionError(f'CLI parity expected non-empty stdout for {arg_list}')
    elif mode == 'text':
        if py_res.stdout != rs_res.stdout:
            raise AssertionError(
                f'CLI parity stdout text mismatch:\npy={py_res.stdout!r}\nrs={rs_res.stdout!r}'
            )
    elif mode == 'unit':
        for marker in ('[Unit]', '[Service]', 'serve-jobs'):
            if (marker in py_res.stdout) != (marker in rs_res.stdout):
                raise AssertionError(f'CLI parity unit mismatch on {marker!r}')
    elif mode == 'json':
        py_obj = json.loads(py_res.stdout)
        rs_obj = json.loads(rs_res.stdout)
        if py_obj != rs_obj:
            raise AssertionError(f'CLI parity JSON mismatch:\npy={py_obj!r}\nrs={rs_obj!r}')
    elif mode == 'json_keys':
        py_obj = json.loads(py_res.stdout)
        rs_obj = json.loads(rs_res.stdout)
        if set(py_obj.keys()) != set(rs_obj.keys()):
            raise AssertionError(
                f'CLI parity JSON keys mismatch: py={sorted(py_obj)} rs={sorted(rs_obj)}'
            )
        for key in ('ok', 'package', 'retired'):
            if key in py_obj and py_obj[key] != rs_obj[key]:
                raise AssertionError(
                    f'CLI parity key {key!r} mismatch: py={py_obj[key]!r} rs={rs_obj[key]!r}'
                )
    else:
        raise ValueError(f'Unsupported compare_stdout mode: {compare_stdout!r}')


def run_cli(
    args: Sequence[str],
    *,
    argv0_name: str = 'shiraz',
    env: Optional[Mapping[str, str]] = None,
    cwd: Optional[Union[str, Path]] = None,
    timeout: float = 30.0,
    mode: Optional[str] = None,
    parity_py_env: Optional[Mapping[str, str]] = None,
    parity_py_args: Optional[Sequence[str]] = None,
    compare_stdout: str = 'auto',
) -> CliResult:
    """Execute Shiraz CLI in the active mode (`python`, `rust`, or `parity`)."""
    effective = get_active_mode() if mode is None else mode
    if effective == 'dry-run':
        effective = 'python'
    if effective == 'parity':
        py_args = parity_py_args if parity_py_args is not None else args
        py_env = parity_py_env if parity_py_env is not None else env
        py_res = _run_cli_single(
            py_args, mode='python', argv0_name=argv0_name, env=py_env, cwd=cwd, timeout=timeout
        )
        rs_res = _run_cli_single(
            args, mode='rust', argv0_name=argv0_name, env=env, cwd=cwd, timeout=timeout
        )
        _compare_cli_parity(list(args), argv0_name, py_res, rs_res, compare_stdout)
        return rs_res
    return _run_cli_single(
        args, mode=effective, argv0_name=argv0_name, env=env, cwd=cwd, timeout=timeout
    )


class _DualStdin:
    def __init__(self, py_in: Any, rs_in: Any) -> None:
        self._py = py_in
        self._rs = rs_in

    def write(self, data: str) -> int:
        self._py.write(data)
        return self._rs.write(data)

    def flush(self) -> None:
        self._py.flush()
        self._rs.flush()

    def close(self) -> None:
        for stream in (self._py, self._rs):
            try:
                stream.close()
            except OSError:
                pass


class _DualStdout:
    def __init__(self, py_out: Any, rs_out: Any) -> None:
        self._py = py_out
        self._rs = rs_out

    def readline(self) -> str:
        py_line = self._py.readline()
        rs_line = self._rs.readline()
        if bool(py_line) != bool(rs_line):
            raise AssertionError(f'popen_cli EOF mismatch: py={py_line!r} rs={rs_line!r}')
        if not rs_line:
            return rs_line
        py_obj = json.loads(py_line)
        rs_obj = json.loads(rs_line)
        if set(py_obj.keys()) != set(rs_obj.keys()):
            raise AssertionError(
                f'popen_cli JSON keys mismatch: py={sorted(py_obj)} rs={sorted(rs_obj)}'
            )
        for key in ('ok', 'ready', 'protocol', 'found'):
            if key in py_obj and py_obj[key] != rs_obj[key]:
                raise AssertionError(
                    f'popen_cli key {key!r} mismatch: py={py_obj[key]!r} rs={rs_obj[key]!r}'
                )
        if isinstance(py_obj.get('identity'), dict) and isinstance(rs_obj.get('identity'), dict):
            if py_obj['identity'].get('uid') != rs_obj['identity'].get('uid'):
                raise AssertionError('popen_cli identity uid mismatch')
        return rs_line

    def close(self) -> None:
        for stream in (self._py, self._rs):
            try:
                stream.close()
            except OSError:
                pass


class CliProcess:
    """Managed single-mode interactive Shiraz CLI child process."""

    def __init__(
        self,
        proc: subprocess.Popen[str],
        tmpdir: Optional[tempfile.TemporaryDirectory[str]] = None,
    ) -> None:
        self._proc = proc
        self._tmpdir = tmpdir
        self.stdin = proc.stdin
        self.stdout = proc.stdout
        self.stderr = proc.stderr

    def poll(self) -> Optional[int]:
        return self._proc.poll()

    def wait(self, timeout: Optional[float] = None) -> int:
        return self._proc.wait(timeout=timeout)

    def kill(self) -> None:
        self._proc.kill()

    def close(self) -> None:
        if self._proc.poll() is None:
            self._proc.kill()
            try:
                self._proc.wait(timeout=2.0)
            except subprocess.TimeoutExpired:
                pass
        for stream in (self._proc.stdin, self._proc.stdout, self._proc.stderr):
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass
        if self._tmpdir is not None:
            self._tmpdir.cleanup()
            self._tmpdir = None

    def __enter__(self) -> 'CliProcess':
        return self

    def __exit__(self, *_: object) -> None:
        self.close()


class ParityCliProcess:
    """Dual Python+Rust interactive Shiraz CLI process verifying line-by-line JSON parity."""

    def __init__(
        self,
        py_proc: CliProcess,
        rs_proc: CliProcess,
        shadow_tmp: Optional[tempfile.TemporaryDirectory[str]] = None,
    ) -> None:
        self._py = py_proc
        self._rs = rs_proc
        self._shadow_tmp = shadow_tmp
        self.stdin = _DualStdin(py_proc.stdin, rs_proc.stdin)
        self.stdout = _DualStdout(py_proc.stdout, rs_proc.stdout)
        self.stderr = rs_proc.stderr

    def poll(self) -> Optional[int]:
        return self._rs.poll()

    def wait(self, timeout: Optional[float] = None) -> int:
        py_rc = self._py.wait(timeout=timeout)
        rs_rc = self._rs.wait(timeout=timeout)
        if py_rc != rs_rc:
            raise AssertionError(f'popen_cli exit mismatch: py={py_rc} rs={rs_rc}')
        return rs_rc

    def kill(self) -> None:
        self._py.kill()
        self._rs.kill()

    def close(self) -> None:
        self._py.close()
        self._rs.close()
        if self._shadow_tmp is not None:
            self._shadow_tmp.cleanup()
            self._shadow_tmp = None

    def __enter__(self) -> 'ParityCliProcess':
        return self

    def __exit__(self, *_: object) -> None:
        self.close()


def _popen_cli_single(
    args: Sequence[str],
    *,
    mode: str,
    argv0_name: str,
    env: Optional[Mapping[str, str]],
    cwd: Optional[Union[str, Path]],
) -> CliProcess:
    arg_list = [str(a) for a in args]
    if mode == 'python':
        run_env = _python_subprocess_env(env)
        if argv0_name == 'shiraz':
            cmd = [sys.executable, '-m', 'shiraz', *arg_list]
        else:
            bin_script = SHIRAZ_ROOT / 'bin' / argv0_name
            if not bin_script.is_file():
                raise FileNotFoundError(f'Missing Shiraz wrapper script: {bin_script}')
            cmd = [str(bin_script), *arg_list]
        proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=run_env,
            cwd=str(cwd or SHIRAZ_ROOT),
            text=True,
        )
        return CliProcess(proc)

    if mode == 'rust':
        run_env = dict(os.environ if env is None else env)
        target_bin = (
            rust_binary_path('shiraz-daemon')
            if argv0_name == 'shiraz-daemon'
            else rust_binary_path('shiraz-cli')
        )
        if not target_bin.is_file():
            raise FileNotFoundError(f'Compiled Rust binary missing: {target_bin}')
        tmpdir = tempfile.TemporaryDirectory(prefix='shiraz-popen-argv0-')
        link_path = Path(tmpdir.name) / argv0_name
        link_path.symlink_to(target_bin)
        proc = subprocess.Popen(
            [str(link_path), *arg_list],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=run_env,
            cwd=str(cwd or SHIRAZ_ROOT),
            text=True,
        )
        return CliProcess(proc, tmpdir=tmpdir)

    raise ValueError(f'Invalid single CLI mode: {mode!r}')


def _clone_registry_arg(args: Sequence[str], shadow_dir: Path) -> List[str]:
    out = [str(a) for a in args]
    for idx, val in enumerate(out):
        if val == '--registry' and idx + 1 < len(out):
            src = Path(out[idx + 1])
            dst = shadow_dir / 'reg'
            if src.is_dir():
                shutil.copytree(src, dst)
            out[idx + 1] = str(dst)
            break
    return out


def popen_cli(
    args: Sequence[str],
    *,
    argv0_name: str = 'shiraz',
    env: Optional[Mapping[str, str]] = None,
    cwd: Optional[Union[str, Path]] = None,
    mode: Optional[str] = None,
) -> Union[CliProcess, ParityCliProcess]:
    """Start an interactive Shiraz CLI child process in `python`, `rust`, or `parity` mode."""
    effective = get_active_mode() if mode is None else mode
    if effective == 'dry-run':
        effective = 'python'
    if effective == 'parity':
        shadow = tempfile.TemporaryDirectory(prefix='shiraz-popen-py-')
        py_args = _clone_registry_arg(args, Path(shadow.name))
        py_proc = _popen_cli_single(py_args, mode='python', argv0_name=argv0_name, env=env, cwd=cwd)
        try:
            rs_proc = _popen_cli_single(args, mode='rust', argv0_name=argv0_name, env=env, cwd=cwd)
        except BaseException:
            py_proc.close()
            shadow.cleanup()
            raise
        return ParityCliProcess(py_proc, rs_proc, shadow_tmp=shadow)
    return _popen_cli_single(args, mode=effective, argv0_name=argv0_name, env=env, cwd=cwd)


def run_sandbox_exec(
    plan_path: Union[str, Path],
    cmd: Sequence[str],
    *,
    env: Optional[Mapping[str, str]] = None,
    pass_fds: Sequence[int] = (),
    timeout: float = 15.0,
    mode: Optional[str] = None,
    include_separator: bool = True,
    allow_execvp_py_rc1: bool = False,
) -> CliResult:
    """Invoke `shiraz-sandbox-exec <plan.json> [--] <cmd...>` (or Python `sandbox_exec`)."""
    effective = get_active_mode() if mode is None else mode
    if effective == 'dry-run':
        effective = 'python'

    def invoke(single_mode: str) -> CliResult:
        sep = ['--'] if include_separator else []
        if single_mode == 'rust':
            exe = rust_binary_path('shiraz-sandbox-exec')
            if not exe.is_file():
                raise FileNotFoundError(f'Missing Rust binary: {exe}')
            full_cmd = [str(exe), str(plan_path), *sep, *[str(c) for c in cmd]]
            run_env = dict(os.environ if env is None else env)
            pp_parts = [p for p in run_env.get('PYTHONPATH', '').split(os.pathsep) if p]
            if str(SRC_DIR) not in pp_parts:
                pp_parts.insert(0, str(SRC_DIR))
            run_env['PYTHONPATH'] = os.pathsep.join(pp_parts)
        else:
            full_cmd = [
                sys.executable,
                '-m',
                'shiraz.sandbox_exec',
                str(plan_path),
                *sep,
                *[str(c) for c in cmd],
            ]
            run_env = _python_subprocess_env(env)
        t0 = time.perf_counter()
        proc = subprocess.run(
            full_cmd,
            env=run_env,
            pass_fds=tuple(pass_fds),
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        elapsed = (time.perf_counter() - t0) * 1000.0
        return CliResult(
            returncode=proc.returncode,
            stdout=proc.stdout,
            stderr=proc.stderr,
            elapsed_ms=elapsed,
            argv=tuple(full_cmd),
            mode=single_mode,
        )

    if effective == 'parity':
        py_res = invoke('python')
        rs_res = invoke('rust')
        execvp_py_rc1 = (
            allow_execvp_py_rc1
            and py_res.returncode == 1
            and 'FileNotFoundError' in py_res.stderr
            and rs_res.returncode == 127
        )
        if py_res.returncode != rs_res.returncode and not execvp_py_rc1:
            raise AssertionError(
                f'sandbox_exec parity mismatch: py={py_res.returncode} rs={rs_res.returncode}\n'
                f'py_stderr={py_res.stderr!r}\nrs_stderr={rs_res.stderr!r}'
            )
        if py_res.returncode == 0:
            if py_res.stdout != rs_res.stdout:
                raise AssertionError(
                    f'sandbox_exec stdout parity mismatch:\n'
                    f'py={py_res.stdout!r}\nrs={rs_res.stdout!r}'
                )
        else:
            if not py_res.stderr.strip() or not rs_res.stderr.strip():
                raise AssertionError('sandbox_exec parity expected non-empty stderr on failure')
        return rs_res
    return invoke(effective)


def ctl_socket_request(
    sock_path: Union[str, Path], payload: Mapping[str, Any], *, timeout: float = 10.0
) -> Dict[str, Any]:
    """Send a single NDJSON command over daemon control.sock and parse the JSON reply."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(timeout)
        sock.connect(str(sock_path))
        sock.sendall((json.dumps(payload, separators=(',', ':')) + '\n').encode('utf-8'))
        buf = bytearray()
        while b'\n' not in buf and len(buf) < 2 * 1024 * 1024:
            chunk = sock.recv(8192)
            if not chunk:
                break
            buf.extend(chunk)
    line = bytes(buf).split(b'\n', 1)[0].decode('utf-8')
    return json.loads(line)


class DaemonHandle:
    """Managed isolated `shiraz-daemon` child process for opaque-box IPC tests."""

    def __init__(
        self,
        proc: subprocess.Popen[str],
        runtime_dir: Path,
        mode: str,
    ) -> None:
        self.proc = proc
        self.runtime_dir = runtime_dir
        self.mode = mode
        self.sock_path = runtime_dir / 'shiraz' / 'control.sock'
        self.status_path = runtime_dir / 'shiraz' / 'status.json'

    def wait_ready(self, timeout: float = 15.0) -> Dict[str, Any]:
        deadline = time.monotonic() + timeout
        last_err: Optional[Exception] = None
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                stderr = self.proc.stderr.read() if self.proc.stderr else ''
                raise RuntimeError(f'shiraz-daemon exited early ({self.proc.returncode}): {stderr}')
            if self.sock_path.exists():
                try:
                    resp = self.request({'cmd': 'status'}, timeout=2.0)
                    if resp.get('ok'):
                        return resp
                except (OSError, ValueError) as exc:
                    last_err = exc
            time.sleep(0.05)
        raise TimeoutError(f'Timed out waiting for daemon at {self.sock_path}: {last_err}')

    def request(self, payload: Mapping[str, Any], *, timeout: float = 10.0) -> Dict[str, Any]:
        return ctl_socket_request(self.sock_path, payload, timeout=timeout)

    def read_status_json(self) -> Dict[str, Any]:
        return json.loads(self.status_path.read_text(encoding='utf-8'))

    def stop(self, timeout: float = 5.0) -> int:
        if self.proc.poll() is None:
            try:
                if self.sock_path.exists():
                    self.request({'cmd': 'shutdown'}, timeout=2.0)
            except (OSError, ValueError):
                pass
            try:
                self.proc.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=2.0)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait(timeout=2.0)
        for stream in (self.proc.stdout, self.proc.stderr):
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass
        return self.proc.returncode if self.proc.returncode is not None else -1

    def __enter__(self) -> 'DaemonHandle':
        return self

    def __exit__(self, *_: object) -> None:
        self.stop()


class ParityDaemonHandle:
    """Managed Python+Rust daemon pair verifying IPC and status.json parity."""

    def __init__(
        self,
        py_handle: DaemonHandle,
        rs_handle: DaemonHandle,
        py_env: Dict[str, str],
        py_reg_dir: Optional[Path],
        py_root: tempfile.TemporaryDirectory[str],
    ) -> None:
        self.py_handle = py_handle
        self.rs_handle = rs_handle
        self.py_env = py_env
        self.py_reg_dir = py_reg_dir
        self._py_root = py_root
        self.proc = rs_handle.proc
        self.runtime_dir = rs_handle.runtime_dir
        self.mode = 'parity'
        self.sock_path = rs_handle.sock_path
        self.status_path = rs_handle.status_path
        self._stopped: bool = False
        self._cached_py_status: Optional[Dict[str, Any]] = None

    def request(self, payload: Mapping[str, Any], *, timeout: float = 10.0) -> Dict[str, Any]:
        py_resp = self.py_handle.request(payload, timeout=timeout)
        rs_resp = self.rs_handle.request(payload, timeout=timeout)
        if py_resp.get('ok') != rs_resp.get('ok'):
            raise AssertionError(
                f'Daemon parity ok mismatch for {payload}: py={py_resp!r} rs={rs_resp!r}'
            )
        if ('error' in py_resp) != ('error' in rs_resp):
            raise AssertionError(
                f'Daemon parity error field mismatch: py={py_resp!r} rs={rs_resp!r}'
            )
        if set(py_resp.keys()) != set(rs_resp.keys()):
            raise AssertionError(
                f'Daemon parity keys mismatch for {payload}: '
                f'py={sorted(py_resp)} rs={sorted(rs_resp)}'
            )
        for key in ('stopped', 'shutting_down'):
            if key in py_resp or key in rs_resp:
                if py_resp.get(key) != rs_resp.get(key):
                    raise AssertionError(
                        f'Daemon parity {key!r} mismatch: py={py_resp!r} rs={rs_resp!r}'
                    )
        if 'status' in py_resp:
            if not isinstance(py_resp['status'], dict) or not isinstance(rs_resp['status'], dict):
                raise AssertionError(
                    f'Daemon parity status type mismatch: py={py_resp!r} rs={rs_resp!r}'
                )
            if set(py_resp['status'].keys()) != set(rs_resp['status'].keys()):
                raise AssertionError('Daemon parity status keys mismatch')
        if 'uninstalled' in py_resp:
            if not isinstance(py_resp['uninstalled'], dict) or not isinstance(
                rs_resp['uninstalled'], dict
            ):
                raise AssertionError(
                    f'Daemon parity uninstalled type mismatch: py={py_resp!r} rs={rs_resp!r}'
                )
            if py_resp['uninstalled'].get('retired') != rs_resp['uninstalled'].get('retired'):
                raise AssertionError('Daemon parity uninstalled retired mismatch')
        return rs_resp

    def read_status_json(self) -> Dict[str, Any]:
        rs_st = self.rs_handle.read_status_json()
        if self.py_handle.status_path.is_file():
            py_st: Optional[Dict[str, Any]] = self.py_handle.read_status_json()
        elif self._stopped:
            py_st = self._cached_py_status
        else:
            py_st = None
        if self._stopped and py_st is None:
            raise AssertionError('status.json parity mismatch: Python status.json missing on stop')
        if py_st is not None:
            if set(py_st.keys()) != set(rs_st.keys()):
                raise AssertionError(
                    f'status.json parity keys mismatch: py={sorted(py_st)} rs={sorted(rs_st)}'
                )
            if py_st.get('available') != rs_st.get('available'):
                raise AssertionError('status.json parity available mismatch')
            if self._stopped and py_st.get('state') != rs_st.get('state'):
                py_state = py_st.get('state')
                rs_state = rs_st.get('state')
                raise AssertionError(
                    f'status.json parity post-stop state mismatch: py={py_state!r} rs={rs_state!r}'
                )
        return rs_st

    def stop(self, timeout: float = 5.0) -> int:
        try:
            self.py_handle.stop(timeout=timeout)
            if not self._stopped and self.py_handle.status_path.is_file():
                self._cached_py_status = self.py_handle.read_status_json()
            self._stopped = True
            return self.rs_handle.stop(timeout=timeout)
        finally:
            self._py_root.cleanup()

    def __enter__(self) -> 'ParityDaemonHandle':
        return self

    def __exit__(self, *_: object) -> None:
        self.stop()


def _start_daemon_single(
    *,
    single_mode: str,
    env: Mapping[str, str],
    registry_dir: Optional[Union[str, Path]],
    no_prewarm: bool,
    no_aot: bool,
    no_sandbox: bool,
    extra_args: Sequence[str],
    timeout: float,
) -> DaemonHandle:
    args: List[str] = []
    if registry_dir is not None:
        args.extend(['--registry', str(registry_dir)])
    if no_prewarm:
        args.append('--no-prewarm')
    if no_aot:
        args.append('--no-aot')
    if no_sandbox:
        args.append('--no-sandbox')
    args.extend(str(a) for a in extra_args)

    if single_mode == 'rust':
        exe = rust_binary_path('shiraz-daemon')
        if not exe.is_file():
            raise FileNotFoundError(f'Missing Rust daemon binary: {exe}')
        cmd = [str(exe), *args]
        run_env = dict(env)
    else:
        cmd = [sys.executable, '-m', 'shiraz', 'daemon', *args]
        run_env = _python_subprocess_env(env)

    proc = subprocess.Popen(
        cmd,
        env=run_env,
        cwd=str(SHIRAZ_ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    runtime_dir = Path(run_env['XDG_RUNTIME_DIR'])
    handle = DaemonHandle(proc, runtime_dir, single_mode)
    try:
        handle.wait_ready(timeout=timeout)
    except BaseException:
        handle.stop()
        raise
    return handle


def start_daemon(
    *,
    env: Mapping[str, str],
    registry_dir: Optional[Union[str, Path]] = None,
    no_prewarm: bool = True,
    no_aot: bool = True,
    no_sandbox: bool = False,
    extra_args: Sequence[str] = (),
    mode: Optional[str] = None,
    timeout: float = 15.0,
) -> Union[DaemonHandle, ParityDaemonHandle]:
    """Start an isolated `shiraz-daemon` subprocess and wait until control.sock responds."""
    effective = get_active_mode() if mode is None else mode
    if effective == 'dry-run':
        effective = 'python'
    if effective == 'parity':
        py_root = tempfile.TemporaryDirectory(prefix='shiraz-py-daemon-')
        root_p = Path(py_root.name)
        py_env = dict(env)
        py_runtime = root_p / 'xdg-runtime'
        py_data = root_p / 'xdg-data'
        py_config = root_p / 'xdg-config'
        py_cache = root_p / 'xdg-cache'
        py_home = root_p / 'home'
        for d in (py_runtime, py_config, py_cache, py_home):
            d.mkdir(mode=0o700, parents=True, exist_ok=True)
        src_data = env.get('XDG_DATA_HOME')
        if src_data and Path(src_data).is_dir():
            shutil.copytree(src_data, py_data)
        else:
            py_data.mkdir(mode=0o700, parents=True, exist_ok=True)
        py_env.update(
            {
                'HOME': str(py_home),
                'XDG_RUNTIME_DIR': str(py_runtime),
                'XDG_DATA_HOME': str(py_data),
                'XDG_CONFIG_HOME': str(py_config),
                'XDG_CACHE_HOME': str(py_cache),
            }
        )
        py_reg: Optional[Path] = None
        if registry_dir is not None:
            src_reg = Path(registry_dir)
            py_reg = root_p / 'reg'
            if src_reg.is_dir():
                shutil.copytree(src_reg, py_reg)
        py_handle: Optional[DaemonHandle] = None
        try:
            py_handle = _start_daemon_single(
                single_mode='python',
                env=py_env,
                registry_dir=py_reg,
                no_prewarm=no_prewarm,
                no_aot=no_aot,
                no_sandbox=no_sandbox,
                extra_args=extra_args,
                timeout=timeout,
            )
            rs_handle = _start_daemon_single(
                single_mode='rust',
                env=env,
                registry_dir=registry_dir,
                no_prewarm=no_prewarm,
                no_aot=no_aot,
                no_sandbox=no_sandbox,
                extra_args=extra_args,
                timeout=timeout,
            )
        except BaseException:
            if py_handle is not None:
                py_handle.stop()
            py_root.cleanup()
            raise
        return ParityDaemonHandle(py_handle, rs_handle, py_env, py_reg, py_root)

    return _start_daemon_single(
        single_mode=effective,
        env=env,
        registry_dir=registry_dir,
        no_prewarm=no_prewarm,
        no_aot=no_aot,
        no_sandbox=no_sandbox,
        extra_args=extra_args,
        timeout=timeout,
    )


def probe_landlock_abi() -> int:
    """Probe the running Linux kernel's Landlock ABI version (0 if unavailable)."""
    if sys.platform != 'linux':
        return 0
    libc = ctypes.CDLL(None, use_errno=True)
    libc.syscall.restype = ctypes.c_long
    ctypes.set_errno(0)
    abi = int(libc.syscall(ctypes.c_long(444), None, ctypes.c_size_t(0), ctypes.c_uint32(1)))
    return abi if abi > 0 else 0


def _node_adapter_calls(node: ast.AST) -> set[str]:
    calls: set[str] = set()
    for sub in ast.walk(node):
        if isinstance(sub, ast.Call) and isinstance(sub.func, ast.Attribute):
            if isinstance(sub.func.value, ast.Name) and sub.func.value.id == 'adapters':
                if sub.func.attr in _MODE_ADAPTER_METHODS:
                    calls.add(sub.func.attr)
    return calls


def _has_hardcoded_python_subprocess(node: ast.AST) -> bool:
    for sub in ast.walk(node):
        if not isinstance(sub, ast.Call):
            continue
        func = sub.func
        is_subproc = isinstance(func, ast.Attribute) and (
            isinstance(func.value, ast.Name)
            and func.value.id == 'subprocess'
            and func.attr in ('run', 'Popen')
        )
        if not is_subproc or not sub.args:
            continue
        first = sub.args[0]
        if isinstance(first, (ast.List, ast.Tuple)):
            strs = [
                elt.value
                for elt in first.elts
                if isinstance(elt, ast.Constant) and isinstance(elt.value, str)
            ]
            if '-m' in strs and any(s == 'shiraz' or s.startswith('shiraz.') for s in strs):
                return True
    return False


def _has_python_resolve_label_in_rust_branch(node: ast.AST) -> bool:
    for sub in ast.walk(node):
        if not isinstance(sub, ast.If):
            continue
        test_src = ast.unparse(sub.test)
        if 'get_active_mode' in test_src and ('rust' in test_src or 'parity' in test_src):
            for child in ast.walk(ast.Module(body=sub.body, type_ignores=[])):
                if isinstance(child, ast.Call) and isinstance(child.func, ast.Name):
                    if child.func.id == 'resolve_label':
                        return True
    return False


def _has_real_sut_evidence(
    node: ast.AST,
    *,
    class_methods: Optional[Mapping[str, ast.FunctionDef]] = None,
    module_funcs: Optional[Mapping[str, ast.FunctionDef]] = None,
    visited: Optional[set[str]] = None,
) -> bool:
    adapter_drivers = _node_adapter_calls(node) - {'require_rust_crate_verified'}
    if adapter_drivers:
        return True
    seen = set() if visited is None else visited
    for sub in ast.walk(node):
        if isinstance(sub, ast.Import):
            for alias in sub.names:
                root = alias.name.split('.', 1)[0]
                if root in _SUT_EVIDENCE_MODULES:
                    return True
        elif isinstance(sub, ast.ImportFrom) and sub.module:
            root = sub.module.split('.', 1)[0]
            if root in _SUT_EVIDENCE_MODULES:
                return True
        elif isinstance(sub, ast.Constant) and isinstance(sub.value, str):
            val = sub.value
            if any(
                tok in val
                for tok in (
                    'frame_export.hpp',
                    'aarch64-linux-gnu-gcc',
                    'config.toml',
                    'aarch64-unknown-linux-gnu',
                    'HostPreferences.java',
                )
            ):
                return True
        elif isinstance(sub, ast.Call):
            helper: Optional[ast.FunctionDef] = None
            hkey: Optional[str] = None
            if (
                isinstance(sub.func, ast.Attribute)
                and isinstance(sub.func.value, ast.Name)
                and sub.func.value.id == 'self'
                and class_methods
                and sub.func.attr in class_methods
            ):
                hkey = f'self.{sub.func.attr}'
                helper = class_methods[sub.func.attr]
            elif isinstance(sub.func, ast.Name) and module_funcs and sub.func.id in module_funcs:
                hkey = sub.func.id
                helper = module_funcs[sub.func.id]
            if helper is not None and hkey is not None and hkey not in seen:
                seen.add(hkey)
                if _has_real_sut_evidence(
                    helper,
                    class_methods=class_methods,
                    module_funcs=module_funcs,
                    visited=seen,
                ):
                    return True
    return False


def check_mode_wiring(directory: Path = E2E_DIR) -> List[Tuple[str, str]]:
    """Statically verify all E2E tests are mode-wired and non-self-certifying."""
    violations: List[Tuple[str, str]] = []
    for item in sorted(directory.glob('test_tier*.py')):
        rel = item.relative_to(SHIRAZ_ROOT).as_posix()
        text = item.read_text(encoding='utf-8')
        tree = ast.parse(text, filename=rel)
        module_funcs = {n.name: n for n in tree.body if isinstance(n, ast.FunctionDef)}
        for cls in tree.body:
            if not isinstance(cls, ast.ClassDef):
                continue
            class_methods = {n.name: n for n in cls.body if isinstance(n, ast.FunctionDef)}
            setup_node = class_methods.get('setUp')
            setup_calls = _node_adapter_calls(setup_node) if setup_node else set()
            for fn in cls.body:
                if not isinstance(fn, ast.FunctionDef) or not fn.name.startswith('test_'):
                    continue
                fn_calls = _node_adapter_calls(fn) | setup_calls
                if not fn_calls:
                    violations.append(
                        (rel, f'{cls.name}.{fn.name} lacks mode-aware adapters.* wiring')
                    )
                if _has_hardcoded_python_subprocess(fn):
                    violations.append(
                        (rel, f'{cls.name}.{fn.name} hardcodes python -m shiraz subprocess')
                    )
                if _has_python_resolve_label_in_rust_branch(fn):
                    violations.append(
                        (rel, f'{cls.name}.{fn.name} calls Python resolve_label in rust branch')
                    )
                if not _has_real_sut_evidence(
                    fn, class_methods=class_methods, module_funcs=module_funcs
                ):
                    violations.append(
                        (rel, f'{cls.name}.{fn.name} lacks real SUT call (self-certifying)')
                    )
    return violations


def check_repo_hygiene(directory: Path = E2E_DIR) -> List[Tuple[str, str]]:
    """Validate every file in `rust/tests/e2e/` against commit_guard & Python lint rules."""
    ensure_python_path()
    import commit_guard

    violations: List[Tuple[str, str]] = []
    seen_casefold: Dict[str, str] = {}
    for item in sorted(directory.rglob('*')):
        rel_parts = item.relative_to(directory).parts
        if '__pycache__' in rel_parts:
            continue
        rel_from_repo = item.relative_to(SHIRAZ_ROOT).as_posix()
        folded = rel_from_repo.casefold()
        if folded in seen_casefold:
            other = seen_casefold[folded]
            violations.append((rel_from_repo, f'case-insensitive collision with {other}'))
        else:
            seen_casefold[folded] = rel_from_repo

        if item.is_symlink():
            violations.append((rel_from_repo, 'symlink forbidden'))
            continue
        if item.is_dir():
            if item.name.lower() in commit_guard.FORBIDDEN_DIRS:
                violations.append((rel_from_repo, f'forbidden directory name {item.name!r}'))
            continue
        mode = '100755' if os.access(item, os.X_OK) else '100644'
        data = item.read_bytes()
        reason = commit_guard.unsafe(rel_from_repo, data, mode)
        if reason:
            violations.append((rel_from_repo, reason))
        if item.suffix == '.py':
            text = data.decode('utf-8', errors='replace')
            first_two = text.splitlines()[:2]
            if not any(ln == '# SPDX-License-Identifier: GPL-3.0-only' for ln in first_two):
                violations.append((rel_from_repo, 'missing SPDX-License-Identifier header'))
            try:
                ast.parse(text, filename=rel_from_repo)
            except SyntaxError as exc:
                violations.append((rel_from_repo, f'Python syntax error: {exc}'))
            for lineno, line in enumerate(text.splitlines(), start=1):
                if len(line) > 100:
                    msg = f'line {lineno} exceeds 100 chars ({len(line)})'
                    violations.append((rel_from_repo, msg))
                    break
    return violations
