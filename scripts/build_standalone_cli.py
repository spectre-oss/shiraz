#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Package the static Rust CLI, its helpers, and a relocatable Linux ART runtime."""

import argparse
import gzip
import hashlib
import os
import platform
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

import build_appimage as runtime
from standalone_notices import rust_notices

ROOT = runtime.ROOT
HOST = runtime.HOST
MAGIC = b'SHIRAZ-LINUX-01!'
LOADERS = {'x86_64': 'ld-linux-x86-64.so.2', 'aarch64': 'ld-linux-aarch64.so.1'}
TOOLS = ('shiraz-cli', 'shiraz-daemon', 'shiraz-sandbox-exec')
ALIASES = ('shiraz', 'shiraz-ctl', 'shiraz-install-apk', 'shiraz-launch')
# Only production build targets belong here. In particular never glob build/, which
# also contains test binaries, APK payloads, and run directories.
BRIDGES = (
    *(f'lib{name}.so' for name in runtime.RUNTIME_LIBS),
    'libshiraz-power.so',
    'libshiraz-warm-pool.so',
    'libandroid.so.0',
    'libEGL_shim.so',
    'libEGL_shiraz.so.1',
    'libEGL.so',
    'libEGL.so.1',
    'libGLESv3.so',
    'libnativewindow.so',
    'libmediandk.so',
    'libsync.so',
    'libOpenSLES.so',
    'libOpenSLES.so.1',
    'libaaudio.so',
    'liblog.so',
    'libicu.so',
    'libamidi.so',
    'libcamera2ndk.so',
    'libOpenMAXAL.so',
    'libbinder_ndk.so',
    'libneuralnetworks.so',
    'libvulkan.so',
)
LOCAL_LIBS = (
    'libc_bio.so.0',
    'libdl_bio.so.0',
    'libpthread_bio.so.0',
    'libstdc++_bio.so.0',
    'libwolfssl.so',
)


def host_architecture():
    arch = platform.machine()
    if sys.platform != 'linux' or arch not in LOADERS:
        raise RuntimeError('The standalone CLI requires a native Linux x86-64 or ARM64 builder')
    return arch


def static_tool(source, dest):
    runtime.require_architecture(source, host_architecture())
    dynamic = subprocess.check_output(['readelf', '-d', source], text=True)
    if '(NEEDED)' in dynamic:
        raise RuntimeError(f'{source.name} must be statically linked for Linux musl')
    runtime.copy_file(source, dest)
    dest.chmod(0o755)
    subprocess.run(['strip', '--strip-unneeded', dest], check=True)


