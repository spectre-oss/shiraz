#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Exercise a Linux fixture with just a copied standalone executable."""

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import tempfile
import zipfile
from contextlib import ExitStack
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
USERNS_RESTRICTION = Path('/proc/sys/kernel/apparmor_restrict_unprivileged_userns')


def hosted_userns(runtime, cleanup):
    """Allow only this fixture's extracted sandbox helper to set up its user namespace."""
    if (
        os.environ.get('GITHUB_ACTIONS') != 'true'
        or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted'
    ):
        raise RuntimeError('The test profile is only for GitHub-hosted runners')
    if not USERNS_RESTRICTION.is_file() or USERNS_RESTRICTION.read_text().strip() != '1':
        return
    helper = runtime / 'bin/shiraz-sandbox-exec'
    # Never grant a wildcard attachment, follow a link, or interpret profile syntax.
    if (
        not re.fullmatch(r'/[A-Za-z0-9_./ -]+', str(helper))
        or not re.fullmatch(r'[0-9a-f]{64}', runtime.name)
        or helper.resolve(strict=True) != helper
        or not helper.is_file()
    ):
        raise RuntimeError('Invalid smoke-test sandbox helper path')
    name = hashlib.sha256(os.fsencode(helper)).hexdigest()[:16]
    profile = f'''abi <abi/4.0>,
profile shiraz-fixture-{name} "{helper}" flags=(unconfined) {{
  userns,
}}
'''

    def apply(operation):
        subprocess.run(
            ['/usr/bin/sudo', '-n', '/sbin/apparmor_parser', operation],
            input=profile,
            text=True,
            check=True,
            timeout=30,
        )

    apply('-a')
    cleanup.callback(apply, '-R')
    print('Enabled user namespaces for the isolated fixture sandbox helper', flush=True)


