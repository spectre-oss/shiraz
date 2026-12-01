#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Measure cold, warm, and warm-pool APK startup latency to first interactive frame."""

from __future__ import annotations

import argparse
from contextlib import ExitStack
import json
import math
import os
from pathlib import Path
import platform
import selectors
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from typing import Dict, List, Optional, Sequence, Tuple

ROOT = Path(__file__).resolve().parents[1]
SRC_DIR = ROOT / 'src'
if str(SRC_DIR) not in sys.path:
    sys.path.insert(0, str(SRC_DIR))

from shiraz.apk import inspect_apk  # noqa: E402
from shiraz.manifest_flags import normalize  # noqa: E402
from shiraz.package_registry import PackageRegistry  # noqa: E402
from shiraz.runtime import (  # noqa: E402
    HOST,
    activity_process_name,
    host_system,
    prepare_direct_activity,
)
from shiraz.service_broker import ServiceBroker  # noqa: E402
from shiraz.warm_pool import WarmArtPool, warm_pool_available  # noqa: E402

ENV_FORWARD_PREFIXES = (
    'SHIRAZ_',
    'SDL_',
    'WAYLAND_',
    'DBUS_',
    'ANDROID_',
    'XDG_',
    'BIONIC_',
    'FONTCONFIG_',
    'MTL_',
    'VK_',
    'MVK_',
)
ENV_FORWARD_KEYS = ('HOME', 'TMPDIR')


def parse_first_frame_marker(line: str) -> bool:
    """Return True when a runtime log line reports first drawn frame timing."""
    return 'SHIRAZ_DRAW_TIMING' in line


def summarize_samples(values: Sequence[float]) -> Dict[str, Optional[float]]:
    """Compute min, median, linear-interpolated p95, and max for millisecond samples."""
    ordered = sorted(float(value) for value in values)
    count = len(ordered)
    if count == 0:
        return {'count': 0, 'min_ms': None, 'median_ms': None, 'p95_ms': None, 'max_ms': None}
    pos = 0.95 * (count - 1)
    lo = math.floor(pos)
    hi = math.ceil(pos)
    frac = pos - lo
    p95 = ordered[lo] + (ordered[hi] - ordered[lo]) * frac
    return {
        'count': count,
        'min_ms': round(ordered[0], 2),
        'median_ms': round(statistics.median(ordered), 2),
        'p95_ms': round(p95, 2),
        'max_ms': round(ordered[-1], 2),
    }


def stash_directories(paths: Sequence[Path], stash_root: Path) -> List[Tuple[Path, Optional[Path]]]:
    """Move any existing target paths into stash_root and track absent ones for cleanup."""
    stash_root = Path(stash_root)
    stash_root.mkdir(parents=True, exist_ok=True)
    records: List[Tuple[Path, Optional[Path]]] = []
    for index, raw_path in enumerate(paths):
        target = Path(raw_path)
        if target.exists():
            backup = stash_root / str(index) / target.name
            backup.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(target), str(backup))
            records.append((target, backup))
        else:
            records.append((target, None))
    return records


def restore_directories(records: Sequence[Tuple[Path, Optional[Path]]]) -> None:
    """Restore stashed paths and remove any paths newly created during benchmarking."""
    for target, backup in records:
        target = Path(target)
        if target.is_symlink() or target.is_file():
            target.unlink(missing_ok=True)
        elif target.is_dir():
            shutil.rmtree(target, ignore_errors=True)
        if backup is not None and Path(backup).exists():
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(backup), str(target))


