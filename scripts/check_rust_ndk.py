#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Compare the Rust reference with the native catalog and check the Rust-only boundary."""

import argparse
from collections import Counter
import csv
import json
from pathlib import Path
import re
import subprocess

from audit_ndk_apis import NDK_CATALOG, ROOT

CRATES = ROOT / 'rust/crates/ndk'
API_NAME = re.compile(r'\b((?:A[A-Z]|Android|__android_|vk[A-Z]|xa[A-Z]|sl[A-Z])\w*)\s*\(')
# These are guardrails for common accidental bindings, not a proof about all
# possible dependencies. Rust also enforces forbid(unsafe_code) per library.
BINDINGS = re.compile(
    r'\b(?:unsafe|extern|ffi|no_mangle|export_name|link_name|global_asm|libloading|libc)\b'
    r'|\bos::(?:raw|fd|\w+::io)\b|\bCommand::new\b'
)
NATIVE_PACKAGES = re.compile(
    r'(?:.+[-_]sys(?:[-_].*)?|cc|cmake|bindgen|cxx|cxx-build|libc|libloading|jni|nix|'
    r'rustix|windows|winapi|objc2?|pkg-config|wasm-bindgen|js-sys|web-sys)'
)


def headers():
    symbols = set()
    for path in (ROOT / 'include/shiraz').rglob('*.h'):
        code = re.sub(r'//.*|/\*[\s\S]*?\*/', '', path.read_text())
        symbols.update(API_NAME.findall(code))
    return symbols


def graphics():
    shim = (ROOT / 'native/egl_shim.cpp').read_text()
    names = set(
        re.findall(
            r'(?:^extern "C" [^\n]*? |^FORWARD\(|std::strcmp\(name, ")(egl[A-Z]\w+|glBindFramebuffer)\b',
            shim,
            re.MULTILINE,
        )
    )
    for version in (1, 2):
        source = (ROOT / f'native/gles{version}_jni.cpp').read_text()
        names.update(re.findall(r'\bgl[A-Z]\w+', source))
    return names


def check_inventory(csv_path=None):
    native = headers()
    catalog = {name for lib in NDK_CATALOG.values() for names in lib.values() for name in names}
    adapters = graphics() - native - catalog
    expected = native | catalog | adapters
    source = (CRATES / 'shiraz-ndk/src/catalog.rs').read_text()
    table = []
    section = ''
    for line in source.splitlines():
        if line.startswith('//! ## '):
            section = line.removeprefix('//! ## ')
        if not line.startswith('//! | `'):
            continue
        fields = [cell.strip() for cell in line.split('|')[1:-1]]
        if len(fields) != 4 or not section:
            raise SystemExit(f'Invalid API reference row: {line}')
        label, link, boundary, notes = fields
        name = label.strip('`')
        api = re.match(r'^\[`([^`]+)`\]', link)
        if not api or boundary not in {
            'CPU',
            'Rust',
            'Local',
            'Ownership',
            'Limited',
            'Provider',
            'Identifier',
            'No JNI',
        }:
            raise SystemExit(f'Invalid API mapping for {name}')
        inventory = 'Headers' if name in native else 'Additional catalog'
        if name in adapters:
            inventory = 'Graphics adapters'
        table.append((name, inventory, section, api[1], boundary, notes))
    rows = Counter(row[0] for row in table)
    if dupes := sorted(k for k, count in rows.items() if count > 1):
        raise SystemExit(f'Duplicate Rust NDK entries: {dupes}')
    if rows.keys() != expected:
        raise SystemExit(
            f'Missing Rust NDK entries: {sorted(expected - rows.keys())}\n'
            f'Obsolete entries: {sorted(rows.keys() - expected)}'
        )
    print(
        f'{len(rows)} mapped names ({len(native)} headers, '
        f'{len(catalog - native)} additional, {len(adapters)} graphics)'
    )
    if csv_path:
        with csv_path.open('w', encoding='utf-8', newline='') as output:
            writer = csv.writer(output)
            writer.writerow(('API', 'Inventory', 'Group', 'Rust API', 'Boundary', 'Notes'))
            writer.writerows(sorted(table))
    return expected


def cargo(command, args, extra):
    return subprocess.check_output(
        [args.cargo, command, '--manifest-path', args.manifest, '--locked', *extra],
        cwd=ROOT,
        text=True,
    )


def check_boundary(args):
    crates = {p.parent.name for p in CRATES.glob('*/Cargo.toml')}
    for name in sorted(crates):
        directory = CRATES / name
        if '#![forbid(unsafe_code)]' not in (directory / 'src/lib.rs').read_text():
            raise SystemExit(f'Unsafe code must be forbidden in {name}')
        if (directory / 'build.rs').exists():
            raise SystemExit(f'Review the new build script in {name} for native dependencies')
        for path in directory.rglob('*.rs'):
            for line, text in enumerate(path.read_text().splitlines(), 1):
                if BINDINGS.search(text.split('//', 1)[0]):
                    raise SystemExit(f'Possible native binding at {path.relative_to(ROOT)}:{line}')
    tree = cargo(
        'tree',
        args,
        ['-p', 'shiraz-ndk', '--target', 'all', '--edges', 'normal,build,dev', '--prefix', 'none'],
    )
    deps = {line.split()[0] for line in tree.splitlines() if line}
    if missing := sorted(crates - deps):
        raise SystemExit(f'Crates absent from shiraz-ndk dependency tree: {missing}')
    if bindings := sorted(dep for dep in deps if NATIVE_PACKAGES.fullmatch(dep)):
        raise SystemExit(f'Review native dependencies in the NDK crates: {bindings}')
    print(f'{len(crates)} Rust-only crates checked, {len(deps - crates)} dependency names scanned')


def check_docs(args, expected):
    # Rustdoc validates intra-doc references, but a URI-like target or an
    # invalid field fragment can pass that check. Verify the actual HTML too.
    metadata = json.loads(cargo('metadata', args, ['--format-version', '1', '--no-deps']))
    doc = Path(metadata['target_directory']) / 'doc'
    catalog = doc / 'shiraz_ndk/catalog/index.html'
    links = re.findall(r'<tr><td><code>(\w+)</code></td><td><a href="([^"]+)"', catalog.read_text())
    if {key for key, _ in links} != expected:
        raise SystemExit('Rendered Android API table is incomplete')
    pages = {}
    for key, href in links:
        if href.startswith('https://doc.rust-lang.org/'):
            continue
        path, _, fragment = href.partition('#')
        target = catalog.parent / path
        for _ in range(3):
            if not target.is_file() or not target.resolve().is_relative_to(doc.resolve()):
                raise SystemExit(f'Invalid API link for {key}: {href}')
            if target not in pages:
                pages[target] = target.read_text()
            page = pages[target]
            redirect = re.search(r'<meta http-equiv="refresh" content="0;URL=([^"]+)"', page)
            if not redirect:
                break
            target = target.parent / redirect.group(1)
        if fragment and f'id="{fragment}"' not in page:
            raise SystemExit(f'Missing Rust API target for {key}: {href}')
    print(f'{len(links)} rendered entries checked')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cargo', default='cargo')
    parser.add_argument('--manifest', default='rust/Cargo.toml')
    parser.add_argument('--docs', action='store_true', help='also validate built rustdoc pages')
    parser.add_argument('--csv', type=Path, help='export the checked reference table to a CSV file')
    args = parser.parse_args()
    expected = check_inventory(args.csv)
    check_boundary(args)
    if args.docs:
        check_docs(args, expected)


if __name__ == '__main__':
    main()
