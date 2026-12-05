# SPDX-License-Identifier: GPL-3.0-only
"""Live Poco F1 SSH, phone-debug-agent, PipeWire, D-Bus, and ctl probes."""

from __future__ import annotations

import base64
import binascii
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import selectors
import shlex
import subprocess
import time
from typing import Any, Callable, Dict, List, Mapping, Optional, Sequence, Tuple
import unittest

DEFAULT_DEVICE_HOST = 'spectre@100.76.194.73'
DEFAULT_SSH_KEY = '~/Keys/poco-f1'
DEFAULT_RUNTIME_DIR = '/run/user/1000'
DEFAULT_CTL_BIN = '~/.local/bin/shiraz-ctl'
DEFAULT_SESSION_ROOTS = (
    '~/.local/share/shiraz/host-sessions',
    '~/shiraz/build/host-sessions',
)
MAX_AGENT_LINE_BYTES = 256000
_PNG_MAGIC = b'\x89PNG\r\n\x1a\n'
_GDBUS_BOOL_RE = re.compile(r'^\(\s*<?(true|false)>?\s*,?\s*\)$')
_VMRSS_RE = re.compile(r'^VmRSS:\s+(\d+)\s+kB\b', re.MULTILINE)


class PhoneDebugError(RuntimeError):
    """Raised when spectre-phone-debug-agent fails or returns an error."""


class DeviceLockedError(RuntimeError):
    """Raised when Poco F1 screen is locked during device preflight."""


class ShirazCtlError(RuntimeError):
    """Raised when remote shiraz-ctl returns a non-zero exit or error reply."""


def get_device_host() -> str:
    return os.environ.get('SHIRAZ_DEVICE_HOST', '').strip() or DEFAULT_DEVICE_HOST


def get_ssh_key() -> Path:
    raw = os.environ.get('SHIRAZ_SSH_KEY', '').strip() or DEFAULT_SSH_KEY
    return Path(raw).expanduser()


def device_target_enabled() -> bool:
    """Return True iff live Poco F1 device tests are enabled."""
    target = os.environ.get('SHIRAZ_E2E_TARGET', '').strip().lower()
    if target == 'host':
        return False
    if target in ('device', 'all'):
        return True
    live = os.environ.get('SHIRAZ_LIVE_POCO', '').strip().lower()
    return live in ('1', 'true', 'yes')


def require_device_target() -> None:
    """Skip current unittest test unless live Poco F1 target is enabled."""
    if not device_target_enabled():
        raise unittest.SkipTest('Live Poco F1 target not enabled')


@dataclass(frozen=True)
class DeviceConfig:
    host: str
    ssh_key: Path
    connect_timeout: int = 8
    runtime_dir: str = DEFAULT_RUNTIME_DIR
    ctl_bin: str = DEFAULT_CTL_BIN


def default_device_config() -> DeviceConfig:
    ctl_override = os.environ.get('SHIRAZ_REMOTE_CTL', '').strip() or DEFAULT_CTL_BIN
    rt_override = os.environ.get('SHIRAZ_REMOTE_RUNTIME_DIR', '').strip() or DEFAULT_RUNTIME_DIR
    return DeviceConfig(
        host=get_device_host(),
        ssh_key=get_ssh_key(),
        runtime_dir=rt_override,
        ctl_bin=ctl_override,
    )


def build_ssh_base_cmd(cfg: DeviceConfig, *, batch_mode: bool = True) -> List[str]:
    cmd = [
        'ssh',
        '-i',
        str(cfg.ssh_key),
        '-o',
        'IdentitiesOnly=yes',
        '-o',
        'StrictHostKeyChecking=no',
        '-o',
        f'ConnectTimeout={cfg.connect_timeout}',
    ]
    if batch_mode:
        cmd.extend(['-o', 'BatchMode=yes'])
    cmd.append(cfg.host)
    return cmd


