# SPDX-License-Identifier: GPL-3.0-only
"""Host opt-in shared by the Python launcher and daemon. Android services run in the framework."""

import json
import os
import stat
import threading
from contextlib import contextmanager
from pathlib import Path

from .apk import FormatError

POLICY_VAR = 'SHIRAZ_INTERNAL_GOOGLE_SERVICES'


def google_services_enabled(choice):
    if choice is not None:
        if not isinstance(choice, bool):
            raise FormatError('Expected boolean enable_google_services')
        return choice
    root = Path(os.environ.get('XDG_CONFIG_HOME', ''))
    if not root.is_absolute():
        root = Path(os.environ.get('HOME', '')) / '.config'
    if not root.is_absolute():
        return False
    path = root / 'shiraz/config.json'

    def unique(pairs):
        if len(pairs) != len(dict(pairs)):
            raise FormatError('Duplicate Shiraz config.json keys')
        return dict(pairs)

    try:
        try:
            fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
        except FileNotFoundError:
            return False
        except OSError as error:
            raise FormatError('Cannot open Shiraz config.json') from error
        try:
            if not stat.S_ISREG(os.fstat(fd).st_mode):
                raise FormatError('Expected a regular Shiraz config.json')
            with os.fdopen(fd, 'rb', closefd=False) as stream:
                data = stream.read(65537)
        finally:
            os.close(fd)
        if len(data) > 65536:
            raise FormatError('Shiraz config.json is too large')
        config = json.loads(data.decode('utf-8'), object_pairs_hook=unique)
    except (ValueError, RecursionError) as error:
        raise FormatError('Invalid Shiraz config.json') from error
    keys = ('enable_google_services', 'enable-google-services')
    if not isinstance(config, dict) or all(key in config for key in keys):
        raise FormatError('Invalid Shiraz config.json')
    enabled = config.get(keys[0], config.get(keys[1], False))
    if not isinstance(enabled, bool):
        raise FormatError('Expected boolean enable_google_services')
    return enabled


class SessionPolicies:
    """Track only host-authorized choices for the lifetime of a verified launch."""

    def __init__(self, google_services=False):
        self._default = google_services is True
        self._active = {}
        self._lock = threading.Lock()
        self._offline = False

    @contextmanager
    def acquire(self, package, digest, choice, allow_network):
        key = (package, digest)
        if choice is not None and type(choice) is not bool:
            raise FormatError('Expected boolean enable_google_services')
        with self._lock:
            enabled, count = self._active.get(key, (self._default, 0))
            if choice is not None:
                if count and choice != enabled:
                    raise PermissionError(
                        'Close this app before changing its Play services setting'
                    )
                enabled = choice
            self._active[key] = enabled, count + 1
            # A job can outlive its originating launch. As in the Rust session,
            # keep later workers offline if an activity required it.
            if not allow_network:
                self._offline = True
        try:
            yield '1' if enabled else '0'
        finally:
            with self._lock:
                enabled, count = self._active[key]
                if count == 1:
                    del self._active[key]
                else:
                    self._active[key] = enabled, count - 1

    def apply_worker(self, env, package, digest):
        with self._lock:
            enabled, _ = self._active.get((package, digest), (self._default, 0))
            env[POLICY_VAR] = '1' if enabled else '0'
            if self._offline:
                env['SHIRAZ_WORKER_NETWORK'] = '0'
