#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Build and verify signed Shiraz.app browser base ZIPs for macOS ARM64."""

import argparse
import hashlib
import os
from pathlib import Path, PurePosixPath
import plistlib
import stat
import struct
import sys
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo, is_zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import build_macos_app as bundle_builder  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
MACHO_MAGIC_64 = 0xFEEDFACF
CPU_TYPE_ARM64 = 0x0100000C
MAX_ENTRIES = 4096
MAX_ENTRY_BYTES = 512 * 1024 * 1024
MAX_TOTAL_BYTES = 1024 * 1024 * 1024
SYMLINK_MODE = 0o120000
DETERMINISTIC_ZIP_TIME = (1980, 1, 1, 0, 0, 0)


class MacBrowserBaseError(RuntimeError):
    """Explicit failure while creating or validating a macOS browser base ZIP."""


def _validate_archive_entry(raw_name):
    normalized = raw_name.replace('\\', '/')
    if normalized.startswith('/'):
        raise MacBrowserBaseError(f'Unsafe absolute path in macOS base ZIP: {raw_name!r}')
    posix = PurePosixPath(normalized.rstrip('/'))
    parts = posix.parts
    if not parts or any(part in ('', '.', '..') for part in parts):
        raise MacBrowserBaseError(f'Unsafe relative path in macOS base ZIP: {raw_name!r}')
    if parts[0] != 'Shiraz.app':
        raise MacBrowserBaseError(
            f'macOS base ZIP entries must live under Shiraz.app/: {raw_name!r}'
        )
    return '/'.join(parts)


def verify_macos_browser_base(zip_path: Path) -> None:
    """Validate structure, permissions, signature files, and ARM64 Mach-O header."""
    zip_path = Path(zip_path)
    if not zip_path.is_file() or not is_zipfile(zip_path):
        raise MacBrowserBaseError(f'Not a valid macOS base ZIP archive: {zip_path}')

    total_bytes = 0
    seen_files = set()
    with ZipFile(zip_path, 'r') as archive:
        infos = archive.infolist()
        if not infos or len(infos) > MAX_ENTRIES:
            raise MacBrowserBaseError(
                f'macOS base ZIP entry count out of bounds ({len(infos)}): {zip_path}'
            )
        for info in infos:
            mode = (info.external_attr >> 16) & 0o170000
            if mode == SYMLINK_MODE:
                raise MacBrowserBaseError(
                    f'Symlinks are forbidden in macOS base ZIP: {info.filename!r}'
                )
            clean = _validate_archive_entry(info.filename)
            if info.file_size > MAX_ENTRY_BYTES:
                raise MacBrowserBaseError(
                    f'Entry exceeds 512 MiB limit ({info.filename}): {info.file_size}'
                )
            total_bytes += info.file_size
            if total_bytes > MAX_TOTAL_BYTES:
                raise MacBrowserBaseError(f'macOS base ZIP exceeds 1024 MiB limit: {total_bytes}')
            if not info.is_dir():
                if clean in seen_files:
                    raise MacBrowserBaseError(f'Duplicate entry in macOS base ZIP: {clean}')
                seen_files.add(clean)

        plist_entry = 'Shiraz.app/Contents/Info.plist'
        sig_entry = 'Shiraz.app/Contents/_CodeSignature/CodeResources'
        if plist_entry not in seen_files:
            raise MacBrowserBaseError(f'Missing {plist_entry} in {zip_path}')
        if sig_entry not in seen_files:
            raise MacBrowserBaseError(f'Missing {sig_entry} in signed {zip_path}')

        try:
            plist = plistlib.loads(archive.read(plist_entry))
        except Exception as exc:
            raise MacBrowserBaseError(f'Invalid Info.plist in {zip_path}: {exc}') from exc
        executable_name = plist.get('CFBundleExecutable')
        if executable_name != 'Shiraz':
            raise MacBrowserBaseError(
                f'Expected CFBundleExecutable == "Shiraz", got {executable_name!r}'
            )

        exec_entry = f'Shiraz.app/Contents/MacOS/{executable_name}'
        if exec_entry not in seen_files:
            raise MacBrowserBaseError(f'Missing {exec_entry} in {zip_path}')
        with archive.open(exec_entry, 'r') as stream:
            head = stream.read(8)
        if len(head) < 8:
            raise MacBrowserBaseError(f'Truncated main Mach-O executable {exec_entry}')
        magic, cputype = struct.unpack_from('<II', head, 0)
        if magic != MACHO_MAGIC_64 or cputype != CPU_TYPE_ARM64:
            raise MacBrowserBaseError(
                f'Main executable must be little-endian 64-bit ARM64 Mach-O (got 0x{magic:08x}, 0x{cputype:08x})'
            )


