#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Audit macOS runtime binaries and pinned in-tree dependencies.

Verifies that built Mach-O shared libraries and executables under ``build/macos/``
carry only Apple SDK / ``@rpath`` / ``@loader_path`` / ``@executable_path``
install names and library dependencies (zero Homebrew or ``/usr/local`` links),
that ``lib*.so`` install names match ``@rpath/<basename>``, and that pinned
in-tree SDL2, ANGLE, Skia, MoltenVK, and libvpx build artifacts are present.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

ALLOWED_DEP_PREFIXES = (
    '/usr/lib/',
    '/System/Library/Frameworks/',
    '@rpath/',
    '@loader_path/',
    '@executable_path/',
)

FORBIDDEN_HOMEBREW_PREFIXES = ('/opt/homebrew/', '/usr/local/')

REQUIRED_IN_TREE_STAMPS = (
    '.local/bin/sdl2-config',
    '.local/lib/angle/libEGL.dylib',
    '.local/lib/angle/libGLESv2.dylib',
    '.deps/skia/out/shiraz-darwin/libskia.a',
    '.local/share/licenses/moltenvk/PROVENANCE',
    '.deps/libvpx/provenance.json',
    '.local/lib/libvpx.a',
)


def parse_otool_deps(output: str) -> list[str]:
    """Extract linked dependency paths from `otool -L` output (skipping header line)."""
    deps: list[str] = []
    lines = output.splitlines()
    if len(lines) <= 1:
        return deps
    for line in lines[1:]:
        stripped = line.strip()
        if not stripped:
            continue
        dep = stripped.split(' (', 1)[0].strip()
        if dep:
            deps.append(dep)
    return deps


def parse_otool_id(output: str) -> str:
    """Extract the install name from `otool -D` output."""
    lines = [line.strip() for line in output.splitlines() if line.strip()]
    if len(lines) < 2:
        return ''
    return lines[1]


def is_allowed_dep(dep: str) -> tuple[bool, bool]:
    """Return (allowed, is_homebrew_or_local) for a Mach-O dependency path."""
    if dep.startswith(FORBIDDEN_HOMEBREW_PREFIXES):
        return False, True
    if dep.startswith(ALLOWED_DEP_PREFIXES):
        return True, False
    return False, False


def _run_otool(flag: str, path: Path) -> str:
    return subprocess.check_output(['otool', flag, str(path)], text=True)


def audit_runtime_deps(root: Path = ROOT, build_dir: Path | None = None) -> tuple[int, int, int]:
    """Audit Mach-O binaries in `build_dir` and pinned dependency stamps in `root`."""
    macos_out = build_dir if build_dir is not None else (root / 'build' / 'macos')
    if not macos_out.is_dir():
        raise RuntimeError(f'Missing macOS build directory: {macos_out}')

    missing_stamps = [rel for rel in REQUIRED_IN_TREE_STAMPS if not (root / rel).is_file()]
    if missing_stamps:
        raise RuntimeError(
            'Missing in-tree dependency stamps/artifacts: ' + ', '.join(missing_stamps)
        )

    libs = sorted(list(macos_out.glob('lib*.so')) + list(macos_out.glob('lib*.dylib')))
    exes = [macos_out / 'shiraz-app', macos_out / 'shiraz-preview']
    missing_exes = [str(exe) for exe in exes if not exe.is_file()]
    if not libs or missing_exes:
        raise RuntimeError(
            f'Missing macOS runtime targets (libs={len(libs)}, missing_exes={missing_exes})'
        )

    errors: list[str] = []
    homebrew_refs = 0
    for binary in [*libs, *exes]:
        deps = parse_otool_deps(_run_otool('-L', binary))
        for dep in deps:
            ok, is_brew = is_allowed_dep(dep)
            if not ok:
                if is_brew:
                    homebrew_refs += 1
                errors.append(f'{binary.name}: disallowed dependency {dep}')
        if binary.name.endswith('.so'):
            expected_id = f'@rpath/{binary.resolve().name}'
            actual_id = parse_otool_id(_run_otool('-D', binary))
            if actual_id != expected_id:
                errors.append(
                    f'{binary.name}: bad install_name {actual_id!r} (expected {expected_id!r})'
                )

    if errors:
        raise RuntimeError('macOS runtime dependency audit failed:\n  ' + '\n  '.join(errors))
    return len(libs), len(exes), homebrew_refs


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        '--build-dir',
        type=Path,
        default=None,
        help='Override build/macos output directory to inspect.',
    )
    args = parser.parse_args(argv)
    if sys.platform != 'darwin':
        raise RuntimeError(f'macOS only (current platform: {sys.platform!r})')
    libs, exes, homebrew_refs = audit_runtime_deps(ROOT, args.build_dir)
    print(
        f'MACOS_RUNTIME_DEPS_AUDIT_PASS libraries={libs} executables={exes} homebrew_refs={homebrew_refs}'
    )
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
