# SPDX-License-Identifier: GPL-3.0-only
"""Bootstrap pinned in-tree libvpx (VP8 encoder/decoder) into .local/ on macOS arm64."""

from __future__ import annotations

import argparse
import fcntl
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from pathlib import Path, PurePosixPath

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bootstrap_darwin  # noqa: E402
from script_common import ROOT, run, sha256_file  # noqa: E402

VPX_VERSION = '1.15.0'
VPX_URL = f'https://github.com/webmproject/libvpx/archive/refs/tags/v{VPX_VERSION}.tar.gz'
VPX_SHA256 = 'e935eded7d81631a538bfae703fd1e293aad1c7fd3407ba00440c95105d2011e'
VPX_TARGET = 'arm64-darwin20-gcc'

ARCHIVE_TOPDIR = f'libvpx-{VPX_VERSION}'
MAX_ARCHIVE_MEMBERS = 10000
MAX_MEMBER_BYTES = 32 << 20
MAX_TOTAL_BYTES = 256 << 20

PREFIX = ROOT / '.local'
DEPS_DIR = ROOT / '.deps' / 'libvpx'
LOCK_PATH = ROOT / '.deps' / 'libvpx.lock'
ARCHIVE_PATH = DEPS_DIR / f'libvpx-{VPX_VERSION}.tar.gz'
SRC_DIR = DEPS_DIR / ARCHIVE_TOPDIR
BUILD_DIR = DEPS_DIR / 'build'
STAMP_PATH = DEPS_DIR / 'provenance.json'
LICENSE_DIR = PREFIX / 'share' / 'licenses' / 'libvpx'

INSTALLED_LIB = PREFIX / 'lib' / 'libvpx.a'
REQUIRED_HEADERS = (
    'include/vpx/vpx_codec.h',
    'include/vpx/vpx_decoder.h',
    'include/vpx/vpx_encoder.h',
    'include/vpx/vpx_image.h',
    'include/vpx/vp8dx.h',
    'include/vpx/vp8cx.h',
)

CONFIGURE_FLAGS = [
    f'--target={VPX_TARGET}',
    '--enable-vp8-decoder',
    '--enable-vp8-encoder',
    '--disable-vp9',
    '--disable-examples',
    '--disable-tools',
    '--disable-docs',
    '--disable-unit-tests',
    '--enable-pic',
    '--disable-shared',
    '--enable-static',
]


def _check_archive_members(members: list[tarfile.TarInfo], expected_topdir: str) -> None:
    """Validate every tar member before extraction."""
    if len(members) > MAX_ARCHIVE_MEMBERS:
        raise ValueError(f'Archive exceeds member limit ({len(members)} > {MAX_ARCHIVE_MEMBERS})')
    total_bytes = 0
    saw_configure = False
    for member in members:
        if member.type not in (tarfile.REGTYPE, tarfile.DIRTYPE):
            raise ValueError(f'Unsupported tar entry type {member.type!r} for {member.name!r}')
        rel = PurePosixPath(member.name)
        if not member.name or rel.is_absolute() or '..' in rel.parts or ':' in rel.parts[0]:
            raise ValueError(f'Unsafe tar entry path: {member.name!r}')
        if rel.parts[0] != expected_topdir:
            raise ValueError(
                f'Unexpected top-level entry {member.name!r} (expected {expected_topdir}/)'
            )
        if member.size < 0 or member.size > MAX_MEMBER_BYTES:
            raise ValueError(f'Unsafe member size {member.size} for {member.name!r}')
        total_bytes += member.size
        if total_bytes > MAX_TOTAL_BYTES:
            raise ValueError(f'Archive uncompressed size exceeds limit ({total_bytes} bytes)')
        if member.name == f'{expected_topdir}/configure' and member.isfile():
            saw_configure = True
    if not saw_configure:
        raise ValueError(f'Archive missing {expected_topdir}/configure')


