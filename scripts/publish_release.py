#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Validate the exact distribution set and publish it only after GitHub verifies it."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import subprocess

CLI = {'shiraz': 62, 'shiraz-aarch64': 183}
MARKER = '<!-- shiraz-release-pipeline -->'


def products(version):
    if not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+', version):
        raise ValueError('Invalid release version')
    yield from CLI
    for arch in ('x86_64', 'aarch64'):
        yield f'Shiraz-Browser-Base-{version}-{arch}.AppImage'
        yield f'Shiraz-Flatpak-Base-{version}-{arch}.flatpak-base'
    yield f'Shiraz-Browser-Runtime-{version}-aarch64.erofs'
    yield f'Shiraz-Browser-Builder-{version}.zip'
    yield f'shiraz-web_{version}-1_amd64.deb'


def digest(path):
    if not path.is_file() or path.is_symlink() or not path.stat().st_size:
        raise ValueError(f'Missing or invalid release asset {path.name}')
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def check_bundle(path, machine):
    """Check the target and the runtime payload again after artifact transfer."""
    trailer = struct.Struct('<Q32s16s')
    with path.open('rb') as stream:
        header = stream.read(20)
        if header[:6] != b'\x7fELF\x02\x01' or int.from_bytes(header[18:20], 'little') != machine:
            raise ValueError(f'Wrong architecture for {path.name}')
        if path.stat().st_size < 20 + trailer.size:
            raise ValueError(f'Missing embedded runtime in {path.name}')
        end = stream.seek(-trailer.size, os.SEEK_END)
        length, expected, magic = trailer.unpack(stream.read(trailer.size))
        if magic != b'SHIRAZ-LINUX-01!' or not 0 < length <= min(end - 20, 1024**3):
            raise ValueError(f'Missing embedded runtime in {path.name}')
        stream.seek(end - length)
        payload = hashlib.sha256()
        while length:
            chunk = stream.read(min(length, 1024 * 1024))
            if not chunk:
                raise ValueError(f'Truncated runtime in {path.name}')
            payload.update(chunk)
            length -= len(chunk)
        if payload.digest() != expected:
            raise ValueError(f'Corrupt embedded runtime in {path.name}')


def release_assets(directory, version):
    """Never glob a build directory containing test bundles or application payloads."""
    assets = {}
    for name in products(version):
        path = directory / name
        checksum = digest(path)
        if name in CLI:
            check_bundle(path, CLI[name])
        sidecar = directory / (name + '.sha256')
        assets[name] = 'sha256:' + checksum
        assets[sidecar.name] = 'sha256:' + digest(sidecar)
        if sidecar.read_text(encoding='ascii') != f'{checksum}  {name}\n':
            raise ValueError(f'Incorrect checksum or filename in {sidecar.name}')
    return assets


def notes(version, repo, run):
    base = f'https://github.com/{repo}'
    tag = 'v' + version
    download = f'{base}/releases/download/{tag}'
    return f"""## Run an APK on Linux

| Linux CPU | Standalone Rust CLI | SHA-256 |
| --- | --- | --- |
| x86-64 | **[shiraz]({download}/shiraz)** | [shiraz.sha256]({download}/shiraz.sha256) |
| ARM64 | **[shiraz-aarch64]({download}/shiraz-aarch64)** | [shiraz-aarch64.sha256]({download}/shiraz-aarch64.sha256) |

Download both files for your CPU into the same folder. Set `bin=shiraz-aarch64` for ARM64.

```sh
bin=shiraz
sha256sum --check "$bin.sha256" &&
  chmod +x "$bin" &&
  ./"$bin" --version &&
  ./"$bin" run /path/to/app.apk
```

The executable includes ART, the Android framework, native libraries and fonts. Run it as your normal user. The first launch extracts a private cache. The [Linux sandbox]({base}/blob/{tag}/SECURITY.md) needs user and mount namespaces, Landlock and seccomp. Native APK libraries must match the CPU.

[Changes]({base}/commits/{tag}/) · [Build log]({base}/actions/runs/{run}) · [Store](https://shiraz.foo/store/) · [App data and logs](https://shiraz.foo/storage/) · [Licenses]({base}/tree/{tag}/LICENSES)

## Browser and web packages

The remaining downloads include the AppImage and Flatpak bases, WebAssembly builder, ARM64 browser runtime and amd64 Debian web package. App and Linux phone compatibility remain experimental.

{MARKER}"""


def release(tag):
    result = subprocess.run(
        ['gh', 'release', 'view', tag, '--json', 'tagName,body,isDraft,targetCommitish,assets,url'],
        capture_output=True,
        text=True,
    )
    if result.returncode and 'release not found' in result.stderr.lower():
        return None
    if result.returncode:
        raise RuntimeError(result.stderr)
    return json.loads(result.stdout)


