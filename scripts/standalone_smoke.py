#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Exercise a Linux fixture twice with just a copied standalone executable."""

import argparse
import hashlib
import json
import shutil
import subprocess
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def smoke(binary, fixture, probe, base):
    # Registered app launches add a process hash to the native library path.
    # Exercise the same >256-byte paths on a direct run without a signing key.
    home = base / ('test home ' + 'x' * 72)
    downloads = home / 'Downloads'
    downloads.mkdir(parents=True)
    exe = home / 'shiraz'
    apk = downloads / 'fixture app.apk'
    shutil.copy2(binary, exe)
    shutil.copy2(fixture, apk)
    with zipfile.ZipFile(apk, 'a') as archive:
        archive.write(probe, 'lib/x86_64/' + probe.name)
    original = hashlib.sha256(apk.read_bytes()).hexdigest()
    env = {
        'HOME': str(home),
        'PATH': str(home / 'empty'),
        'SHIRAZ_HOME': str(downloads / 'stale'),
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
    vm = runtime / 'context/art_standalone/out/host/linux-x86/bin/dalvikvm64'
    inode = vm.stat().st_ino
    work = runtime / 'build/runs' / original
    if len(bytes(work / 'app_lib' / probe.name)) <= 256:
        raise RuntimeError('Expected a long native library path')
    frame = runtime / 'build/fixture.ppm'
    replay = runtime / 'build/pointer.txt'
    replay.write_text('2 down 32 40\n3 up 32 40\n')
    env['SHIRAZ_INPUT_SCRIPT'] = str(replay)
    for count, name in enumerate([apk.name, './' + apk.name], start=1):
        frame.unlink(missing_ok=True)
        cmd = [
            exe,
            'run',
            name,
            '--width',
            '96',
            '--height',
            '160',
            '--frames',
            '12',
            '--timeout',
            '30',
            '--no-network',
            '--snapshot',
            frame,
        ]
        result = subprocess.run(
            cmd,
            cwd=downloads,
            timeout=45,
            env=env,
        )
        if result.returncode:
            stderr = work / 'stderr.log'
            if stderr.exists():
                print(stderr.read_text(errors='replace')[-3000:])
            raise RuntimeError(f'Standalone launch failed on invocation {count}')
        report = json.loads((work / 'result.json').read_text())
        if (
            report['exit_status']
            or not report['apk_unchanged']
            or report['runtime'] != 'standalone-art'
            or report['sandbox']['allow_network']
        ):
            raise RuntimeError(f'Unexpected launch report {report}')
        stdout = (work / 'stdout.log').read_text().splitlines()
        if 'cannot be preloaded' in (work / 'stderr.log').read_text(errors='replace'):
            raise RuntimeError('Missing preloaded Android library')
        markers = [
            'SHIRAZ_STANDALONE_LIBRARY_OK',
            'SHIRAZ_RUNTIME_CLEANUP_COMPLETE',
            f'SHIRAZ_STANDALONE_TAPS={count}',
        ]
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
    if list(downloads.iterdir()) != [apk]:
        raise RuntimeError('Unexpected output in the launch directory')
    print('Standalone ART, native loading, sandbox, input, pixels, reuse and persistence passed.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=ROOT / 'dist/rust-cli/bin/shiraz')
    parser.add_argument('--fixture', type=Path, default=ROOT / 'build/standalone-apk/fixture.apk')
    parser.add_argument(
        '--probe', type=Path, default=ROOT / 'build/standalone-apk/libshiraz-bionic-probe.so'
    )
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='shiraz-standalone-') as tmp:
        smoke(args.binary, args.fixture, args.probe, Path(tmp))


if __name__ == '__main__':
    main()
