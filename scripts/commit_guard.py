#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Reject local artifacts and obvious credentials in the staged snapshot."""

import hashlib
import re
import subprocess
from pathlib import PurePosixPath

FORBIDDEN_DIRS = {
    'context',
    '.deps',
    '.local',
    'build',
    'dist',
    'data',
    'runs',
    'docs',
    'doc',
    'secrets',
    'credentials',
    '__pycache__',
}
PUBLIC_DOCS = {
    'docs/README.md',
    'docs/DEVELOPMENT.md',
    'docs/BUILDER.md',
    'docs/WEB.md',
    'docs/AI_CONTRIBUTING.md',
    'docs/tested.md',
    'docs/others/droidloom.md',
    'docs/macos_final_goal.md',
    'docs/windows_final_goal.md',
    'docs/cross_platform.md',
    'docs/framework_final_goal.md',
    'docs/ndk_final_goal.md',
    'docs/MISSING_ANDROID_LIBRARIES.md',
    'docs/rust_parity_gaps.md',
    'docs/competitor_comparison.md',
    'docs/experiments/README.md',
    'docs/experiments/flutter/README.md',
    'docs/experiments/flutter/OBTAINIUM.md',
    'docs/experiments/flutter/EMBER_QUEST.md',
    'docs/experiments/react-native/README.md',
    'docs/experiments/react-native/JOPLIN.md',
    'docs/experiments/react-native/SEN_214_CALCULATOR.md',
    'docs/experiments/unity/README.md',
    'docs/experiments/unity/2048.md',
    'docs/experiments/unity/LUCAS_DOGGIEHOOD.md',
    'docs/experiments/libgdx/README.md',
    'docs/experiments/libgdx/UNCIV.md',
    'docs/experiments/godot/README.md',
    'docs/experiments/godot/ABRA_CA_BUBBLE.md',
    'docs/experiments/godot/TINY_CRATE.md',
    'docs/experiments/arc/README.md',
    'docs/experiments/arc/MINDUSTRY.md',
    'docs/experiments/sdl/README.md',
    'docs/experiments/sdl/SUPERTUX.md',
    'docs/spec/README.md',
    'docs/spec/apk-and-package-registry.md',
    'docs/spec/runtime-launch-and-warm-pool.md',
    'docs/spec/service-broker-and-background-ipc.md',
    'docs/spec/security-and-sandboxing.md',
    'docs/spec/native-graphics-and-media.md',
    'docs/spec/native-ndk-and-guest-loaders.md',
    'docs/spec/java-framework-and-runtime.md',
    'docs/spec/companions-build-and-testing.md',
    'docs/spec/rust-refactor-blueprint.md',
}
FORBIDDEN_SUFFIXES = {
    '.apk',
    '.apks',
    '.aab',
    '.dex',
    '.jar',
    '.class',
    '.so',
    '.a',
    '.o',
    '.elf',
    '.appimage',
    '.exe',
    '.bin',
    '.zip',
    '.gz',
    '.xz',
    '.log',
    '.sqlite',
    '.pem',
    '.key',
    '.p12',
    '.pfx',
    '.jks',
    '.keystore',
    '.pyc',
}
SECRET = re.compile(
    rb'-----BEGIN (?:[A-Z ]+ )?PRIVATE KEY-----|(?:AKIA|ASIA)[A-Z0-9]{16}|gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,}|sk-[A-Za-z0-9_-]{32,}|(?i:(?:api[_-]?key|access[_-]?token|password|client[_-]?secret)\s*[=:]\s*["\x27]?)[A-Za-z0-9_+/=-]{16,}'
)


VENDORED_COLOR_PROFILES = {
    'rust/third_party/skia-rs/crates/skia-rs-core/tests/fixtures/display_p3.icc': (
        'cb51de38e482ee974c0c76b9689e16aad04bad16e226fed2f30c842d15ff3a3d'
    ),
    'rust/third_party/skia-rs/crates/skia-rs-core/tests/fixtures/srgb.icc': (
        'eddaf344b5edea13269e0d20055f335610e5e0b6e33e6e536f2701bc18c5f7d5'
    ),
    'rust/third_party/skia-rs/crates/skia-rs-pdf/assets/srgb-v2.icc': (
        'eddaf344b5edea13269e0d20055f335610e5e0b6e33e6e536f2701bc18c5f7d5'
    ),
}


def unsafe(path, data, mode='100644'):
    p = PurePosixPath(path)
    if mode not in ('100644', '100755'):
        return 'symlink/submodule or non-regular entry'
    dirs = [part.lower() for part in p.parts]
    if p.parts[0] in ('java', 'optional-java'):
        # Android API packages such as android.credentials and android.telephony.data are source.
        dirs = [part for part in dirs if part not in ('credentials', 'data')]
    if (
        path not in PUBLIC_DOCS and any(part in FORBIDDEN_DIRS for part in dirs)
    ) or p.name.startswith('.env'):
        return 'private/local-only path'
    if p.suffix.lower() in FORBIDDEN_SUFFIXES or '.so.' in p.name:
        return 'binary, credential, or generated artifact extension'
    expected_icc = VENDORED_COLOR_PROFILES.get(path)
    is_pinned_icc = (
        expected_icc is not None
        and len(data) <= 4096
        and hashlib.sha256(data).hexdigest() == expected_icc
    )
    if (
        len(data) > 1024 * 1024
        or (b'\0' in data and not is_pinned_icc)
        or data.startswith((b'\x7fELF', b'PK\x03\x04'))
    ):
        return 'binary or oversized file'
    if SECRET.search(data):
        return 'possible credential (contents withheld)'
    return None


def main():
    index = subprocess.check_output(['git', 'ls-files', '--stage', '-z'])
    errors = []
    for item in index.split(b'\0'):
        if not item:
            continue
        meta, raw_path = item.split(b'\t', 1)
        mode, oid, stage = meta.decode().split()
        path = raw_path.decode('utf-8', 'surrogateescape')
        if stage != '0':
            errors.append((path, 'unresolved conflict'))
            continue
        if (
            mode != '160000'
            and int(subprocess.check_output(['git', 'cat-file', '-s', oid])) > 1024 * 1024
        ):
            errors.append((path, 'oversized file'))
            continue
        data = (
            subprocess.check_output(['git', 'cat-file', 'blob', oid]) if mode != '160000' else b''
        )
        reason = unsafe(path, data, mode)
        if reason:
            errors.append((path, reason))
    # Case-insensitive filesystems (default APFS) merge paths that differ only
    # in case, so one silently overwrites the other in a checkout.
    seen = {}
    for item in index.split(b'\0'):
        if item:
            path = item.split(b'\t', 1)[1].decode('utf-8', 'surrogateescape')
            other = seen.setdefault(path.casefold(), path)
            if other != path:
                errors.append((path, f'differs from {other} only by case'))
    for path, reason in errors:
        print(f'Blocked: {path}: {reason}')
    raise SystemExit(bool(errors))


if __name__ == '__main__':
    main()
