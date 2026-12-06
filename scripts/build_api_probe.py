#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Build a stock-SDK Android API probe; optional NDK payloads stay in build/."""

import argparse
import hashlib
import json
import platform
import shutil
import struct
import subprocess
import sys
import zipfile
from pathlib import Path

from bootstrap_boot import compiler
from build_apk_fixture import TOOLS, tools
from probe_tls_fixtures import generate as tls_fixtures

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'src'))

SOURCE = ROOT / 'tests/api-probe'


def catalog():
    entries = json.loads((SOURCE / 'catalog.json').read_text())
    ids = set()
    for entry in entries:
        if set(entry) != {'id', 'category', 'expected', 'mode'}:
            raise ValueError('invalid catalog fields')
        if entry['id'] in ids or entry['mode'] not in ('automatic', 'manual'):
            raise ValueError('duplicate id or invalid mode')
        ids.add(entry['id'])
    return entries


def generated_sources(directory):
    def quote(value):
        return json.dumps(value, ensure_ascii=True)

    fingerprint = hashlib.sha256()
    for path in sorted(SOURCE.rglob('*')):
        if path.is_file():
            fingerprint.update(path.relative_to(SOURCE).as_posix().encode())
            fingerprint.update(b'\0')
            fingerprint.update(path.read_bytes())
            fingerprint.update(b'\0')
    entries = ',\n'.join(
        'new ProbeCase('
        + ','.join(quote(e[k]) for k in ('id', 'category', 'expected', 'mode'))
        + ')'
        for e in catalog()
    )
    directory.mkdir(parents=True, exist_ok=True)
    (directory / 'ProbeCatalog.java').write_text(
        'package org.shiraz.apiprobe;\nfinal class ProbeCatalog {\n'
        'static final ProbeCase[] CASES = {\n' + entries + '\n};\n}\n'
    )
    (directory / 'BuildConfig.java').write_text(
        'package org.shiraz.apiprobe;\nfinal class BuildConfig { static final String VERSION = '
        + quote((ROOT / 'VERSION').read_text().strip())
        + '; static final String FINGERPRINT = '
        + quote(fingerprint.hexdigest())
        + '; }\n'
    )


def append_dex(apk, dex):
    with zipfile.ZipFile(apk, 'a') as archive:
        entry = zipfile.ZipInfo('classes.dex', date_time=(1980, 1, 1, 0, 0, 0))
        padding = (-(archive.fp.tell() + 30 + len(entry.filename) + 4)) % 4
        entry.extra = struct.pack('<HH', 0xFFFF, padding) + b'\0' * padding
        archive.writestr(entry, dex.read_bytes())


def native_libraries(ndk, work):
    host = 'darwin-x86_64' if platform.system() == 'Darwin' else 'linux-x86_64'
    binaries = ndk / 'toolchains/llvm/prebuilt' / host / 'bin'
    result = []
    for abi, triple in [('x86_64', 'x86_64-linux-android'), ('arm64-v8a', 'aarch64-linux-android')]:
        compiler = binaries / (triple + '27-clang')
        if not compiler.is_file():
            raise SystemExit(f'NDK compiler missing: {compiler}')
        target = work / abi / 'libshiraz_api_probe.so'
        target.parent.mkdir()
        subprocess.run(
            [
                str(compiler),
                '-shared',
                '-fPIC',
                '-O2',
                '-Wall',
                '-Wextra',
                '-Werror',
                '-Wl,-z,max-page-size=16384',
                str(SOURCE / 'native_probe.c'),
                '-o',
                str(target),
                '-landroid',
                '-ljnigraphics',
                '-ldl',
            ],
            check=True,
            timeout=120,
        )
        result.append((target, f'lib/{abi}/{target.name}'))
    return result