def ssh_run(
    remote_cmd: str,
    *,
    cfg: Optional[DeviceConfig] = None,
    timeout: float = 15.0,
    check: bool = True,
    runner: Callable[..., subprocess.CompletedProcess[str]] = subprocess.run,
) -> subprocess.CompletedProcess[str]:
    """Run a non-interactive SSH command with stdin=DEVNULL."""
    resolved = cfg or default_device_config()
    argv = [*build_ssh_base_cmd(resolved, batch_mode=True), remote_cmd]
    return runner(
        argv,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=check,
    )


class PhoneDebugClient:
    """Persistent JSON-lines client for spectre-phone-debug-agent."""

    def __init__(
        self,
        cfg: Optional[DeviceConfig] = None,
        *,
        command: Optional[Sequence[str]] = None,
        popen_factory: Callable[..., Any] = subprocess.Popen,
        timeout: float = 20.0,
    ) -> None:
        self.cfg = cfg or default_device_config()
        self._command = (
            list(command)
            if command is not None
            else [*build_ssh_base_cmd(self.cfg, batch_mode=True), 'spectre-phone-debug-agent']
        )
        self._popen_factory = popen_factory
        self.timeout = timeout
        self._proc: Optional[Any] = None
        self._rx_buf = bytearray()

    def start(self) -> 'PhoneDebugClient':
        if self._proc is None:
            self._rx_buf.clear()
            self._proc = self._popen_factory(
                self._command,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=False,
                bufsize=0,
            )
        return self

    def __enter__(self) -> 'PhoneDebugClient':
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()

    def close(self, wait_timeout: float = 5.0) -> None:
        proc = self._proc
        self._proc = None
        self._rx_buf.clear()
        if proc is None:
            return
        try:
            if proc.stdin is not None:
                try:
                    proc.stdin.close()
                except OSError:
                    pass
            try:
                proc.wait(timeout=wait_timeout)
            except subprocess.TimeoutExpired:
                proc.terminate()
                try:
                    proc.wait(timeout=2.0)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=2.0)
        finally:
            for stream in (proc.stdout, proc.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except OSError:
                        pass

    def _pop_buffered_line(self) -> Optional[str]:
        nl = self._rx_buf.find(b'\n')
        if nl == -1:
            return None
        raw_line = bytes(self._rx_buf[: nl + 1])
        del self._rx_buf[: nl + 1]
        return raw_line.decode('utf-8', errors='replace')

    @staticmethod
    def _read_stderr_snippet(proc: Any) -> str:
        if proc.stderr is None:
            return ''
        try:
            raw = proc.stderr.read()
        except OSError:
            return ''
        if isinstance(raw, (bytes, bytearray)):
            return bytes(raw).decode('utf-8', errors='replace').strip()
        return str(raw).strip()

    def _read_response_line(self, proc: Any, timeout: float) -> str:
        cached = self._pop_buffered_line()
        if cached is not None:
            return cached

        stdout = proc.stdout
        if stdout is None:
            raise PhoneDebugError('Phone debug agent stdout is unavailable')
        try:
            fd = stdout.fileno()
        except (AttributeError, OSError, ValueError):
            fd = -1

        if fd < 0:
            raw = stdout.readline()
            if isinstance(raw, (bytes, bytearray)):
                return bytes(raw).decode('utf-8', errors='replace')
            return str(raw)

        wait_timeout = max(0.0, float(timeout))
        deadline = time.monotonic() + wait_timeout
        selector = selectors.DefaultSelector()
        try:
            selector.register(fd, selectors.EVENT_READ)
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0.0:
                    raise PhoneDebugError(
                        f'Timed out after {wait_timeout:.1f}s waiting for phone debug agent'
                    )
                events = selector.select(timeout=remaining)
                if not events:
                    raise PhoneDebugError(
                        f'Timed out after {wait_timeout:.1f}s waiting for phone debug agent'
                    )
                try:
                    chunk = os.read(fd, 4096)
                except BlockingIOError:
                    continue
                if not chunk:
                    stderr_text = self._read_stderr_snippet(proc)
                    detail = f': {stderr_text}' if stderr_text else ''
                    if self._rx_buf:
                        partial = bytes(self._rx_buf).decode('utf-8', errors='replace')
                        self._rx_buf.clear()
                        raise PhoneDebugError(
                            f'Phone debug agent closed stdout with incomplete line '
                            f'{partial!r}{detail}'
                        )
                    raise PhoneDebugError(f'Phone debug agent closed stdout unexpectedly{detail}')
                self._rx_buf.extend(chunk)
                line = self._pop_buffered_line()
                if line is not None:
                    return line
        finally:
            selector.close()

    def request(
        self,
        payload: Mapping[str, Any],
        *,
        timeout: Optional[float] = None,
    ) -> Dict[str, Any]:
        proc = self.start()._proc
        assert proc is not None
        if proc.stdin is None or proc.stdout is None:
            raise PhoneDebugError('Phone debug agent stdio pipes are closed')
        encoded = json.dumps(payload, separators=(',', ':')) + '\n'
        encoded_bytes = encoded.encode('utf-8')
        if len(encoded_bytes) > MAX_AGENT_LINE_BYTES:
            raise PhoneDebugError('Phone debug agent request exceeds 256000 bytes')

        try:
            try:
                proc.stdin.write(encoded_bytes)
            except TypeError:
                proc.stdin.write(encoded)
            proc.stdin.flush()
        except OSError as exc:
            raise PhoneDebugError(f'Failed writing to phone debug agent: {exc}') from exc

        line = self._read_response_line(proc, self.timeout if timeout is None else timeout)
        if not line:
            stderr_text = self._read_stderr_snippet(proc)
            detail = f': {stderr_text}' if stderr_text else ''
            raise PhoneDebugError(f'Phone debug agent closed stdout unexpectedly{detail}')

        try:
            reply = json.loads(line)
        except json.JSONDecodeError as exc:
            raise PhoneDebugError(f'Invalid JSON from phone debug agent: {line!r}') from exc

        if not isinstance(reply, dict):
            raise PhoneDebugError(f'Unexpected agent reply type: {type(reply).__name__}')
        if not reply.get('ok'):
            raise PhoneDebugError(str(reply.get('error') or 'Unknown phone debug agent error'))
        result = reply.get('result')
        return result if isinstance(result, dict) else {}

    def status(self) -> Dict[str, Any]:
        return self.request({'action': 'status'})

    def wake(self) -> Dict[str, Any]:
        return self.request({'action': 'wake'})

    def screenshot(self, dest_path: Optional[Path] = None) -> Tuple[int, int, bytes]:
        res = self.request({'action': 'screenshot'})
        b64 = res.get('png_base64')
        if not isinstance(b64, str) or not b64:
            raise PhoneDebugError('Screenshot reply missing png_base64')
        try:
            png_bytes = base64.b64decode(b64, validate=True)
        except (binascii.Error, ValueError) as exc:
            raise PhoneDebugError(f'Invalid base64 in screenshot reply: {exc}') from exc
        if not png_bytes.startswith(_PNG_MAGIC):
            raise PhoneDebugError('Screenshot payload is not a valid PNG')
        width = int(res.get('width', 0))
        height = int(res.get('height', 0))
        if dest_path is not None:
            Path(dest_path).write_bytes(png_bytes)
        return width, height, png_bytes

    def keyboard(self, visible: bool) -> Dict[str, Any]:
        return self.request({'action': 'keyboard', 'visible': bool(visible)})

    def mouse(
        self,
        dx: int = 0,
        dy: int = 0,
        wheel: int = 0,
        click: Optional[str] = None,
    ) -> Dict[str, Any]:
        payload: Dict[str, Any] = {
            'action': 'mouse',
            'dx': int(dx),
            'dy': int(dy),
            'wheel': int(wheel),
        }
        if click is not None:
            payload['click'] = click
        return self.request(payload)

    def touch(self, frames: Sequence[Mapping[str, Any]]) -> Dict[str, Any]:
        return self.request({'action': 'touch', 'frames': list(frames)})

    def tap(self, x: float, y: float, *, hold_ms: int = 40) -> Dict[str, Any]:
        frames = [
            {'delay_ms': int(hold_ms), 'points': [{'id': 0, 'x': float(x), 'y': float(y)}]},
            {'delay_ms': 16, 'points': []},
        ]
        return self.touch(frames)

    def swipe(
        self,
        x0: float,
        y0: float,
        x1: float,
        y1: float,
        *,
        steps: int = 10,
        step_ms: int = 16,
    ) -> Dict[str, Any]:
        count = max(2, int(steps))
        frames: List[Dict[str, Any]] = []
        for idx in range(count):
            t = idx / float(count - 1)
            px = x0 + (x1 - x0) * t
            py = y0 + (y1 - y0) * t
            frames.append({'delay_ms': int(step_ms), 'points': [{'id': 0, 'x': px, 'y': py}]})
        frames.append({'delay_ms': int(step_ms), 'points': []})
        return self.touch(frames)


def preflight_unlocked_screen(
    client: PhoneDebugClient,
    *,
    wake: bool = True,
) -> Dict[str, Any]:
    """Verify Poco F1 is unlocked with an active Wayland display, waking if requested."""
    st = client.status()
    if st.get('screen_locked'):
        raise DeviceLockedError(
            'Poco F1 screen is locked; unlock device before running device E2E tests'
        )
    if not st.get('wayland'):
        raise PhoneDebugError('No active WAYLAND_DISPLAY reported by phone debug agent')
    if wake:
        client.wake()
    return st


def wpctl_status(
    *,
    cfg: Optional[DeviceConfig] = None,
    ssh_runner: Callable[..., subprocess.CompletedProcess[str]] = ssh_run,
) -> str:
    resolved = cfg or default_device_config()
    cmd = f'XDG_RUNTIME_DIR={shlex.quote(resolved.runtime_dir)} wpctl status'
    proc = ssh_runner(cmd, cfg=resolved)
    return proc.stdout


def pw_dump(
    *,
    cfg: Optional[DeviceConfig] = None,
    ssh_runner: Callable[..., subprocess.CompletedProcess[str]] = ssh_run,
) -> List[Dict[str, Any]]:
    resolved = cfg or default_device_config()
    cmd = f'XDG_RUNTIME_DIR={shlex.quote(resolved.runtime_dir)} pw-dump'
    proc = ssh_runner(cmd, cfg=resolved)
    data = json.loads(proc.stdout)
    if not isinstance(data, list):
        raise ValueError(f'Expected JSON list from pw-dump, got {type(data).__name__}')
    return data


def parse_pw_nodes(dump_objects: Sequence[Mapping[str, Any]]) -> List[Dict[str, Any]]:
    nodes: List[Dict[str, Any]] = []
    for obj in dump_objects:
        if obj.get('type') != 'PipeWire:Interface:Node':
            continue
        info = obj.get('info')
        if not isinstance(info, Mapping):
            info = {}
        props = info.get('props')
        if not isinstance(props, Mapping):
            props = {}
        nodes.append(
            {
                'id': obj.get('id'),
                'state': info.get('state', ''),
                'media_class': props.get('media.class', ''),
                'node_name': props.get('node.name', ''),
                'node_description': props.get('node.description', ''),
                'application_name': props.get('application.name', ''),
            }
        )
    return nodes


def has_audio_source(
    dump_objects: Sequence[Mapping[str, Any]],
    *,
    node_name_substr: Optional[str] = None,
) -> bool:
    for node in parse_pw_nodes(dump_objects):
        mclass = str(node.get('media_class', ''))
        if not mclass.startswith('Audio/Source'):
            continue
        if node_name_substr is not None and node_name_substr not in str(node.get('node_name', '')):
            continue
        return True
    return False


def active_input_streams(
    dump_objects: Sequence[Mapping[str, Any]],
    *,
    states: Tuple[str, ...] = ('running',),
) -> List[Dict[str, Any]]:
    return [
        node
        for node in parse_pw_nodes(dump_objects)
        if node.get('media_class') == 'Stream/Input/Audio' and node.get('state') in states
    ]


def device_has_audio_source(
    *,
    node_name_substr: Optional[str] = None,
    cfg: Optional[DeviceConfig] = None,
    ssh_runner: Callable[..., subprocess.CompletedProcess[str]] = ssh_run,
) -> bool:
    return has_audio_source(
        pw_dump(cfg=cfg, ssh_runner=ssh_runner),
        node_name_substr=node_name_substr,
    )


def device_active_input_streams(
    *,
    states: Tuple[str, ...] = ('running',),
    cfg: Optional[DeviceConfig] = None,
    ssh_runner: Callable[..., subprocess.CompletedProcess[str]] = ssh_run,
) -> List[Dict[str, Any]]:
    return active_input_streams(pw_dump(cfg=cfg, ssh_runner=ssh_runner), states=states)


def parse_gdbus_bool(output: str) -> bool:
    match = _GDBUS_BOOL_RE.match(output.strip())
    if not match:
        raise ValueError(f'Unexpected gdbus boolean output: {output!r}')
    return match.group(1) == 'true'


def get_osk_visible(
    *,
    service: str = 'sm.puri.OSK0',
    cfg: Optional[DeviceConfig] = None,
    ssh_runner: Callable[..., subprocess.CompletedProcess[str]] = ssh_run,
) -> bool:
    resolved = cfg or default_device_config()
    rt = shlex.quote(resolved.runtime_dir)
    bus = shlex.quote(f'unix:path={resolved.runtime_dir}/bus')
    obj_path = '/' + service.replace('.', '/')
    cmd = (
        f'XDG_RUNTIME_DIR={rt} DBUS_SESSION_BUS_ADDRESS={bus} '
        f'gdbus call --session --dest {shlex.quote(service)} '
        f'--object-path {shlex.quote(obj_path)} '
        f'--method org.freedesktop.DBus.Properties.Get {shlex.quote(service)} Visible'
    )
    proc = ssh_runner(cmd, cfg=resolved)
    return parse_gdbus_bool(proc.stdout)


def _expand_remote_tilde(path_expr: str) -> str:
    if path_expr == '~':
        return '$HOME'
    if path_expr.startswith('~/'):
        return '"$HOME"/' + shlex.quote(path_expr[2:])
    return shlex.quote(path_expr)


def shiraz_ctl(
    args: Sequence[str],
    *,
    cfg: Optional[DeviceConfig] = None,
    check: bool = True,
    ssh_runner: Callable[..., subprocess.CompletedProcess[str]] = ssh_run,
) -> Dict[str, Any]:
    """Invoke remote shiraz-ctl preferring ~/.local/bin/shiraz-ctl over system PATH."""
    resolved = cfg or default_device_config()
    ctl_expr = _expand_remote_tilde(resolved.ctl_bin)
    rt_expr = shlex.quote(resolved.runtime_dir) if resolved.runtime_dir else '"/run/user/$(id -u)"'
    quoted_args = ' '.join(shlex.quote(str(arg)) for arg in args)
    cmd = (
        f'CTL_BIN="${{SHIRAZ_REMOTE_CTL:-}}"; '
        f'if [ -z "$CTL_BIN" ]; then CTL_BIN={ctl_expr}; fi; '
        f'if [ ! -x "$CTL_BIN" ]; then CTL_BIN=shiraz-ctl; fi; '
        f'XDG_RUNTIME_DIR={rt_expr} "$CTL_BIN" {quoted_args}'
    ).strip()
    proc = ssh_runner(cmd, cfg=resolved, check=False)
    stdout = (proc.stdout or '').strip()
    reply: Dict[str, Any] = {}
    if stdout:
        try:
            parsed = json.loads(stdout)
            if isinstance(parsed, dict):
                reply = parsed
        except json.JSONDecodeError as exc:
            if check:
                raise ShirazCtlError(
                    f'Invalid JSON from shiraz-ctl (rc={proc.returncode}): {stdout!r}'
                ) from exc
    if check and (proc.returncode != 0 or reply.get('ok') is False):
        msg = reply.get('error') or (proc.stderr or '').strip() or stdout or f'rc={proc.returncode}'
        raise ShirazCtlError(f'shiraz-ctl {list(args)} failed: {msg}')
    return reply


def daemon_status(
    *,
    cfg: Optional[DeviceConfig] = None,
    ssh_runner: Callable[..., subprocess.CompletedProcess[str]] = ssh_run,
) -> Dict[str, Any]:
    reply = shiraz_ctl(['status'], cfg=cfg, ssh_runner=ssh_runner)
    status = reply.get('status')
    return status if isinstance(status, dict) else reply


def parse_proc_vmrss_kb(status_text: str) -> int:
    match = _VMRSS_RE.search(status_text)
    if not match:
        raise ValueError('VmRSS entry not found in /proc/<pid>/status text')
    return int(match.group(1))


def get_process_vmrss_kb(
    pid: int,
    *,
    cfg: Optional[DeviceConfig] = None,
    ssh_runner: Callable[..., subprocess.CompletedProcess[str]] = ssh_run,
) -> int:
    if pid <= 0:
        raise ValueError(f'pid must be positive, got {pid}')
    proc = ssh_runner(f'cat /proc/{int(pid)}/status', cfg=cfg)
    return parse_proc_vmrss_kb(proc.stdout)


def find_latest_session_logs(
    package: str,
    *,
    base_dir: Optional[str] = None,
    cfg: Optional[DeviceConfig] = None,
    ssh_runner: Callable[..., subprocess.CompletedProcess[str]] = ssh_run,
) -> Optional[Dict[str, str]]:
    if not package or '/' in package or '..' in package:
        raise ValueError(f'Invalid package name: {package!r}')
    resolved = cfg or default_device_config()
    roots = (base_dir,) if base_dir is not None else DEFAULT_SESSION_ROOTS
    pkg_q = shlex.quote(package)
    glob_exprs = ' '.join(f'{_expand_remote_tilde(root)}/*/{pkg_q}-*' for root in roots)
    script = (
        f'LATEST=$(ls -1td {glob_exprs} 2>/dev/null | head -n 1); '
        f'if [ -n "$LATEST" ]; then '
        f'printf "%s\\n%s\\n%s\\n" "$LATEST" '
        f'"$(readlink -f "$LATEST/stdout.log" 2>/dev/null || echo "$LATEST/stdout.log")" '
        f'"$(readlink -f "$LATEST/stderr.log" 2>/dev/null || echo "$LATEST/stderr.log")"; '
        f'fi'
    )
    proc = ssh_runner(script, cfg=resolved)
    lines = [ln.strip() for ln in proc.stdout.splitlines() if ln.strip()]
    if len(lines) < 3:
        return None
    return {
        'session_dir': lines[0],
        'stdout_log': lines[1],
        'stderr_log': lines[2],
    }


def read_remote_log_tail(
    remote_path: str,
    *,
    lines: int = 200,
    cfg: Optional[DeviceConfig] = None,
    ssh_runner: Callable[..., subprocess.CompletedProcess[str]] = ssh_run,
) -> str:
    if lines <= 0:
        raise ValueError(f'lines must be positive, got {lines}')
    cmd = f'tail -n {int(lines)} {shlex.quote(remote_path)}'
    proc = ssh_runner(cmd, cfg=cfg)
    return proc.stdout
