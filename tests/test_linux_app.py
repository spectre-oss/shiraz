# SPDX-License-Identifier: GPL-3.0-only
"""Development launch isolation, diagnostic output and profile ownership."""

import hashlib
import socket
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

    def test_audio_follows_the_selected_socket_when_it_appears(self):
        from shiraz.host_layout import pipewire_socket
        from shiraz.runtime import _detect_pipewire_alsa

        plugin = self.root / '.local/lib/alsa-lib/libasound_module_pcm_pipewire.so'
        plugin.parent.mkdir(parents=True)
        plugin.touch()
        selected = self.root / 'pipewire-9'
        env = {'PIPEWIRE_RUNTIME_DIR': str(self.root), 'PIPEWIRE_REMOTE': selected.name}
        self.assertEqual(_detect_pipewire_alsa(env, self.root), '')
        with socket.socket(socket.AF_UNIX) as server:
            server.bind(str(selected))
            self.assertEqual(pipewire_socket(env), selected)
            self.assertEqual(_detect_pipewire_alsa(env, self.root), 'pipewire')
            (self.root / 'pipewire-link').symlink_to(selected)
            for name in ('pipewire-link', 'bus', '../pipewire-9', 'pipewire-0'):
                env['PIPEWIRE_REMOTE'] = name
                self.assertIsNone(pipewire_socket(env))
                self.assertEqual(_detect_pipewire_alsa(env, self.root), '')

    def test_copy_and_output_survive_replacement_without_sharing_siblings(self):
        source = self.root / 'other.txt'
        source.write_bytes(b'unselected')
        output = self.root / 'preview.ppm'
        with ExitStack() as stack:
            app = self.launch.PrivateLaunch(stack, self.apk, self.report, None, None)
            self.apk.write_bytes(b'changed')
            self.assertEqual(app.apk.read_bytes(), b'checked')
            snapshot = app.capture(output)
            env = {
                'SHIRAZ_PICK_FILE': str(source),
                'SHIRAZ_CAMERA_FD': '7',
                'SHIRAZ_CAMERA_DEVICE_ONLY': '1',
                'SHIRAZ_V4L2_CAMERA': '/dev/video1',
                'HOME': str(self.root),
                'OTHER': 'example',
            }
            work = self.root / 'work'
            ro, rw = app.configure(self.root, self.root / 'host', work, env, False)
            for path in (source, output, self.apk, self.root, work):
                self.assertNotIn(str(path), ro + rw)
            self.assertNotIn('SHIRAZ_PICK_FILE', env)
            self.assertNotIn('SHIRAZ_CAMERA_FD', env)
            self.assertNotIn('SHIRAZ_CAMERA_DEVICE_ONLY', env)
            self.assertNotIn('SHIRAZ_V4L2_CAMERA', env)
            self.assertNotIn('OTHER', env)
            snapshot.write_bytes(b'frame')
        self.assertEqual(output.read_bytes(), b'frame')
        self.assertEqual(source.read_bytes(), b'unselected')
        with ExitStack() as stack, self.assertRaises(FormatError):
            self.launch.PrivateLaunch(stack, self.apk, self.report, None, None)

    def test_relay_skips_an_already_replaced_frame(self):
        path, out = self.root / 'frame.ppm', self.root / 'output'
        path.write_bytes(b'old')
        fstat = self.launch.os.fstat

        def replaced(fd):
            path.unlink()
            path.write_bytes(b'new')
            return fstat(fd)

        with patch.object(self.launch.os, 'fstat', replaced):
            self.launch._publish(path, out, {})
        self.assertFalse(out.exists())
        self.launch._publish(path, out, {})
        self.assertEqual(out.read_bytes(), b'new')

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