def pack_macos_app_zip(app_dir: Path, output_zip: Path) -> tuple[str, int]:
    """Archive a signed Shiraz.app cleanly without symlinks and write its .sha256 sidecar."""
    app_dir = Path(app_dir)
    if not app_dir.is_dir():
        raise MacBrowserBaseError(f'App bundle directory not found: {app_dir}')
    if not (app_dir / 'Contents' / 'Info.plist').is_file():
        raise MacBrowserBaseError(f'Missing Contents/Info.plist inside {app_dir}')

    output_zip = Path(output_zip).resolve()
    output_zip.parent.mkdir(parents=True, exist_ok=True)
    tmp_zip = output_zip.with_name(f'.{output_zip.name}.{os.getpid()}.tmp')
    sha_path = Path(f'{output_zip}.sha256')
    tmp_sha = sha_path.with_name(f'.{sha_path.name}.{os.getpid()}.tmp')

    try:
        entries = sorted(app_dir.rglob('*'), key=lambda item: item.relative_to(app_dir).as_posix())
        with ZipFile(tmp_zip, 'w', ZIP_DEFLATED, compresslevel=6) as archive:
            root_info = ZipInfo('Shiraz.app/', date_time=DETERMINISTIC_ZIP_TIME)
            root_info.external_attr = ((stat.S_IFDIR | 0o755) << 16) | 0x10
            archive.writestr(root_info, b'')

            for entry in entries:
                if entry.is_symlink():
                    raise MacBrowserBaseError(f'Refusing to pack symlink into macOS base: {entry}')
                rel = entry.relative_to(app_dir).as_posix()
                arcname = f'Shiraz.app/{rel}'
                if entry.is_dir():
                    dir_info = ZipInfo(f'{arcname}/', date_time=DETERMINISTIC_ZIP_TIME)
                    dir_info.external_attr = ((stat.S_IFDIR | 0o755) << 16) | 0x10
                    archive.writestr(dir_info, b'')
                elif entry.is_file():
                    file_mode = stat.S_IMODE(entry.stat().st_mode)
                    file_info = ZipInfo(arcname, date_time=DETERMINISTIC_ZIP_TIME)
                    file_info.compress_type = ZIP_DEFLATED
                    file_info.external_attr = (stat.S_IFREG | file_mode) << 16
                    archive.writestr(file_info, entry.read_bytes())

        verify_macos_browser_base(tmp_zip)
        digest = hashlib.sha256(tmp_zip.read_bytes()).hexdigest()
        size = tmp_zip.stat().st_size
        tmp_sha.write_text(f'{digest}  {output_zip.name}\n', encoding='utf-8')
        os.replace(tmp_zip, output_zip)
        os.replace(tmp_sha, sha_path)
        return digest, size
    finally:
        tmp_zip.unlink(missing_ok=True)
        tmp_sha.unlink(missing_ok=True)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=Path, help='Output macOS base ZIP path')
    parser.add_argument(
        '--app-dir',
        type=Path,
        default=None,
        help='Existing signed Shiraz.app to archive instead of building one',
    )
    parser.add_argument('--executable', type=Path, default=None, help='Main Mach-O binary')
    parser.add_argument(
        '--bundle-id',
        default='org.shiraz.app',
        help='CFBundleIdentifier when building Shiraz.app',
    )
    parser.add_argument('--version', default=None, help='Bundle version (default: VERSION file)')
    parser.add_argument('--lib', dest='libraries', action='append', default=[], type=Path)
    parser.add_argument('--search-dir', dest='search_dirs', action='append', default=[], type=Path)
    parser.add_argument('--resource', dest='resources', action='append', default=[], type=Path)
    parser.add_argument('--icon', type=Path, default=None)
    parser.add_argument('--sign-identity', default='-')
    parser.add_argument('--sandbox', action='store_true')
    parser.add_argument('--verify-only', action='store_true', help='Verify --output and exit')
    args = parser.parse_args(argv)

    try:
        if args.verify_only:
            verify_macos_browser_base(args.output)
            print(f'MACOS_BROWSER_BASE_VERIFIED {args.output}')
            return 0
        if args.app_dir is not None:
            digest, size = pack_macos_app_zip(args.app_dir, args.output)
        else:
            if args.executable is None:
                raise MacBrowserBaseError('Provide --app-dir or --executable')
            with tempfile.TemporaryDirectory(prefix='shiraz-macos-base-') as tmp:
                app_dir = bundle_builder.build_macos_app(
                    executable=args.executable,
                    output=Path(tmp) / 'Shiraz.app',
                    name='Shiraz',
                    bundle_id=args.bundle_id,
                    version=args.version,
                    libraries=args.libraries,
                    search_dirs=args.search_dirs,
                    resources=args.resources,
                    icon=args.icon,
                    sign_identity=args.sign_identity,
                    app_sandbox=args.sandbox,
                )
                digest, size = pack_macos_app_zip(app_dir, args.output)
    except (MacBrowserBaseError, bundle_builder.BundleError) as exc:
        print(f'error: {exc}', file=sys.stderr)
        return 1

    print(f'MACOS_BROWSER_BASE_READY {args.output} ({size} bytes, sha256={digest})')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