def parse_args(argv: Optional[Sequence[str]] = None) -> argparse.Namespace:
    """Parse CLI arguments for the startup latency benchmark."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--apk', type=Path, required=True, help='Path to target APK file')
    parser.add_argument(
        '--mode',
        choices=('cold', 'warm', 'warm-pool', 'all'),
        default='all',
        help='Benchmark mode to execute',
    )
    parser.add_argument('--runs', type=int, default=3, help='Measured iterations per mode')
    parser.add_argument('--frames', type=int, default=3, help='Frame limit per launch')
    parser.add_argument('--width', type=int, default=360, help='Logical surface width')
    parser.add_argument('--height', type=int, default=640, help='Logical surface height')
    parser.add_argument('--timeout', type=float, default=60.0, help='Per-run timeout in seconds')
    parser.add_argument(
        '--headless',
        action='store_true',
        help='Force SDL dummy video driver and software renderer/canvas',
    )
    parser.add_argument('--output', type=Path, help='Optional JSON report output path')
    args = parser.parse_args(argv)
    if args.runs < 1:
        parser.error('--runs must be at least 1')
    if args.frames < 1 or args.frames > 600:
        parser.error('--frames must be between 1 and 600')
    if args.width < 1 or args.height < 1:
        parser.error('--width and --height must be positive')
    if args.timeout <= 0:
        parser.error('--timeout must be positive')
    return args


def _build_runtime_env(
    *, base_env: Dict[str, str], headless: bool, has_native_abis: bool
) -> Dict[str, str]:
    env = dict(base_env)
    env['PYTHONPATH'] = str(SRC_DIR)
    env['SHIRAZ_TRACE_FRAMES'] = '1'
    if headless:
        env['SDL_VIDEODRIVER'] = 'dummy'
        env['SDL_RENDER_DRIVER'] = 'software'
        env['SHIRAZ_RENDERER'] = 'software'
        env['SHIRAZ_CANVAS'] = 'software'
        if has_native_abis:
            env['SHIRAZ_GUEST_LOADER'] = '1'
    else:
        env['SHIRAZ_GUEST_LOADER'] = '1'
        env['SHIRAZ_EGL_ZERO_COPY'] = 'require'
        env['SHIRAZ_RENDERER'] = 'gpu'
        env['SHIRAZ_CANVAS'] = 'gpu'
        env['SDL_RENDER_DRIVER'] = 'opengles2'
    return env


def _clear_paths(paths: Sequence[Path]) -> None:
    for path in paths:
        if path.is_symlink() or path.is_file():
            path.unlink(missing_ok=True)
        elif path.is_dir():
            shutil.rmtree(path, ignore_errors=True)


def _extract_field(line: str, prefix: str) -> Optional[str]:
    for token in line.split():
        if token.startswith(prefix):
            return token.split('=', 1)[1]
    return None


def _stream_process(
    proc: subprocess.Popen, read_fd: int, start_time: float, timeout: float
) -> Dict[str, object]:
    """Read merged runtime logs from read_fd until EOF/exit, enforcing timeout."""
    os.set_blocking(read_fd, False)
    selector = selectors.DefaultSelector()
    selector.register(read_fd, selectors.EVENT_READ)
    deadline = start_time + timeout
    pending = ''
    first_frame_ms: Optional[float] = None
    renderer: Optional[str] = None
    canvas: Optional[str] = None
    egl_match: Optional[bool] = None
    timed_out = False
    tail: List[str] = []

    def process_line(line: str, stamp: float) -> None:
        nonlocal first_frame_ms, renderer, canvas, egl_match
        clean = line.strip()
        if clean:
            tail.append(clean)
            if len(tail) > 25:
                del tail[0]
        if first_frame_ms is None and parse_first_frame_marker(clean):
            first_frame_ms = round((stamp - start_time) * 1000.0, 2)
        if 'SHIRAZ_PRESENTATION ' in clean:
            renderer = _extract_field(clean, 'renderer=') or renderer
        elif 'SHIRAZ_CANVAS ' in clean:
            canvas = _extract_field(clean, 'backend=') or canvas
        elif 'SHIRAZ_EGL_SURFACE ' in clean:
            match_val = _extract_field(clean, 'match=')
            if match_val is not None:
                egl_match = match_val == '1'

    try:
        while selector.get_map():
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                timed_out = True
                break
            events = selector.select(timeout=min(0.1, remaining))
            if not events:
                if proc.poll() is not None:
                    # Drain any remaining bytes on the pipe after child exit.
                    continue
                continue
            now = time.monotonic()
            try:
                chunk = os.read(read_fd, 16384)
            except BlockingIOError:
                continue
            except OSError:
                break
            if not chunk:
                selector.unregister(read_fd)
                break
            pending += chunk.decode('utf-8', errors='replace')
            while '\n' in pending:
                line, pending = pending.split('\n', 1)
                process_line(line, now)
        if pending:
            process_line(pending, time.monotonic())
    finally:
        selector.close()

    if timed_out:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    try:
        exit_code = proc.wait(timeout=5.0)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        exit_code = proc.wait(timeout=5.0)
    exit_ms = round((time.monotonic() - start_time) * 1000.0, 2)

    error: Optional[str] = None
    if timed_out:
        error = f'Timed out after {timeout:.1f}s'
    elif exit_code != 0:
        error = f'Exited with status {exit_code}'
    elif first_frame_ms is None:
        error = 'No SHIRAZ_DRAW_TIMING marker emitted'

    sample: Dict[str, object] = {
        'exit_code': exit_code,
        'first_frame_ms': first_frame_ms,
        'exit_ms': exit_ms,
        'renderer': renderer,
        'canvas': canvas,
        'egl_match': egl_match,
        'error': error,
    }
    if error is not None:
        sample['log_tail'] = tail[-15:]
    return sample


def _run_cli_launch(
    apk: Path,
    args: argparse.Namespace,
    env: Dict[str, str],
) -> Dict[str, object]:
    command = [
        sys.executable,
        '-m',
        'shiraz',
        'run',
        str(apk),
        '--frames',
        str(args.frames),
        '--width',
        str(args.width),
        '--height',
        str(args.height),
        '--timeout',
        str(int(math.ceil(args.timeout))),
    ]
    start = time.monotonic()
    proc = subprocess.Popen(
        command,
        cwd=ROOT,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        start_new_session=True,
    )
    assert proc.stdout is not None
    try:
        return _stream_process(proc, proc.stdout.fileno(), start, args.timeout)
    finally:
        proc.stdout.close()


def _summarize_mode(samples: Sequence[Dict[str, object]]) -> Dict[str, object]:
    ok = [s for s in samples if s['error'] is None]
    ff_vals = [float(s['first_frame_ms']) for s in ok if s['first_frame_ms'] is not None]
    exit_vals = [float(s['exit_ms']) for s in ok if s['exit_ms'] is not None]
    return {
        'available': True,
        'samples': list(samples),
        'first_frame_summary': summarize_samples(ff_vals),
        'exit_summary': summarize_samples(exit_vals),
        'failures': sum(1 for s in samples if s['error'] is not None),
    }


def _benchmark_warm_pool(
    apk: Path,
    report: Dict[str, object],
    manifest: Dict[str, object],
    args: argparse.Namespace,
    run_env: Dict[str, str],
    bench_root: Path,
) -> Dict[str, object]:
    if not warm_pool_available(ROOT):
        return {
            'available': False,
            'reason': 'WarmArtPool artifacts are unavailable',
            'samples': [],
            'first_frame_summary': summarize_samples([]),
            'exit_summary': summarize_samples([]),
            'failures': 0,
        }

    saved_env = dict(os.environ)
    reg_dir = bench_root / 'warm-pool-registry'
    if reg_dir.exists():
        shutil.rmtree(reg_dir)
    reg_dir.mkdir(parents=True, mode=0o700)

    package = manifest['package']
    launcher = manifest.get('launcher_activities') or []
    if not launcher:
        return {
            'available': False,
            'reason': 'APK has no launcher activity',
            'samples': [],
            'first_frame_summary': summarize_samples([]),
            'exit_summary': summarize_samples([]),
            'failures': 0,
        }
    process_name = activity_process_name(manifest, launcher[0]['target'])

    registry = PackageRegistry(reg_dir)
    registry.enroll(apk)
    broker = ServiceBroker(registry)
    pool = None
    try:
        os.environ.clear()
        os.environ.update(run_env)
        pool = WarmArtPool(root=ROOT, host=HOST, replenish_delay=0.0)
        standby_start = time.monotonic()
        pool.ensure_standby_async()
        deadline = standby_start + 15.0
        while not pool.ready and time.monotonic() < deadline:
            time.sleep(0.02)
        if not pool.ready:
            standby_log = ROOT / (
                'build/macos/warm-pool/standby.log'
                if host_system() == 'Darwin'
                else 'build/warm-pool/standby.log'
            )
            tail = (
                standby_log.read_text(errors='replace').splitlines()[-10:]
                if standby_log.is_file()
                else []
            )
            return {
                'available': False,
                'reason': 'Warm standby failed to become ready within 15s',
                'standby_log_tail': tail,
                'samples': [],
                'first_frame_summary': summarize_samples([]),
                'exit_summary': summarize_samples([]),
                'failures': 1,
            }
        standby_boot_ms = round((time.monotonic() - standby_start) * 1000.0, 2)

        samples: List[Dict[str, object]] = []
        for _ in range(args.runs):
            wait_deadline = time.monotonic() + 15.0
            while not pool.ready and time.monotonic() < wait_deadline:
                time.sleep(0.02)
            if not pool.ready:
                samples.append(
                    {
                        'exit_code': None,
                        'first_frame_ms': None,
                        'exit_ms': None,
                        'renderer': None,
                        'canvas': None,
                        'egl_match': None,
                        'error': 'Warm standby did not replenish within 15s',
                    }
                )
                continue
            with ExitStack() as stack:
                channel = stack.enter_context(
                    broker.open_session(package, report['apk_sha256'], process_name=process_name)
                )
                (
                    session_ctx,
                    _art_cmd,
                    art_env,
                    data_dir,
                    _run_work,
                    cp_apk,
                    app_lib,
                    prop_pairs,
                    activity_args,
                ) = prepare_direct_activity(
                    apk,
                    report,
                    registry=registry.root,
                    broker_channel=channel,
                    width=args.width,
                    height=args.height,
                    frames=args.frames,
                    log_level='INFO',
                    environ=run_env,
                )
                stack.enter_context(session_ctx)
                env_pairs = [
                    (k, v)
                    for k, v in art_env.items()
                    if k != 'SHIRAZ_BROKER_FD'
                    and (k.startswith(ENV_FORWARD_PREFIXES) or k in ENV_FORWARD_KEYS)
                ]
                r_fd, w_fd = os.pipe()
                proc: Optional[subprocess.Popen] = None
                try:
                    start = time.monotonic()
                    proc = pool.claim_and_dispatch(
                        data_dir=data_dir,
                        app_lib_dir=app_lib,
                        cp_apk=cp_apk,
                        env_pairs=env_pairs,
                        prop_pairs=prop_pairs,
                        activity_args=activity_args,
                        broker_fd=channel.fileno(),
                        stdout_fd=w_fd,
                        stderr_fd=w_fd,
                    )
                    os.close(w_fd)
                    w_fd = -1
                    if proc is None:
                        samples.append(
                            {
                                'exit_code': None,
                                'first_frame_ms': None,
                                'exit_ms': None,
                                'renderer': None,
                                'canvas': None,
                                'egl_match': None,
                                'error': 'claim_and_dispatch returned None',
                            }
                        )
                        continue
                    samples.append(_stream_process(proc, r_fd, start, args.timeout))
                finally:
                    if w_fd >= 0:
                        os.close(w_fd)
                    os.close(r_fd)
        result = _summarize_mode(samples)
        result['standby_boot_ms'] = standby_boot_ms
        return result
    finally:
        if pool is not None:
            pool.close()
        broker.close()
        os.environ.clear()
        os.environ.update(saved_env)
        shutil.rmtree(reg_dir, ignore_errors=True)


def run_benchmark(args: argparse.Namespace) -> Dict[str, object]:
    """Execute the requested startup modes and return the structured report."""
    apk = args.apk.resolve()
    report = inspect_apk(apk)
    manifest = normalize(apk, report['manifest'])
    package = manifest['package']
    sha256 = report['apk_sha256']
    has_native = bool(report['native_abis'])
    run_env = _build_runtime_env(
        base_env=dict(os.environ), headless=args.headless, has_native_abis=has_native
    )

    state_paths = [
        ROOT / 'data/apps' / package,
        ROOT / 'build/runs' / sha256,
    ]
    bench_root = ROOT / 'build/macos/benchmarks'
    bench_root.mkdir(parents=True, exist_ok=True)
    modes_to_run = ('cold', 'warm', 'warm-pool') if args.mode == 'all' else (args.mode,)

    version = (ROOT / 'VERSION').read_text(encoding='ascii').strip()
    results: Dict[str, object] = {}

    with tempfile.TemporaryDirectory(dir=bench_root, prefix='stash-') as stash_dir:
        stashed = stash_directories(state_paths, Path(stash_dir))
        try:
            if 'cold' in modes_to_run:
                cold_samples: List[Dict[str, object]] = []
                for _ in range(args.runs):
                    _clear_paths(state_paths)
                    cold_samples.append(_run_cli_launch(apk, args, run_env))
                results['cold'] = _summarize_mode(cold_samples)

            if 'warm' in modes_to_run or 'warm-pool' in modes_to_run:
                if not all(path.exists() for path in state_paths):
                    _run_cli_launch(apk, args, run_env)

            if 'warm' in modes_to_run:
                warm_samples = [_run_cli_launch(apk, args, run_env) for _ in range(args.runs)]
                results['warm'] = _summarize_mode(warm_samples)

            if 'warm-pool' in modes_to_run:
                results['warm-pool'] = _benchmark_warm_pool(
                    apk, report, manifest, args, run_env, bench_root
                )
        finally:
            restore_directories(stashed)

    return {
        'host': {
            'system': host_system(),
            'release': platform.release(),
            'machine': platform.machine(),
            'version': version,
        },
        'apk': {
            'path': str(args.apk),
            'package': package,
            'sha256': sha256,
            'native_abis': report['native_abis'],
        },
        'config': {
            'runs': args.runs,
            'frames': args.frames,
            'width': args.width,
            'height': args.height,
            'timeout': args.timeout,
            'headless': args.headless,
        },
        'modes': results,
    }


def main(argv: Optional[Sequence[str]] = None) -> int:
    args = parse_args(argv)
    payload = run_benchmark(args)
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(payload, indent=2) + '\n', encoding='utf-8')
    pkg = payload['apk']['package']
    print(f"STARTUP_BENCHMARK package={pkg} version={payload['host']['version']}")
    for mode_name, mode_data in payload['modes'].items():
        if not mode_data.get('available', True):
            print(f"  {mode_name}: unavailable ({mode_data.get('reason', 'unknown')})")
            continue
        ff = mode_data['first_frame_summary']
        ex = mode_data['exit_summary']
        extra = (
            f" standby_boot_ms={mode_data['standby_boot_ms']}"
            if 'standby_boot_ms' in mode_data
            else ''
        )
        print(
            f"  {mode_name}: ok={ff['count']}/{len(mode_data['samples'])}"
            f" first_frame_ms(min={ff['min_ms']}, med={ff['median_ms']}, p95={ff['p95_ms']})"
            f" exit_ms(med={ex['median_ms']}){extra}"
        )
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
