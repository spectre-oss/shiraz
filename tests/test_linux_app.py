# SPDX-License-Identifier: GPL-3.0-only
"""Development launch isolation, diagnostic output and profile ownership."""

import hashlib
import sys
import tempfile
import unittest
from contextlib import ExitStack
from pathlib import Path
from unittest.mock import patch

from shiraz.apk import FormatError


@unittest.skipUnless(sys.platform == 'linux', 'Linux launcher')
class PrivateLaunchTests(unittest.TestCase):
    def setUp(self):
        from shiraz import linux_app

        self.launch = linux_app
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.apk = self.root / 'base.apk'
        self.apk.write_bytes(b'checked')
        self.report = {'apk_sha256': hashlib.sha256(b'checked').hexdigest()}

    def test_copy_and_output_survive_replacement_without_sharing_siblings(self):
        source = self.root / 'other.txt'
        source.write_bytes(b'unselected')
        output = self.root / 'preview.ppm'
        with ExitStack() as stack:
            app = self.launch.PrivateLaunch(stack, self.apk, self.report, None, None)
            self.apk.write_bytes(b'changed')
            self.assertEqual(app.apk.read_bytes(), b'checked')
            snapshot = app.capture(output)
            env = {'SHIRAZ_PICK_FILE': str(source), 'HOME': str(self.root), 'OTHER': 'example'}
            work = self.root / 'work'
            ro, rw = app.configure(self.root, self.root / 'host', work, env, False)
            for path in (source, output, self.apk, self.root, work):
                self.assertNotIn(str(path), ro + rw)
            self.assertNotIn('SHIRAZ_PICK_FILE', env)
            self.assertNotIn('OTHER', env)
            snapshot.write_bytes(b'frame')
        self.assertEqual(output.read_bytes(), b'frame')
        self.assertEqual(source.read_bytes(), b'unselected')
        with ExitStack() as stack, self.assertRaises(FormatError):
            self.launch.PrivateLaunch(stack, self.apk, self.report, None, None)

    def test_relay_refuses_guest_links(self):
        path = self.root / 'frame.ppm'
        path.symlink_to(self.apk)
        out = self.root / 'output'
        with self.assertRaises(OSError):
            self.launch._publish(path, out, {})
        self.assertFalse(out.exists())

    def test_different_signers_never_inherit_saved_data(self):
        data = self.root / 'data/apps/org.example'
        first = self.report['apk_sha256']

        def open_profile(digest, signers, registered=False):
            result = {'apk_sha256': digest, 'verified_signers_sha256': signers}
            with patch.object(self.launch, 'verify_signatures', return_value=result):
                return self.launch.profile(data, self.apk, digest, None, None, registered)

        self.assertEqual(open_profile(first, ['one']), data)
        data.mkdir(parents=True)
        (data / 'state').write_bytes(b'private')
        self.assertEqual(open_profile('d' * 64, ['one']), data)
        alt = open_profile('e' * 64, ['two'])
        self.assertNotEqual(data, alt)
        self.assertFalse((alt / 'state').exists())
        self.assertEqual(open_profile('f' * 64, ['two']), alt)
        with self.assertRaises(FormatError):
            open_profile('f' * 64, ['two'], registered=True)