def stage(work, binaries):
    arch = host_architecture()
    multiarch = f'{arch}-linux-gnu'
    root = work / 'runtime'
    for tool in TOOLS:
        static_tool(binaries / tool, root / 'bin' / tool)
    for alias in ALIASES:
        os.link(root / 'bin/shiraz-cli', root / 'bin' / alias)
    for name in (
        'VERSION',
        'config/app.properties',
        'config/app-arm64.properties',
        'build/shiraz-framework.jar',
        'build/framework-res/framework-res.apk',
    ):
        runtime.copy_file(ROOT / name, root / name)
    for name in ('build/shiraz-legacy-http.jar', 'build/libshiraz-video.so'):
        if (ROOT / name).is_file():
            runtime.copy_file(ROOT / name, root / name)

    # Keep the CLI's source-layout paths while using the same dependency resolver,
    # graphics drivers, library ABI checks, and public roots as AppImage packaging.
    libraries = runtime.Libraries(work)
    runtime.select_unwind(libraries, multiarch)
    art = root / HOST.relative_to(ROOT)
    for name in ('dalvikvm64', 'dex2oat'):
        source = HOST / 'bin' / name
        if name == 'dalvikvm64' and not source.is_file():
            source = HOST / 'bin/dalvikvm'
        runtime.copy_file(source, art / 'bin' / name)
        libraries.scan(source)
    for jar in runtime.JARS:
        runtime.copy_file(HOST / 'framework' / jar, art / 'framework' / jar)
    for source in sorted((HOST / 'lib64').glob('*.so*')):
        if runtime.elf(source):
            libraries.add(source)
            runtime.copy_file(source, art / 'lib64' / source.name)
    for name in LOCAL_LIBS:
        libraries.add(ROOT / '.local/lib' / name)
    for name in BRIDGES:
        source = ROOT / 'build' / name
        runtime.copy_file(source, root / 'build' / name)
        libraries.scan(source)
    runtime.package_display(libraries, multiarch)
    runtime.package_media(libraries)
    runtime.package_bionic_libc(libraries)
    share = work / 'usr/share'
    runtime.package_bionic_config(share)
    for subdir in ('espeak-ng-data', 'shiraz/fonts'):
        shutil.copytree(ROOT / '.local/share' / subdir, share / subdir)
    runtime.copy_file(
        ROOT / 'packaging/android-fonts.xml', share / 'shiraz/fonts/android-fonts.xml'
    )
    runtime.package_fontconfig(share / 'shiraz')
    cache = ROOT / '.deps/appimage-tools' / arch
    cache.mkdir(parents=True, exist_ok=True)
    runtime.package_trust_store(
        work, share / 'shiraz', runtime.fetch('mozilla-ca.pem', cache, arch)
    )
    runtime.notices(share / 'shiraz', libraries, standalone_cli=True)
    (work / 'usr').rename(root / '.local')

    patchelf = shutil.which('patchelf') or ROOT / '.local/bin/patchelf'
    if not Path(patchelf).is_file():
        raise RuntimeError('Packaging requires patchelf. Run make packaging-tools first.')
    for folder in (root / 'build', art, root / '.local/lib'):
        for path in folder.rglob('*'):
            if path.is_file() and not path.is_symlink() and runtime.elf(path):
                runtime.require_architecture(path, arch)
                path.chmod(path.stat().st_mode | 0o200)
                subprocess.run([patchelf, '--remove-rpath', path], check=True)
                subprocess.run(['strip', '--strip-unneeded', path], check=True)
    check_runtime(root)
    return root


def check_runtime(root):
    loader = LOADERS[host_architecture()]
    art = root / HOST.relative_to(ROOT)
    lib = root / '.local/lib'
    for path in (
        art / 'lib64/libandroidfw.so',
        art / 'lib64/libart-compiler.so',
        art / 'lib64/libwolfssljni.so',
        lib / loader,
        root / '.local/share/espeak-ng-data/phondata',
        root / '.local/share/shiraz/fonts/NotoColorEmoji.ttf',
        root / '.local/share/shiraz/fonts/NotoColorEmoji-LICENSE.txt',
        root / '.local/share/shiraz/fonts/LICENSE',
        root / '.local/share/shiraz/fonts/NotoSansSymbols-Regular.ttf',
        root / '.local/share/shiraz/fonts/NotoSansSymbols2-Regular.ttf',
    ):
        if not path.is_file():
            raise RuntimeError(f'Missing runtime input {path.relative_to(root)}')
    search = os.pathsep.join(map(str, (lib, art / 'lib64', root / 'build')))
    for name in ('dalvikvm64', 'dex2oat'):
        result = subprocess.check_output(
            [lib / loader, '--library-path', search, '--list', art / 'bin' / name],
            text=True,
            env={'LC_ALL': 'C'},
        )
        for line in result.splitlines():
            if ' => ' in line:
                resolved = Path(line.split(' => ', 1)[1].rsplit(' (', 1)[0])
                if not resolved.is_relative_to(root):
                    raise RuntimeError(f'Unbundled {name} dependency: {line.strip()}')


def check_release_runtime(root):
    """dlopen dependencies aren't verified by the normal executable checks."""
    capture = root / 'build/libshiraz-capture.so'
    dynamic = subprocess.check_output(['readelf', '-d', capture], text=True)
    if '(NEEDED)' not in dynamic or '[libpipewire-0.3.so.0]' not in dynamic:
        raise RuntimeError(
            'Release needs PipeWire camera support. Install libpipewire-0.3-dev before make build.'
        )
    for relative in (
        'lib/libpipewire-0.3.so.0',
        'lib/pipewire-0.3/libpipewire-module-protocol-native.so',
        'lib/spa-0.2/audioconvert/libspa-audioconvert.so',
        'lib/alsa-lib/libasound_module_pcm_pipewire.so',
        'share/pipewire/client.conf',
        'share/alsa/alsa.conf',
        'share/alsa/alsa.conf.d/50-pipewire.conf',
        'share/shiraz/licenses/Rust.txt',
    ):
        path = root / '.local' / relative
        if not path.is_file() or not path.stat().st_size:
            raise RuntimeError(f'Missing release dependency {relative}')