def write_probe_ndk_headers(include_root):
    android_inc = include_root / 'android'
    android_inc.mkdir(parents=True, exist_ok=True)
    (android_inc / 'bitmap.h').write_text(
        '#pragma once\n'
        '#include <jni.h>\n'
        '#include <stdint.h>\n'
        'enum { ANDROID_BITMAP_RESULT_SUCCESS = 0, ANDROID_BITMAP_FORMAT_RGBA_8888 = 1 };\n'
        'typedef struct { uint32_t width, height, stride; int32_t format; uint32_t flags; } AndroidBitmapInfo;\n'
        'int AndroidBitmap_getInfo(JNIEnv*, jobject, AndroidBitmapInfo*);\n'
        'int AndroidBitmap_lockPixels(JNIEnv*, jobject, void**);\n'
        'int AndroidBitmap_unlockPixels(JNIEnv*, jobject);\n'
    )
    (android_inc / 'looper.h').write_text(
        '#pragma once\n'
        'enum { ALOOPER_PREPARE_ALLOW_NON_CALLBACKS = 1, ALOOPER_EVENT_INPUT = 1 };\n'
        'typedef struct ALooper ALooper;\n'
        'typedef int (*ALooper_callbackFunc)(int, int, void*);\n'
        'ALooper* ALooper_prepare(int);\n'
        'int ALooper_addFd(ALooper*, int, int, int, ALooper_callbackFunc, void*);\n'
        'int ALooper_pollOnce(int, int*, int*, void**);\n'
        'int ALooper_removeFd(ALooper*, int);\n'
    )
    (android_inc / 'native_window_jni.h').write_text(
        '#pragma once\n'
        '#include <jni.h>\n'
        '#include <stdint.h>\n'
        'typedef struct ANativeWindow ANativeWindow;\n'
        'ANativeWindow* ANativeWindow_fromSurface(JNIEnv*, jobject);\n'
        'int32_t ANativeWindow_getWidth(ANativeWindow*);\n'
        'int32_t ANativeWindow_getHeight(ANativeWindow*);\n'
        'void ANativeWindow_release(ANativeWindow*);\n'
    )
    (android_inc / 'hardware_buffer.h').write_text(
        '#pragma once\n'
        '#include <stdint.h>\n'
        'enum {\n'
        '  AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM = 1,\n'
        '  AHARDWAREBUFFER_USAGE_CPU_READ_OFTEN = 3ULL,\n'
        '  AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN = 0x30ULL,\n'
        '};\n'
        'typedef struct AHardwareBuffer AHardwareBuffer;\n'
        'typedef struct {\n'
        '  uint32_t width, height, layers, format;\n'
        '  uint64_t usage;\n'
        '  uint32_t stride, rfu0;\n'
        '  uint64_t rfu1;\n'
        '} AHardwareBuffer_Desc;\n'
        'typedef struct ARect { int32_t left, top, right, bottom; } ARect;\n'
        'int AHardwareBuffer_allocate(const AHardwareBuffer_Desc*, AHardwareBuffer**);\n'
        'void AHardwareBuffer_describe(const AHardwareBuffer*, AHardwareBuffer_Desc*);\n'
        'int AHardwareBuffer_lock(AHardwareBuffer*, uint64_t, int32_t, const ARect*, void**);\n'
        'int AHardwareBuffer_unlock(AHardwareBuffer*, int32_t*);\n'
        'void AHardwareBuffer_release(AHardwareBuffer*);\n'
    )
    (android_inc / 'sharedmem.h').write_text(
        '#pragma once\n'
        '#include <stddef.h>\n'
        'int ASharedMemory_create(const char*, size_t);\n'
        'size_t ASharedMemory_getSize(int);\n'
    )


