# SPDX-License-Identifier: GPL-3.0-only
"""Standalone runtime assembly and payload boundaries."""

import hashlib
import io
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
import build_standalone_cli as standalone  # noqa: E402
import standalone_notices as notices  # noqa: E402


class StandaloneArchiveTests(unittest.TestCase):
    def test_native_build_targets_and_media_requirements(self):
        for arch in ('x86_64', 'aarch64'):
            with (
                mock.patch.object(standalone.sys, 'platform', 'linux'),
                mock.patch.object(standalone.platform, 'machine', return_value=arch),
            ):
                self.assertEqual(standalone.host_architecture(), arch)
        with mock.patch.object(standalone.platform, 'machine', return_value='unknown'):
            with self.assertRaisesRegex(RuntimeError, 'native Linux'):
                standalone.host_architecture()
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(standalone.subprocess, 'check_output') as dynamic,
        ):
            dynamic.return_value = '(NEEDED) Shared library: [libc.so.6]'
            with self.assertRaisesRegex(RuntimeError, 'PipeWire camera support'):
                standalone.check_release_runtime(Path(tmp))
            dynamic.return_value = '(NEEDED) Shared library: [libpipewire-0.3.so.0]'
            with self.assertRaisesRegex(RuntimeError, 'Missing release dependency lib/libpipewire'):
                standalone.check_release_runtime(Path(tmp))

    def test_checksum_covers_launcher_and_payload_and_replaces_old_links(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp)
            (output / 'shiraz').symlink_to('shiraz-cli')
            previous = output / 'previous'
            previous.write_text('leave intact')
            (output / 'shiraz.sha256').symlink_to(previous)
            for i in range(2):
                stage = output / str(i)
                stage.mkdir()
                stub = stage / 'shiraz'
                data = bytes([i]) + b'launcher-payload-trailer'
                stub.write_bytes(data)
                stub.chmod(0o755)
                standalone.install_bundle(stub, output)
                self.assertEqual(
                    (output / 'shiraz.sha256').read_text(),
                    f'{hashlib.sha256(data).hexdigest()}  shiraz\n',
                )
                self.assertEqual(previous.read_text(), 'leave intact')
                self.assertFalse((output / 'shiraz').is_symlink())
                for name in (*standalone.ALIASES, *standalone.TOOLS):
                    self.assertTrue((output / name).samefile(output / 'shiraz'))
                    self.assertEqual((output / name).read_bytes(), data)

    def test_offline_notices_only_include_locked_target_crates(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            manifest = root / 'Cargo.toml'
            dest = root / 'Rust.txt'
            archive = root / 'registry/cache/index.crates.io-test/widget-1.0.0.crate'
            archive.parent.mkdir(parents=True)
            with tarfile.open(archive, 'w:gz') as tar:
                for name in ('LICENSE-MIT', 'LICENSES/Apache-2.0.txt', 'src/lib.rs', '../NOTICE'):
                    entry = tarfile.TarInfo('widget-1.0.0/' + name)
                    entry.size = 4
                    tar.addfile(entry, io.BytesIO(b'text'))
                link = tarfile.TarInfo('widget-1.0.0/COPYING')
                link.type = tarfile.SYMTYPE
                link.linkname = '/private'
                tar.addfile(link)
            with self.assertRaisesRegex(RuntimeError, 'checksum'):
                notices.license_texts(archive, 'widget-1.0.0', '0' * 64)
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            (root / 'Cargo.lock').write_text(
                ''.join(
                    f'[[package]]\nname = "{name}"\nversion = "1.0.0"\n'
                    f'source = "{notices.REGISTRY}"\nchecksum = "{digest}"\n'
                    for name in ('widget', 'unused')
                )
            )
            graph = 'shiraz-cli v0.1.0 (/private)\nwidget v1.0.0\nwidget v1.0.0 (*)\n'
            with (
                mock.patch.dict('os.environ', CARGO_HOME=tmp),
                mock.patch.object(notices.platform, 'machine', return_value='aarch64'),
                mock.patch.object(notices.subprocess, 'check_output', return_value=graph) as query,
            ):
                notices.rust_notices(manifest, ('shiraz-cli',), dest)
                self.assertIn('--offline', query.call_args.args[0])
                self.assertIn('aarch64-unknown-linux-musl', query.call_args.args[0])
                self.assertIn('--locked', query.call_args.args[0])
            texts = dest.read_text()
            self.assertEqual(texts.count('LICENSE-MIT'), 1)
            self.assertIn('LICENSES/Apache-2.0.txt', texts)
            for unexpected in ('lib.rs', 'NOTICE', 'COPYING', 'unused', '/private'):
                self.assertNotIn(unexpected, texts)

    def test_self_contained_aliases_and_reproducible_archive(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'bin').mkdir()
            cli = root / 'bin/shiraz-cli'
            cli.write_bytes(b'cli')
            cli.chmod(0o755)
            (root / 'bin/shiraz').symlink_to('shiraz-cli')
            (root / 'VERSION').write_text('0.1.0')
            first = io.BytesIO()
            self.assertEqual(standalone.write_archive(root, first), 8)
            second = io.BytesIO()
            standalone.write_archive(root, second)
            self.assertEqual(first.getvalue(), second.getvalue())
            first.seek(0)
            with tarfile.open(fileobj=first, mode='r:gz') as archive:
                self.assertEqual(archive.getnames(), ['VERSION', 'bin/shiraz', 'bin/shiraz-cli'])
                self.assertTrue(archive.getmember('bin/shiraz').isfile())
                self.assertEqual(archive.getmember('bin/shiraz').mode, 0o755)
                self.assertTrue(archive.getmember('bin/shiraz-cli').islnk())
                self.assertEqual(archive.getmember('bin/shiraz-cli').linkname, 'bin/shiraz')

    def test_rejects_application_apks_and_external_symlinks(self):
        with tempfile.TemporaryDirectory() as tmp:
            staging = Path(tmp) / 'staging'
            staging.mkdir()
            alias = Path(tmp) / 'alias'
            alias.symlink_to(staging, target_is_directory=True)
            root = alias / 'runtime'
            root.mkdir()
            (root / 'VERSION').write_text('0.1.0')
            self.assertEqual(standalone.write_archive(root, io.BytesIO()), 5)
            apk = root / 'unexpected.apk'
            apk.write_bytes(b'apk')
            with self.assertRaisesRegex(RuntimeError, 'application APK'):
                standalone.write_archive(root, io.BytesIO())
            apk.unlink()
            (root.parent / 'other').write_bytes(b'other')
            (root / 'leak').symlink_to('../other')
            with self.assertRaisesRegex(RuntimeError, 'escapes staging'):
                standalone.write_archive(root, io.BytesIO())


if __name__ == '__main__':
    unittest.main()
