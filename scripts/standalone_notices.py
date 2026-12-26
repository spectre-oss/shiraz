# SPDX-License-Identifier: GPL-3.0-only
"""Collect Rust license texts for a Linux standalone release, entirely offline."""

import hashlib
import os
import platform
from pathlib import Path, PurePosixPath
import subprocess
import tarfile
import tomllib

LICENSE_NAMES = ('LICENSE', 'LICENCE', 'COPYING', 'COPYRIGHT', 'UNLICENSE', 'NOTICE')
REGISTRY = 'registry+https://github.com/rust-lang/crates.io-index'


def license_texts(archive, package, checksum):
    """Use only the texts in the exact source archive pinned by Cargo.lock."""
    with archive.open('rb') as source:
        if hashlib.file_digest(source, 'sha256').hexdigest() != checksum:
            raise RuntimeError(f'Unexpected source archive checksum for {package}')
        source.seek(0)
        texts = {}
        with tarfile.open(fileobj=source, mode='r:gz') as tar:
            for entry in tar:
                path = PurePosixPath(entry.name)
                if not entry.isfile() or not path.is_relative_to(package) or '..' in path.parts:
                    continue
                if not (
                    path.name.upper().startswith(LICENSE_NAMES)
                    or path.parent.name.upper() == 'LICENSES'
                ):
                    continue
                if not 0 < entry.size <= 1024**2:
                    raise RuntimeError(f'Invalid notice size in {package}')
                texts[str(path.relative_to(package))] = (
                    tar.extractfile(entry).read().decode('utf-8')
                )
    if not texts:
        raise RuntimeError(f'No license texts found in {package}')
    return texts


def rust_notices(manifest, programs, dest, *, target=None):
    """Only include registry dependencies of the binaries in this target."""
    cmd = [
        os.environ.get('CARGO', 'cargo'),
        'tree',
        '--locked',
        '--offline',
        '--manifest-path',
        str(manifest),
        '--target',
        target or f'{platform.machine()}-unknown-linux-musl',
        '--edges',
        'normal',
        '--prefix',
        'none',
        '--format',
        '{p}',
    ]
    for program in programs:
        cmd.extend(['-p', program])
    graph = subprocess.check_output(cmd, text=True)
    used = {tuple(line.split()[:2]) for line in graph.splitlines()}
    lock = tomllib.loads(manifest.with_name('Cargo.lock').read_text())
    cache = Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo')) / 'registry/cache'
    records = []
    for item in lock['package']:
        name, version = item['name'], item['version']
        if (name, 'v' + version) not in used or 'source' not in item:
            continue
        package = f'{name}-{version}'
        if item['source'] != REGISTRY:
            raise RuntimeError(f'Unsupported source for {package}')
        archive = next(cache.glob(f'index.crates.io-*/{package}.crate'), None)
        if archive is None:
            raise RuntimeError(f'Missing cached {package}.crate for release notices')
        texts = license_texts(archive, package, item['checksum'])
        records.append(f'{package}\nhttps://crates.io/crates/{name}/{version}\n')
        for path, body in sorted(texts.items()):
            records.append(f'--- {package}/{path} ---\n{body}\n')
    if not records:
        raise RuntimeError('No Rust dependencies found for the standalone release')
    dest.write_text('\n'.join(records), encoding='utf-8')
