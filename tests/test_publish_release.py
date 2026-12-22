# SPDX-License-Identifier: GPL-3.0-only
"""Exercise the release gate without any GitHub writes."""

import hashlib
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
import publish_release as release  # noqa: E402

VERSION = '1.2.3'
TAG = 'v' + VERSION
SHA = 'a' * 40


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)
        for name in release.products(VERSION):
            content = name.encode('ascii')
            if name in release.CLI:
                header = b'\x7fELF\x02\x01' + bytes(12) + release.CLI[name].to_bytes(2, 'little')
                trailer = struct.pack(
                    '<Q32s16s', len(content), hashlib.sha256(content).digest(), b'SHIRAZ-LINUX-01!'
                )
                content = header + content + trailer
            (self.directory / name).write_bytes(content)
            (self.directory / (name + '.sha256')).write_text(
                f'{hashlib.sha256(content).hexdigest()}  {name}\n'
            )
        self.assets = release.release_assets(self.directory, VERSION)

    def remote(self, *, draft=True, complete=True):
        return dict(
            tagName=TAG,
            targetCommitish=SHA,
            isDraft=draft,
            body=release.MARKER,
            url='https://github.com/example/project/releases/tag/' + TAG,
            assets=[
                dict(name=name, digest=digest, state='uploaded')
                for name, digest in self.assets.items()
            ]
            if complete
            else [],
        )

    def test_only_approved_files_and_valid_sidecars(self):
        (self.directory / 'test.apk').write_bytes(b'test')
        assets = release.release_assets(self.directory, VERSION)
        self.assertEqual(len(assets), 18)
        self.assertNotIn('test.apk', assets)
        self.assertIn('shiraz-aarch64.sha256', assets)
        self.assertIn('shiraz', assets)
        self.assertIn('Shiraz-Browser-Builder-1.2.3.zip.sha256', assets)
        for content in ('wrong  shiraz\n', self.assets['shiraz'][7:] + '  different\n'):
            (self.directory / 'shiraz.sha256').write_text(content)
            with self.assertRaisesRegex(ValueError, 'Incorrect checksum'):
                release.release_assets(self.directory, VERSION)

    def test_wrong_architecture_incomplete_payload_or_symlink_fails(self):
        path = self.directory / 'shiraz'
        data = bytearray(path.read_bytes())
        data[20] ^= 1
        path.write_bytes(data)
        with self.assertRaisesRegex(ValueError, 'Corrupt embedded runtime'):
            release.release_assets(self.directory, VERSION)
        path.write_bytes((self.directory / 'shiraz-aarch64').read_bytes())
        with self.assertRaisesRegex(ValueError, 'Wrong architecture'):
            release.release_assets(self.directory, VERSION)
        path.write_bytes(b'\x7fELF\x02\x01' + bytes(12) + b'\x3e\0')
        with self.assertRaisesRegex(ValueError, 'Missing embedded runtime'):
            release.release_assets(self.directory, VERSION)
        path.unlink()
        with self.assertRaisesRegex(ValueError, 'Missing or invalid'):
            release.release_assets(self.directory, VERSION)
        path.symlink_to(self.directory / 'shiraz-aarch64')
        with self.assertRaisesRegex(ValueError, 'Missing or invalid'):
            release.release_assets(self.directory, VERSION)

    def test_draft_retries_are_limited_to_our_own_release(self):
        remote = self.remote()
        self.assertEqual(release.plan(remote, TAG, SHA, self.assets), [])
        remote['assets'][0]['digest'] = None
        self.assertEqual(release.plan(remote, TAG, SHA, self.assets), ['shiraz'])
        remote['isDraft'] = False
        with self.assertRaisesRegex(RuntimeError, 'Published assets differ'):
            release.plan(remote, TAG, SHA, self.assets)
        for key, value in (('targetCommitish', 'other'), ('body', None), ('tagName', 'other')):
            remote = self.remote()
            remote[key] = value
            with self.assertRaises(RuntimeError):
                release.plan(remote, TAG, SHA, self.assets)
        remote = self.remote()
        remote['assets'].append({'name': 'unrecognized'})
        with self.assertRaisesRegex(RuntimeError, 'Unexpected assets'):
            release.plan(remote, TAG, SHA, self.assets)

    def test_publish_verifies_the_draft_first_and_is_idempotent(self):
        env = dict(GITHUB_REPOSITORY='example/project', GITHUB_RUN_ID='42', RELEASE_SHA=SHA)
        initial = self.remote(complete=False)
        complete = self.remote()
        published = self.remote(draft=False)
        with (
            mock.patch.dict('os.environ', env),
            mock.patch.object(release.subprocess, 'check_output', return_value=SHA),
            mock.patch.object(release.subprocess, 'run') as command,
            mock.patch.object(release, 'superseded', return_value=False) as newer,
            mock.patch.object(release, 'check_tag') as verify,
            mock.patch.object(release, 'release') as lookup,
        ):
            lookup.side_effect = [None, initial, initial]
            with self.assertRaisesRegex(RuntimeError, 'remains a draft'):
                release.publish(self.directory, VERSION, self.assets)
            self.assertEqual([c.args[0][2] for c in command.call_args_list], ['create', 'upload'])
            self.assertIn('--draft', command.call_args_list[0].args[0])
            self.assertIn('/actions/runs/42', command.call_args_list[0].kwargs['input'])
            command.reset_mock()
            lookup.side_effect = [initial, complete, published]
            release.publish(self.directory, VERSION, self.assets)
            self.assertEqual([c.args[0][2] for c in command.call_args_list], ['upload', 'edit'])
            self.assertIn('--draft=false', command.call_args_list[-1].args[0])
            verify.assert_called_with('example/project', TAG, SHA, required=True)
            command.reset_mock()
            lookup.side_effect = [published]
            release.publish(self.directory, VERSION, self.assets)
            command.assert_not_called()

            # A workflow update arriving during the upload must keep this a draft.
            lookup.side_effect = [initial, complete]
            newer.side_effect = [False, True]
            release.publish(self.directory, VERSION, self.assets)
            self.assertEqual([c.args[0][2] for c in command.call_args_list], ['upload'])

    def test_skip_only_if_workflows_have_changed_on_main(self):
        tree = f'100644 blob {SHA}\trust.yml\0'
        entry = '[{"name":"rust.yml","sha":"' + SHA + '"}]'
        with (
            mock.patch.dict('os.environ', GITHUB_STEP_SUMMARY=str(self.directory / 'summary')),
            mock.patch.object(release.subprocess, 'check_output') as output,
        ):
            output.side_effect = [entry, tree]
            self.assertFalse(release.superseded('example/project', TAG))
            output.side_effect = [entry.replace(SHA, 'b' * 40), tree]
            self.assertTrue(release.superseded('example/project', TAG))
            self.assertIn('superseded', (self.directory / 'summary').read_text())
            output.side_effect = ['[]']
            with self.assertRaises(RuntimeError):
                release.superseded('example/project', TAG)

    def test_tag_prefixes_cannot_satisfy_the_exact_match(self):
        with mock.patch.object(release.subprocess, 'check_output') as output:
            output.return_value = '[{"ref":"refs/tags/v1.2.30","object":{"sha":"a"}}]'
            release.check_tag('org/project', TAG, SHA)
            with self.assertRaisesRegex(RuntimeError, 'Tag'):
                release.check_tag('org/project', TAG, SHA, required=True)
            output.return_value = '[{"ref":"refs/tags/v1.2.3","object":{"sha":"other"}}]'
            with self.assertRaisesRegex(RuntimeError, 'Tag'):
                release.check_tag('org/project', TAG, SHA)