def smoke(binary, fixture, probe, base, pipewire_probe=None, *, hosted_cleanup=None):
    # Registered app launches add a process hash to the native library path.
    # Exercise the same >256-byte paths on a direct run without a signing key.
    home = base / ('test home ' + 'x' * 72)
    downloads = home / 'Downloads'
    downloads.mkdir(parents=True)
    exe = home / 'shiraz'
    apk = downloads / 'fixture app.apk'
    shutil.copy2(binary, exe)
    shutil.copy2(fixture, apk)
    private = downloads / 'Private.txt'
    private.write_bytes(b'never selected')
    selected = downloads / 'Selected test.txt'
    selected.write_bytes(b'ok')
    with zipfile.ZipFile(apk, 'a') as archive:
        abi = {'x86_64': 'x86_64', 'aarch64': 'arm64-v8a'}[platform.machine()]
        archive.write(probe, f'lib/{abi}/{probe.name}')
    original = hashlib.sha256(apk.read_bytes()).hexdigest()
    env = {
        'HOME': str(home),
        'PATH': str(home / 'empty'),
        'SHIRAZ_HOME': str(downloads / 'stale'),
        'SHIRAZ_FIXTURE_DOWNLOADS': str(downloads),
        'SHIRAZ_AUDIO_DEVICE': 'null',
        'SDL_VIDEODRIVER': 'dummy',
        'SDL_RENDER_DRIVER': 'software',
    }
    version = subprocess.check_output([exe, '--version'], cwd=downloads, env=env, text=True)
    if version.strip() != 'Shiraz ' + (ROOT / 'VERSION').read_text().strip():
        raise RuntimeError(f'Unexpected bundled version {version!r}')
    apps = home / 'applications'
    subprocess.run(
        [exe, 'install-desktop', apk.name, '--applications-dir', apps, '--no-network'],
        env=env,
        cwd=downloads,
        check=True,
    )
    (desktop,) = apps.glob('*.desktop')
    if f'Exec="{exe}" "run"' not in desktop.read_text():
        raise RuntimeError('Desktop entry does not point to the copied executable')
    (runtime,) = (home / '.cache/shiraz/standalone').iterdir()
    if pipewire_probe:
        from pipewire_smoke import test_runtime

        test_runtime(runtime, pipewire_probe.resolve())
    if hosted_cleanup is not None:
        hosted_userns(runtime, hosted_cleanup)
    vm = runtime / 'context/art_standalone/out/host/linux-x86/bin/dalvikvm64'
    inode = vm.stat().st_ino
    runs = runtime / 'build/runs' / original
    work = runs
    if len(bytes(work / 'app_lib' / probe.name)) <= 256:
        raise RuntimeError('Expected a long native library path')
    frame = runtime / 'build/fixture.ppm'
    replay = downloads / 'pointer.txt'
    metrics = downloads / 'frames.txt'
    replay.write_text('2 down 32 40\n3 up 32 40\n')
    env['SHIRAZ_INPUT_SCRIPT'] = str(replay)
    env['SHIRAZ_FRAME_STATS'] = str(metrics)
    settings = home / '.config/shiraz/config.json'
    seen_logs = set()
    for count, (name, enabled) in enumerate(
        [(apk.name, False), ('./' + apk.name, True), (apk.name, False), (apk.name, True)], start=1
    ):
        env['SHIRAZ_FIXTURE_PLAY'] = 'on' if enabled else 'off'
        env['SHIRAZ_TEST_LOCATION'] = '29.61,52.51,6'
        env['SHIRAZ_INTERNAL_GOOGLE_SERVICES'] = '0' if enabled else '1'
        if count == 3:
            settings.parent.mkdir(parents=True, exist_ok=True)
            settings.write_text('{"enable_google_services": true}')
        frame.unlink(missing_ok=True)
        if count == 2:
            # Keep desktop integration deterministic on builders without a session bus.
            # The first host dialog cancels. Its replacement selects one file.
            helper = home / 'tools' / 'kdialog'
            helper.parent.mkdir()
            helper.write_text(
                '#!/bin/sh\n'
                'if [ ! -e "$HOME/cancelled" ]; then : > "$HOME/cancelled"; exit 1; fi\n'
                'printf "%s\\n" "$HOME/Downloads/Selected test.txt"\n'
            )
            helper.chmod(0o700)
            env['PATH'] = str(helper.parent)
            env['DBUS_SESSION_BUS_ADDRESS'] = 'unix:path=/nonexistent/shiraz-test-bus'
            # A legacy development override must not bypass the host dialog.
            env['SHIRAZ_PICK_FILE'] = str(private)
        cmd = [
            exe,
            'run',
            name,
            '--width',
            '96',
            '--height',
            '160',
            '--frames',
            '120' if count == 2 else '12',
            '--timeout',
            '30',
            '--no-network',
            '--snapshot',
            frame,
        ]
        if count == 2:
            cmd.append('--enable-google-services')
        elif count == 3:
            cmd.append('--disable-google-services')
        state = home / ('.local/state' if count <= 2 else 'state override')
        env['XDG_STATE_HOME'] = 'relative' if count <= 2 else str(state)
        result = subprocess.run(
            cmd,
            cwd=downloads,
            timeout=45,
            env=env,
        )
        profiles = list((runs / 'profiles').glob('*'))
        if len(profiles) != 1:
            raise RuntimeError('Expected exactly one private working directory')
        work = profiles[0]
        new_logs = set(state.glob('shiraz/*/runs/run-*')) - seen_logs
        if len(new_logs) != 1:
            raise RuntimeError(f'Expected one new log directory on invocation {count}')
        logs = new_logs.pop()
        seen_logs.add(logs)
        for path in (logs, logs / 'stdout.log', logs / 'stderr.log'):
            if path.stat().st_mode & 0o077:
                raise RuntimeError('Non-private activity log')
        if result.returncode:
            stderr = logs / 'stderr.log'
            if stderr.exists():
                print(stderr.read_text(errors='replace')[-3000:])
            raise RuntimeError(f'Standalone launch failed on invocation {count}')
        if b'Fontconfig warning: "/usr/share/fontconfig/' in (logs / 'stderr.log').read_bytes():
            raise RuntimeError('Packaged Fontconfig read incompatible host rules')
        report = json.loads((work / 'result.json').read_text())
        plan = json.loads((work / 'sandbox-plan.json').read_text())
        for grant in plan['read_only_paths'] + plan['read_write_paths']:
            path = Path(grant)
            if path in {
                private,
                selected,
                downloads,
                apk,
                home,
                runtime,
                runs,
                work,
                state,
                logs,
                Path('/tmp'),
            }:
                raise RuntimeError('Unexpected host directory or document in guest mounts')
        if (
            report['exit_status']
            or not report['apk_unchanged']
            or report['runtime'] != 'standalone-art'
            or report['sandbox']['allow_network']
        ):
            raise RuntimeError(f'Unexpected launch report {report}')
        if logs.parent.parent.name != report['package'] or (work / 'stdout.log').exists():
            raise RuntimeError('Standalone logs must use per-package state')
        stdout = (logs / 'stdout.log').read_text().splitlines()
        if 'cannot be preloaded' in (logs / 'stderr.log').read_text(errors='replace'):
            raise RuntimeError('Missing preloaded Android library')
        markers = [
            'SHIRAZ_STANDALONE_LIBRARY_OK',
            'SHIRAZ_STANDALONE_PLAY_ON_OK' if enabled else 'SHIRAZ_STANDALONE_PLAY_OFF_OK',
            'SHIRAZ_RUNTIME_CLEANUP_COMPLETE',
            f'SHIRAZ_STANDALONE_TAPS={count}',
        ]
        if count == 2:
            markers.append('SHIRAZ_STANDALONE_FILE_PICKER_OK')
        for marker in markers:
            if marker not in stdout:
                raise RuntimeError(f'Fixture did not emit {marker}')
        header = b'P6\n96 160\n255\n'
        pixels = frame.read_bytes()
        if not pixels.startswith(header) or len(pixels) != len(header) + 96 * 160 * 3:
            raise RuntimeError('Invalid native surface snapshot')
        expected = bytes([16, 32, 48]) if count == 1 else bytes([32, 64, 96])
        if pixels[len(header) :][:3] != bytes([136, 16, 24]) or pixels[-3:] != expected:
            raise RuntimeError('Unexpected fixture canvas colors')
        if original != hashlib.sha256(apk.read_bytes()).hexdigest() or vm.stat().st_ino != inode:
            raise RuntimeError('The APK or the installed runtime was replaced')
    app_data = home / '.local/share/shiraz/data/apps' / report['package']
    if not app_data.is_dir() or app_data.stat().st_mode & 0o077:
        raise RuntimeError('Expected a private persistent application directory')
    if not metrics.read_text().strip():
        raise RuntimeError('No frame timing measurements')
    if set(downloads.iterdir()) != {apk, private, selected, replay, metrics}:
        raise RuntimeError('Unexpected output in the launch directory')
    if private.read_bytes() != b'never selected' or selected.read_bytes() != b'ok':
        raise RuntimeError('Host document changed')
    if list(app_data.rglob('.picked-*')):
        raise RuntimeError('Session document copy was retained')
    print(
        'Standalone ART, native loading, file isolation, picker, input, pixels, persistence '
        'and opt-in Play services passed.'
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=ROOT / 'dist/rust-cli/bin/shiraz')
    parser.add_argument('--pipewire-probe', type=Path)
    parser.add_argument('--github-hosted-userns', action='store_true')
    parser.add_argument('--fixture', type=Path, default=ROOT / 'build/standalone-apk/fixture.apk')
    parser.add_argument(
        '--probe', type=Path, default=ROOT / 'build/standalone-apk/libshiraz-bionic-probe.so'
    )
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='shiraz-standalone-') as tmp, ExitStack() as cleanup:
        smoke(
            args.binary,
            args.fixture,
            args.probe,
            Path(tmp),
            args.pipewire_probe,
            hosted_cleanup=cleanup if args.github_hosted_userns else None,
        )


if __name__ == '__main__':
    main()