def plan(remote, tag, sha, assets):
    if not remote:
        raise RuntimeError('GitHub did not return the expected release')
    if remote['tagName'] != tag or remote['targetCommitish'] != sha:
        raise RuntimeError('Existing release targets a different commit')
    existing = {item['name']: item for item in remote['assets']}
    if existing.keys() - assets.keys():
        raise RuntimeError('Unexpected assets on the release')
    pending = []
    for name, checksum in assets.items():
        item = existing.get(name)
        if not item or item['state'] != 'uploaded' or item.get('digest') != checksum:
            pending.append(name)
    if pending and not remote['isDraft']:
        raise RuntimeError('Published assets differ. Refusing to replace a published release.')
    if remote['isDraft'] and MARKER not in (remote.get('body') or ''):
        raise RuntimeError('Refusing to edit a manually created draft')
    return pending


def check_tag(repo, tag, sha, required=False):
    refs = json.loads(
        subprocess.check_output(
            ['gh', 'api', f'repos/{repo}/git/matching-refs/tags/{tag}'], text=True
        )
    )
    matches = [r['object']['sha'] for r in refs if r['ref'] == 'refs/tags/' + tag]
    if (required or matches) and matches != [sha]:
        raise RuntimeError('Tag does not point to the signed release commit')


def superseded(repo, tag):
    """The Actions token cannot publish a different workflow tree from main.

    Native builds run for a long time. A second push can advance main while
    this workflow holds the concurrency slot. Never retarget the old bytes.
    """
    workflows = json.loads(
        subprocess.check_output(
            ['gh', 'api', f'repos/{repo}/contents/.github/workflows?ref=main'], text=True
        )
    )
    if not isinstance(workflows, list) or not workflows:
        raise RuntimeError('Could not check the current workflow files')
    current = {item['name']: item['sha'] for item in workflows}
    tree = subprocess.check_output(['git', 'ls-tree', '-z', 'HEAD:.github/workflows'], text=True)
    built = {}
    for entry in tree.rstrip('\0').split('\0'):
        metadata, filename = entry.split('\t', 1)
        built[filename] = metadata.split()[2]
    if current == built:
        return False

    message = (
        f'{tag} was superseded by a workflow change on main. '
        'The verified downloads remain in this run’s artifacts. '
        'The newer workflow will publish its own build.'
    )
    print('::notice::' + message)
    if summary := os.environ.get('GITHUB_STEP_SUMMARY'):
        with open(summary, 'a', encoding='utf-8') as stream:
            print(message, file=stream)
    return True


def publish(directory, version, assets):
    repo = os.environ['GITHUB_REPOSITORY']
    run = os.environ['GITHUB_RUN_ID']
    sha = os.environ['RELEASE_SHA']
    if subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip() != sha:
        raise RuntimeError('Publishing checkout differs from build commit')
    tag = f'v{version}'
    if superseded(repo, tag):
        return
    check_tag(repo, tag, sha)
    body = notes(version, repo, run)
    remote = release(tag)
    if remote is None:
        subprocess.run(
            [
                'gh',
                'release',
                'create',
                tag,
                '--target',
                sha,
                '--title',
                f'Shiraz {version}',
                '--draft',
                '--prerelease',
                '--notes-file',
                '-',
            ],
            input=body,
            text=True,
            check=True,
        )
        remote = release(tag)
    pending = plan(remote, tag, sha, assets)
    if pending:
        # Only a pipeline-created, unpublished draft can be repaired on a retry.
        subprocess.run(
            [
                'gh',
                'release',
                'upload',
                tag,
                '--clobber',
                *(str(directory / name) for name in pending),
            ],
            check=True,
        )
        remote = release(tag)
        if plan(remote, tag, sha, assets):
            raise RuntimeError('GitHub digest verification failed. Release remains a draft.')
    if remote['isDraft']:
        if superseded(repo, tag):
            return
        check_tag(repo, tag, sha)
        subprocess.run(
            ['gh', 'release', 'edit', tag, '--draft=false', '--prerelease', '--notes-file', '-'],
            input=body,
            text=True,
            check=True,
        )
        remote = release(tag)
    check_tag(repo, tag, sha, required=True)
    if remote['isDraft'] or plan(remote, tag, sha, assets):
        raise RuntimeError('Release did not publish correctly')
    print(f'Verified {len(assets)} assets at {remote["url"]}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--publish', action='store_true')
    args = parser.parse_args()
    version = Path('VERSION').read_text(encoding='ascii').strip()
    directory = Path('dist')
    assets = release_assets(directory, version)
    print(f'Validated {len(assets)} files for {version}')
    if args.publish:
        publish(directory, version, assets)


if __name__ == '__main__':
    main()
