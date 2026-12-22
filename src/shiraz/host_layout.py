# SPDX-License-Identifier: GPL-3.0-only
"""Host-specific output layout of the art_standalone AOSP make build."""

import hashlib
import os
import platform
import re
from pathlib import Path


def host_tag(system=None):
    """AOSP HOST_PREBUILT_TAG of the build host.

    The darwin-arm64 combo keeps the historical darwin-x86 tag, and linux-arm64
    keeps linux-x86, so the make rules stay unchanged. Windows uses windows-x86.
    """
    name = (system or platform.system()).strip().lower()
    if name == 'darwin':
        return 'darwin-x86'
    if name.startswith('win'):
        return 'windows-x86'
    return 'linux-x86'


def host_out_dir(tree=None, system=None):
    """out/host/<tag>, relative, or below the given art_standalone tree."""
    relative = Path('out/host') / host_tag(system)
    return Path(tree) / relative if tree is not None else relative


def pipewire_socket(env):
    """Select the same non-symlink media socket for playback and confinement."""
    directory = Path(env.get('PIPEWIRE_RUNTIME_DIR') or env.get('XDG_RUNTIME_DIR') or '')
    if not directory.is_absolute():
        return None
    remote = directory / (env.get('PIPEWIRE_REMOTE') or 'pipewire-0')
    try:
        if (
            remote.parent == directory
            and re.fullmatch(r'pipewire-[a-zA-Z0-9._-]+', remote.name)
            and not remote.is_symlink()
            and remote.is_socket()
        ):
            return remote
    except OSError:
        pass
    return None


def darwin_socket_directory(root):
    """Keep the 32-hex emulated abstract socket name below Darwin's 104-byte limit.

    Short checkouts retain their namespace. Long roots use a deterministic
    per-UID/per-checkout directory; LocalSocket creates it with mode 0700 and
    rejects symlinks, other owners and unsafe permissions before binding.
    This selects a path only and never creates or changes a host directory.
    """
    root = Path(root).resolve()
    preferred = root / '.local/sockets'
    if len(os.fsencode(preferred)) + 1 + 32 < 104:
        return preferred
    digest = hashlib.sha256(os.fsencode(root)).hexdigest()[:16]
    return Path('/tmp') / f'shiraz-local-{os.getuid()}-{digest}'
