# SPDX-License-Identifier: GPL-3.0-only
"""Host opt-in shared by the Python launcher and daemon. Android services run in the framework."""

import json
import os
import stat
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