def download_archive(
    archive_path: Path = ARCHIVE_PATH,
    *,
    url: str = VPX_URL,
    expected_sha256: str = VPX_SHA256,
) -> Path:
    """Ensure the pinned libvpx tarball exists locally and matches its SHA-256."""
    archive_path.parent.mkdir(parents=True, exist_ok=True)
    if archive_path.exists():
        if archive_path.is_symlink() or not archive_path.is_file():
            raise ValueError(f'Unsafe cached archive path: {archive_path}')
        actual = sha256_file(archive_path)
        if actual != expected_sha256:
            raise ValueError(
                f'Modified cached libvpx archive {archive_path}: '
                f'expected {expected_sha256}, got {actual}'
            )
        return archive_path

    fd, tmp_name = tempfile.mkstemp(
        prefix='.libvpx-', suffix='.tar.gz.tmp', dir=archive_path.parent
    )
    tmp_path = Path(tmp_name)
    try:
        os.close(fd)
        with urllib.request.urlopen(url, timeout=60) as resp, tmp_path.open('wb') as dst:
            shutil.copyfileobj(resp, dst)
        actual = sha256_file(tmp_path)
        if actual != expected_sha256:
            raise ValueError(
                f'Downloaded libvpx SHA-256 mismatch: expected {expected_sha256}, got {actual}'
            )
        tmp_path.replace(archive_path)
    finally:
        tmp_path.unlink(missing_ok=True)
    return archive_path


def extract_archive(
    archive_path: Path,
    dest_root: Path,
    *,
    expected_topdir: str = ARCHIVE_TOPDIR,
) -> Path:
    """Safely extract verified tarball contents under dest_root/<expected_topdir>."""
    if archive_path.is_symlink() or not archive_path.is_file():
        raise ValueError(f'Missing or unsafe archive: {archive_path}')
    with tarfile.open(archive_path, 'r:gz') as tar:
        members = tar.getmembers()
        _check_archive_members(members, expected_topdir)
        dest_root.mkdir(parents=True, exist_ok=True)
        staging = Path(tempfile.mkdtemp(prefix='.extract-', dir=dest_root))
        try:
            tar.extractall(staging, filter='data')
            target = dest_root / expected_topdir
            if target.exists():
                shutil.rmtree(target)
            (staging / expected_topdir).replace(target)
        finally:
            shutil.rmtree(staging, ignore_errors=True)
    return dest_root / expected_topdir


def _expected_installed_files(prefix: Path) -> list[Path]:
    files = [prefix / 'lib' / 'libvpx.a']
    files.extend(prefix / rel for rel in REQUIRED_HEADERS)
    files.append(prefix / 'share' / 'licenses' / 'libvpx' / 'LICENSE')
    files.append(prefix / 'share' / 'licenses' / 'libvpx' / 'PATENTS')
    return files


def check_installed(
    *,
    prefix: Path = PREFIX,
    stamp_path: Path = STAMP_PATH,
    expected_archive_sha256: str = VPX_SHA256,
) -> dict[str, object] | None:
    """Return provenance dict if installed libvpx matches all checksums, else None."""
    if not stamp_path.is_file():
        return None
    try:
        recorded = json.loads(stamp_path.read_text(encoding='utf-8'))
    except (OSError, ValueError):
        return None
    if recorded.get('component') != 'libvpx':
        return None
    if recorded.get('version') != VPX_VERSION:
        return None
    if recorded.get('archive_sha256') != expected_archive_sha256:
        return None
    if recorded.get('target') != VPX_TARGET:
        return None
    if recorded.get('configure_flags') != CONFIGURE_FLAGS:
        return None
    recorded_hashes = recorded.get('installed_sha256')
    if not isinstance(recorded_hashes, dict):
        return None
    for path in _expected_installed_files(prefix):
        if not path.is_file() or path.is_symlink():
            return None
        rel = str(path.relative_to(prefix))
        if recorded_hashes.get(rel) != sha256_file(path):
            return None
    return recorded


def _verify_macho_arm64(lib_path: Path) -> None:
    archs = subprocess.check_output(['lipo', '-archs', str(lib_path)], text=True).split()
    if 'arm64' not in archs:
        raise RuntimeError(f'{lib_path} missing arm64 slice (found: {archs})')


