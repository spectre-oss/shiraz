# SPDX-License-Identifier: GPL-3.0-only
import io
import os
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import patch

from shiraz import cli, spectre_daemon
from shiraz.apk import FormatError
from shiraz.play_services import POLICY_VAR, SessionPolicies, google_services_enabled


class PlayServicesPolicyTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        home = Path(folder.name)
        env = patch.dict(os.environ, {'HOME': str(home), POLICY_VAR: '1'}, clear=True)
        env.start()
        self.addCleanup(env.stop)
        self.config = home / '.config/shiraz/config.json'
        self.config.parent.mkdir(parents=True)

    def test_strict_host_opt_in(self):
        self.assertFalse(google_services_enabled(None))
        self.config.write_text('{"enable_google_services": true}')
        self.assertTrue(google_services_enabled(None))
        self.assertFalse(google_services_enabled(False))
        os.environ['XDG_CONFIG_HOME'] = str(self.config.parent)
        self.assertFalse(google_services_enabled(None))
        os.environ['XDG_CONFIG_HOME'] = 'relative'
        self.assertTrue(google_services_enabled(None))
        for invalid in (
            '[]',
            '[true]',
            'true',
            '{"enable_google_services": "true"}',
            '{"enable_google_services": 1}',
            '{"enable_google_services": null}',
            '{"enable_google_services": true, "enable-google-services": false}',
            '{"enable_google_services": false, "enable_google_services": true}',
            ' ' * 65536 + '{}',
        ):
            self.config.write_text(invalid)
            with self.assertRaises(FormatError):
                google_services_enabled(None)
        self.config.unlink()
        self.config.symlink_to('missing')
        with self.assertRaises(FormatError):
            google_services_enabled(None)
        with self.assertRaises(FormatError):
            google_services_enabled('false')

    def test_per_run_selection_independent_of_network_and_no_process_leak(self):
        seen = []

        def run(*args, **kwargs):
            seen.append((os.environ[POLICY_VAR], kwargs['allow_network']))
            return 0

        with (
            patch('shiraz.nix_env.ensure_nix_runtime_env'),
            patch.object(cli, 'inspect_apk', return_value={}),
            patch.object(cli, 'run_activity', side_effect=run),
        ):
            self.assertEqual(cli.main(['run', 'app.apk']), 0)
            self.assertEqual(cli.main(['run', 'app.apk', '--enable-google-services']), 0)
            self.assertEqual(cli.main(['run', 'app.apk', '--no-network']), 0)
            self.config.write_text('{"enable-google-services": true}')
            self.assertEqual(cli.main(['run', 'app.apk', '--no-network']), 0)
            self.assertEqual(cli.main(['run', 'app.apk', '--disable-google-services']), 0)
            with self.assertRaises(SystemExit), redirect_stderr(io.StringIO()):
                cli.main(
                    ['run', 'app.apk', '--enable-google-services', '--disable-google-services']
                )
        self.assertEqual(seen, [('0', True), ('1', True), ('0', False), ('1', False), ('0', True)])
        self.assertEqual(os.environ[POLICY_VAR], '1')

    def test_explicit_disable_and_offline_policy_govern_workers(self):
        policies = SessionPolicies(True)
        with policies.acquire('app', 'digest', False, False) as marker:
            self.assertEqual(marker, '0')
            with self.assertRaises(PermissionError), policies.acquire('app', 'digest', True, True):
                self.fail('conflicting live choices')
            env = {}
            policies.apply_worker(env, 'app', 'digest')
            self.assertEqual(env, {POLICY_VAR: '0', 'SHIRAZ_WORKER_NETWORK': '0'})
        policies.apply_worker(env, 'app', 'digest')
        self.assertEqual(env, {POLICY_VAR: '1', 'SHIRAZ_WORKER_NETWORK': '0'})

    def test_daemon_preserves_unspecified_choice(self):
        with (
            patch('shiraz.nix_env.ensure_nix_runtime_env'),
            patch.object(spectre_daemon, 'ensure_daemon_running', return_value=True),
            patch.object(spectre_daemon, 'ctl_request', return_value={'ok': True}) as request,
            redirect_stdout(io.StringIO()),
        ):
            for flags, value in (
                ([], None),
                (['--enable-google-services'], True),
                (['--disable-google-services'], False),
            ):
                self.assertEqual(cli.main(['launch-app', 'org.example.app', *flags]), 0)
                data = request.call_args.args[0]
                self.assertEqual('enable_google_services' in data, value is not None)
                self.assertIs(data.get('enable_google_services'), value)