def write_archive(root, out):
    # Emit only regular files and earlier hard links. Deduplicate identical copies
    # (including ART sonames) without retaining staging or host symlinks.
    # The temporary directory itself can have a symlinked ancestor (macOS /var).
    root = root.resolve(strict=True)
    seen = {}
    size = 0
    with gzip.GzipFile(fileobj=out, filename='', mode='wb', mtime=0, compresslevel=6) as gz:
        with tarfile.open(fileobj=gz, mode='w|', format=tarfile.PAX_FORMAT) as tar:
            paths = sorted(p for p in root.rglob('*') if p.is_file())
            if len(paths) > 16384:
                raise RuntimeError('Too many runtime files')
            for path in paths:
                name = path.relative_to(root).as_posix()
                if path.suffix == '.apk' and name != 'build/framework-res/framework-res.apk':
                    raise RuntimeError('Refusing to include an application APK')
                if not path.resolve(strict=True).is_relative_to(root):
                    raise RuntimeError(f'Runtime link escapes staging directory: {name}')
                entry = tarfile.TarInfo(name)
                entry.mode = 0o755 if path.stat().st_mode & 0o111 else 0o644
                key = (runtime.sha256(path), entry.mode)
                if key in seen:
                    entry.type = tarfile.LNKTYPE
                    entry.linkname = seen[key]
                    tar.addfile(entry)
                else:
                    entry.size = path.stat().st_size
                    size += entry.size
                    if size > 2 * 1024**3:
                        raise RuntimeError('Unpacked runtime exceeds launcher limit')
                    with path.open('rb') as src:
                        tar.addfile(entry, src)
                    seen[key] = name
    return size


def install_bundle(stub, output):
    # The release checksum covers the entire executable, including its launcher
    # and trailer. sha256sum should work from any download directory.
    work = stub.parent
    checksum = work / 'shiraz.sha256'
    checksum.write_text(f'{runtime.sha256(stub)}  shiraz\n', encoding='ascii')
    os.link(stub, work / 'shiraz-cli')
    for name in (*ALIASES, *TOOLS):
        dest = work / name
        if name not in ('shiraz', 'shiraz-cli'):
            dest.symlink_to('shiraz')
        # Atomic replacement also upgrades a previous thin shiraz -> shiraz-cli symlink.
        dest.replace(output / name)
    checksum.replace(output / checksum.name)


def package(binaries, output, release_manifest=None):
    host_architecture()
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output, prefix='.package-') as tmp:
        work = Path(tmp)
        stub = work / 'shiraz'
        static_tool(binaries / 'shiraz-standalone', stub)
        root = stage(work, binaries)
        if release_manifest:
            rust_notices(
                release_manifest,
                ('shiraz-standalone', *TOOLS),
                root / '.local/share/shiraz/licenses/Rust.txt',
            )
            check_release_runtime(root)
        with stub.open('r+b') as out:
            offset = out.seek(0, os.SEEK_END)
            size = write_archive(root, out)
            length = out.tell() - offset
            if length > 1024**3:
                raise RuntimeError('Compressed runtime exceeds launcher limit')
            out.seek(offset)
            digest = hashlib.file_digest(out, 'sha256').digest()
            out.seek(0, os.SEEK_END)
            out.write(struct.pack('<Q32s16s', length, digest, MAGIC))
        install_bundle(stub, output)
        print(
            f'{output / "shiraz"} ({(offset + length) / 1024**2:.1f} MiB, '
            f'{size / 1024**2:.1f} MiB unpacked)'
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, required=True, help='Rust musl release directory')
    parser.add_argument('--output-dir', type=Path, default=ROOT / 'dist/rust-cli/bin')
    parser.add_argument(
        '--release-manifest', type=Path, help='Rust workspace manifest for offline release notices'
    )
    args = parser.parse_args()
    package(args.bin_dir.resolve(), args.output_dir.resolve(), args.release_manifest)


if __name__ == '__main__':
    main()