def build_and_install(
    *,
    prefix: Path = PREFIX,
    deps_dir: Path = DEPS_DIR,
    archive_path: Path = ARCHIVE_PATH,
) -> dict[str, object]:
    """Configure, build, install, and record provenance for pinned libvpx."""
    src_dir = extract_archive(archive_path, deps_dir)
    build_dir = deps_dir / 'build'
    if build_dir.exists():
        shutil.rmtree(build_dir)
    build_dir.mkdir(parents=True, exist_ok=True)

    env = bootstrap_darwin.dependency_env()
    # libvpx configure expects LD matching clang when linking unit-free static builds
    # and respects ASFLAGS/CFLAGS; keep deployment target aligned with Shiraz (15.0).
    env['ASFLAGS'] = env.get(
        'ASFLAGS', f'-arch arm64 -mmacosx-version-min={bootstrap_darwin.MACOS_MIN}'
    )

    configure_cmd = [
        str(src_dir / 'configure'),
        f'--prefix={prefix}',
        *CONFIGURE_FLAGS,
    ]
    run(configure_cmd, cwd=build_dir, env=env)
    ncpu = max(1, os.cpu_count() or 1)
    run(['make', f'-j{ncpu}'], cwd=build_dir, env=env)
    run(['make', 'install'], cwd=build_dir, env=env)

    installed_lib = prefix / 'lib' / 'libvpx.a'
    _verify_macho_arm64(installed_lib)

    license_dir = prefix / 'share' / 'licenses' / 'libvpx'
    license_dir.mkdir(parents=True, exist_ok=True)
    for doc_name in ('LICENSE', 'PATENTS'):
        doc_src = src_dir / doc_name
        if not doc_src.is_file():
            raise RuntimeError(f'libvpx source missing {doc_name}')
        shutil.copyfile(doc_src, license_dir / doc_name)

    installed_hashes = {
        str(path.relative_to(prefix)): sha256_file(path)
        for path in _expected_installed_files(prefix)
    }
    provenance: dict[str, object] = {
        'component': 'libvpx',
        'version': VPX_VERSION,
        'license': 'BSD-3-Clause (LICENSE) + Google IP grant (PATENTS)',
        'url': VPX_URL,
        'archive_sha256': VPX_SHA256,
        'target': VPX_TARGET,
        'configure_flags': CONFIGURE_FLAGS,
        'installed_sha256': installed_hashes,
    }
    encoded = json.dumps(provenance, indent=2, sort_keys=True) + '\n'
    (license_dir / 'PROVENANCE').write_text(encoded, encoding='utf-8')
    stamp_path = deps_dir / 'provenance.json'
    stamp_path.write_text(encoded, encoding='utf-8')
    return provenance


def ensure_vpx() -> dict[str, object]:
    """Verify or build pinned in-tree libvpx under a filesystem lock."""
    if sys.platform != 'darwin' or platform.machine() != 'arm64':
        raise RuntimeError(
            f'macOS arm64 only (found platform={sys.platform!r}, arch={platform.machine()!r})'
        )
    LOCK_PATH.parent.mkdir(parents=True, exist_ok=True)
    with LOCK_PATH.open('a+', encoding='utf-8') as lock_file:
        fcntl.flock(lock_file.fileno(), fcntl.LOCK_EX)
        try:
            existing = check_installed()
            if existing is not None:
                return existing
            archive = download_archive()
            return build_and_install(archive_path=archive)
        finally:
            fcntl.flock(lock_file.fileno(), fcntl.LOCK_UN)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description='Bootstrap pinned in-tree libvpx on macOS arm64.')
    parser.add_argument(
        '--check',
        action='store_true',
        help='Verify existing in-tree libvpx install without downloading or building.',
    )
    args = parser.parse_args(argv)
    if args.check:
        recorded = check_installed()
        if recorded is None:
            raise RuntimeError(
                'In-tree libvpx is not installed or checksum mismatch; '
                'run `uv run --no-project python scripts/bootstrap_macos_vpx.py`.'
            )
        _verify_macho_arm64(INSTALLED_LIB)
        lib_sha = recorded['installed_sha256']['lib/libvpx.a']
        print(f'macOS libvpx {VPX_VERSION} verified (libvpx.a sha256={lib_sha})')
        return 0

    provenance = ensure_vpx()
    lib_sha = provenance['installed_sha256']['lib/libvpx.a']
    print(f'macOS libvpx {VPX_VERSION} ready: .local/lib/libvpx.a (sha256={lib_sha})')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