def guest_toolchain_libraries(work):
    if platform.system() != 'Darwin':
        raise SystemExit('--guest-toolchain is currently implemented for macOS arm64-v8a hosts')
    lld = ROOT / '.deps/guest-toolchain/bin/ld.lld'
    bionic_inc = ROOT / '.deps/bionic-headers/sysroot/include'
    jni_inc = ROOT / 'context/art_standalone/libnativehelper/include/nativehelper'
    for required in (lld, bionic_inc, jni_inc):
        if not required.exists():
            raise SystemExit(f'Missing guest toolchain dependency: {required}')
    ndk_headers = work / 'ndk-headers'
    write_probe_ndk_headers(ndk_headers)
    stub_dir = work / 'guest-stubs'
    stub_dir.mkdir(parents=True, exist_ok=True)
    stubs = {
        'android': [
            'ALooper_prepare',
            'ALooper_addFd',
            'ALooper_pollOnce',
            'ALooper_removeFd',
            'ANativeWindow_fromSurface',
            'ANativeWindow_getWidth',
            'ANativeWindow_getHeight',
            'ANativeWindow_release',
            'ASharedMemory_create',
            'ASharedMemory_getSize',
            'AHardwareBuffer_allocate',
            'AHardwareBuffer_describe',
            'AHardwareBuffer_lock',
            'AHardwareBuffer_unlock',
            'AHardwareBuffer_release',
        ],
        'jnigraphics': [
            'AndroidBitmap_getInfo',
            'AndroidBitmap_lockPixels',
            'AndroidBitmap_unlockPixels',
        ],
        'dl': ['dlopen', 'dlsym', 'dlclose'],
        'c': [
            'pipe',
            'read',
            'write',
            'close',
            'strcmp',
            'strlen',
            'memcpy',
            'memset',
            'pthread_create',
            'pthread_join',
            'mmap',
            'munmap',
            'clock_gettime',
        ],
    }
    libc_map = ROOT / 'tests/darwin/guest/deps/libc.map'
    for lib, symbols in stubs.items():
        c_file = stub_dir / f'{lib}.c'
        o_file = stub_dir / f'{lib}.o'
        so_file = stub_dir / f'lib{lib}.so'
        c_file.write_text(''.join(f'void {sym}(void) {{}}\n' for sym in symbols))
        subprocess.run(
            [
                'xcrun',
                'clang',
                '--target=aarch64-linux-android27',
                '-ffreestanding',
                '-fno-builtin',
                '-fPIC',
                '-fno-stack-protector',
                '-O2',
                '-c',
                str(c_file),
                '-o',
                str(o_file),
            ],
            check=True,
            timeout=60,
        )
        link_cmd = [
            str(lld),
            '-shared',
            '--hash-style=both',
            '-z',
            'max-page-size=16384',
            '-soname',
            f'lib{lib}.so',
        ]
        if lib == 'c' and libc_map.is_file():
            link_cmd.append(f'--version-script={libc_map}')
        link_cmd.extend([str(o_file), '-o', str(so_file)])
        subprocess.run(link_cmd, check=True, timeout=60)
    obj = work / 'arm64-v8a/native_probe.o'
    target = work / 'arm64-v8a/libshiraz_api_probe.so'
    target.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            'xcrun',
            'clang',
            '--target=aarch64-linux-android27',
            '-mno-outline-atomics',
            f'-I{jni_inc}',
            f'-I{ndk_headers}',
            '-isystem',
            str(bionic_inc),
            '-ffreestanding',
            '-fPIC',
            '-fno-stack-protector',
            '-O2',
            '-Wall',
            '-Wextra',
            '-Werror',
            '-c',
            str(SOURCE / 'native_probe.c'),
            '-o',
            str(obj),
        ],
        check=True,
        timeout=120,
    )
    subprocess.run(
        [
            str(lld),
            '-shared',
            '--hash-style=both',
            '--no-undefined',
            '-z',
            'now',
            '-z',
            'max-page-size=16384',
            '-soname',
            'libshiraz_api_probe.so',
            str(obj),
            f'-L{stub_dir}',
            '-landroid',
            '-ljnigraphics',
            '-ldl',
            '-lc',
            '-o',
            str(target),
        ],
        check=True,
        timeout=120,
    )
    return [(target, 'lib/arm64-v8a/libshiraz_api_probe.so')]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        '--ndk',
        type=Path,
        help='Existing local Android NDK; builds x86_64 and arm64-v8a JNI probes',
    )
    parser.add_argument(
        '--guest-toolchain',
        action='store_true',
        help='Build arm64-v8a JNI/NDK probe payload using the in-tree Darwin guest toolchain',
    )
    args = parser.parse_args()
    if args.ndk and args.guest_toolchain:
        parser.error('Use either --ndk or --guest-toolchain, not both')
    tools()
    work = ROOT / 'build/android-api-probe'
    work.mkdir(parents=True, exist_ok=True)
    scratch = work / 'work'
    if scratch.exists():
        shutil.rmtree(scratch)
    scratch.mkdir()
    assets = scratch / 'assets'
    shutil.copytree(SOURCE / 'assets', assets)
    tls_fixtures(assets)
    classes, generated = scratch / 'classes', scratch / 'generated'
    classes.mkdir()
    generated_sources(generated)
    resources, pending = scratch / 'resources.zip', scratch / 'pending.apk'
    subprocess.run(
        [str(TOOLS / 'aapt2'), 'compile', '--dir', str(SOURCE / 'res'), '-o', str(resources)],
        check=True,
        timeout=120,
    )
    subprocess.run(
        [
            str(TOOLS / 'aapt2'),
            'link',
            '-o',
            str(pending),
            '--manifest',
            str(SOURCE / 'AndroidManifest.xml'),
            '-I',
            str(TOOLS / 'android.jar'),
            '--version-code',
            '1',
            '--version-name',
            (ROOT / 'VERSION').read_text().strip(),
            '--java',
            str(generated),
            '-A',
            str(assets),
            str(resources),
        ],
        check=True,
        timeout=120,
    )
    subprocess.run(
        [
            'javac',
            '--release',
            '8',
            '-Xlint:-options',
            '-cp',
            str(TOOLS / 'android.jar'),
            '-d',
            str(classes),
            *map(str, sorted(SOURCE.glob('*.java')) + sorted(generated.rglob('*.java'))),
        ],
        check=True,
        timeout=120,
    )
    program = scratch / 'classes.jar'
    with zipfile.ZipFile(program, 'w') as archive:
        for path in sorted(classes.rglob('*.class')):
            archive.write(path, path.relative_to(classes).as_posix())
    dex_dir = scratch / 'dex'
    dex_dir.mkdir()
    subprocess.run(
        [
            'java',
            '-cp',
            str(compiler(ROOT)),
            'com.android.tools.r8.D8',
            '--min-api',
            '27',
            '--lib',
            str(TOOLS / 'android.jar'),
            '--output',
            str(dex_dir),
            str(program),
        ],
        check=True,
        timeout=120,
    )
    if sorted(p.name for p in dex_dir.iterdir()) != ['classes.dex']:
        raise SystemExit('Probe must fit one DEX; refusing partial output')
    dex = dex_dir / 'classes.dex'
    append_dex(pending, dex)
    if args.ndk or args.guest_toolchain:
        native_files = (
            native_libraries(args.ndk.resolve(), scratch)
            if args.ndk
            else guest_toolchain_libraries(scratch)
        )
        with zipfile.ZipFile(pending, 'a') as archive:
            for path, name in native_files:
                archive.write(path, name)
    apk = work / 'api-probe-unsigned.apk'
    pending.replace(apk)
    has_jni = bool(args.ndk or args.guest_toolchain)
    print(f'API_PROBE_APK {apk}\nCATALOG {len(catalog())} cases; JNI payloads: {has_jni}; unsigned')


if __name__ == '__main__':
    main()
