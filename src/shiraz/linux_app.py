# SPDX-License-Identifier: GPL-3.0-only
"""Private Linux launch inputs for the development runner.

Both launchers execute the same namespace, Landlock and seccomp helper.
Application code never receives a directory containing a host output file.
"""

import fcntl
import hashlib
import json
import os
import re
import stat
import tempfile
import threading
from contextlib import contextmanager
from pathlib import Path

from .apk import FormatError
from .apk_verifier import verify_signatures


def regular(path):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise FormatError('Expected a private regular file')
    return info


def _stage(apk, path, digest):
    fd = os.open(apk, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    with os.fdopen(fd, 'rb') as source, path.open('xb') as dest:
        meta = os.fstat(fd)
        if not stat.S_ISREG(meta.st_mode) or meta.st_size > 1024**3:
            raise FormatError('Expected a bounded regular APK')
        hashed = hashlib.sha256()
        while chunk := source.read(256 * 1024):
            if dest.tell() + len(chunk) > meta.st_size:
                raise FormatError('APK grew during staging')
            hashed.update(chunk)
            dest.write(chunk)
        if hashed.hexdigest() != digest:
            raise FormatError('APK changed after inspection')
    return path


def _signers(path, digest):
    try:
        checked = verify_signatures(path)
    except FormatError:
        return []
    if checked['apk_sha256'] != digest:
        raise FormatError('APK changed during verification')
    return checked['verified_signers_sha256']


def _record(path):
    try:
        info = regular(path)
    except FileNotFoundError:
        return None
    if info.st_size > 4096:
        raise FormatError('Invalid app identity')
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW), 'rb') as stream:
        return json.loads(stream.read(4097))


def _private(path):
    path.mkdir(exist_ok=True, mode=0o700)
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_mode & 0o077:
        raise FormatError('Unsafe profile directory')
    return path


def profile(data, apk, digest, split, split_digest, registered):
    """Match the Rust host-only owner record, including legacy install migration."""
    base = data.parent.parent
    base.mkdir(exist_ok=True, parents=True, mode=0o700)
    owners = _private(base / '.owners')
    key = hashlib.sha256(data.name.encode()).hexdigest()
    marker = owners / (key + '.json')
    lock = os.open(owners / (key + '.lock'), os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    with os.fdopen(lock, 'rb'):
        fcntl.flock(lock, fcntl.LOCK_EX)
        fingerprint = digest
        if split:
            fingerprint = hashlib.sha256(f'{digest}:{split_digest}'.encode()).hexdigest()
        owner = _record(marker)
        if owner and owner['digest'] == fingerprint:
            return data
        signers = _signers(apk, digest)
        if split and _signers(split, split_digest) != signers:
            raise FormatError('Native split and base APK signers differ')
        if owner:
            allowed = signers and owner['signers'] == signers
        elif data.is_dir() and any(data.iterdir()):
            legacy = _record(data / '.package-install.json')
            allowed = legacy and legacy.get('version') == 1 and legacy.get('sha256') == fingerprint
        else:
            allowed = True
        if allowed:
            with tempfile.NamedTemporaryFile(dir=owners, delete=False) as out:
                out.write(json.dumps(dict(digest=fingerprint, signers=signers)).encode())
            os.replace(out.name, marker)
            return data
        if registered:
            raise FormatError('APK does not own the registered data directory')
        identity = ','.join(signers) or fingerprint
        scope = _private(
            _private(base / '.profiles') / hashlib.sha256(identity.encode()).hexdigest()
        )
        if (scope / data.name).is_symlink():
            raise FormatError('Invalid alternate app profile')
        print('shiraz: APK ownership differs or is unverified. Using a separate app profile.')
        return scope / data.name


def _publish(source, target, previous):
    try:
        fd = os.open(source, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    except FileNotFoundError:
        return
    with os.fdopen(fd, 'rb') as stream:
        info = os.fstat(fd)
        if info.st_nlink == 0:  # atomically replaced by the next live frame
            return
        stamp = (info.st_ino, info.st_ctime_ns)
        if previous.get(source) == stamp:
            return
        limit = 3 * 16 * 1024**2 + 64
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size > limit:
            raise FormatError('Invalid sandbox capture')
        content = stream.read(info.st_size + 1)
        if len(content) != info.st_size:
            raise FormatError('Snapshot changed during copy')
        with tempfile.NamedTemporaryFile(dir=target.parent, delete=False) as out:
            out.write(content)
        os.replace(out.name, target)
        previous[source] = stamp


@contextmanager
def _relay(outputs):
    previous = {}
    finished = threading.Event()
    failures = []

    def copy():
        for source, target in outputs.items():
            _publish(source, target, previous)

    def monitor():
        try:
            while not finished.wait(0.032):
                copy()
        except (OSError, FormatError) as exc:
            failures.append(exc)

    worker = threading.Thread(target=monitor)
    worker.start()
    try:
        yield
    finally:
        finished.set()
        worker.join()
    if failures:
        raise failures[0]
    copy()


class PrivateLaunch:
    def __init__(self, stack, apk, report, split, split_report):
        self.stack = stack
        directory = Path(stack.enter_context(tempfile.TemporaryDirectory(dir='/tmp')))
        self.root = directory / 'root'
        self.root.mkdir()
        self.captures = directory / 'captures'
        self.captures.mkdir()
        self.outputs = {}
        self.apk = _stage(apk, directory / 'base.apk', report['apk_sha256'])
        self.split = (
            _stage(split, directory / 'split.apk', split_report['apk_sha256']) if split else None
        )

    def capture(self, path):
        if not path:
            return None
        source = self.captures / f'{len(self.outputs)}.ppm'
        self.outputs[source] = Path(path)
        return source

    def configure(self, root, host, work, env, allow_network):
        ro = [self.apk, work / 'application.properties', work / 'app_lib']
        ro.extend(host / name for name in ('bin', 'framework', 'lib64'))
        ro.extend(
            root / '.local' / name
            for name in (
                'lib',
                'share/alsa',
                'share/bionic_translation',
                'share/espeak-ng-data',
                'share/glvnd',
                'share/pipewire',
                'share/shiraz',
                'share/X11/xkb',
            )
        )
        ro.append(root / 'build/framework-res/framework-res.apk')
        for pattern in ('lib*.so', 'lib*.so.*', '*.jar'):
            ro.extend(p for p in (root / 'build').glob(pattern) if p.is_file())
        ro.extend(Path('/sys/devices').glob('pci*'))
        if allow_network:
            ro.extend(('/sys/class/net', '/sys/devices/virtual/net'))
        for key in ('SHIRAZ_LIVE_INPUT', 'SHIRAZ_INPUT_SCRIPT', 'SHIRAZ_DEVICE_PROFILE'):
            if env.get(key) and Path(env[key]).is_file():
                ro.append(Path(env[key]).resolve())
        if env.get('SHIRAZ_AOT_DIR'):
            ro.append(Path(env['SHIRAZ_AOT_DIR']).resolve())
        if env.get('XDG_RUNTIME_DIR') and Path(env['XDG_RUNTIME_DIR']).is_absolute():
            xdg = Path(env['XDG_RUNTIME_DIR'])
            pw = Path(env.get('PIPEWIRE_RUNTIME_DIR', xdg))
            if not pw.is_absolute():
                pw = xdg
            remote = pw / (env.get('PIPEWIRE_REMOTE') or 'pipewire-0')
            if (
                remote.parent == pw
                and re.fullmatch(r'pipewire-[a-zA-Z0-9._-]+', remote.name)
                and remote.is_socket()
                and not remote.is_symlink()
            ):
                ro.append(remote)
            for path in (
                xdg / env.get('WAYLAND_DISPLAY', 'wayland-0'),
                xdg / 'pulse/native',
            ):
                if path.is_socket() and not path.is_symlink():
                    ro.append(path)
        if env.get('WAYLAND_DISPLAY') and env.get('SDL_VIDEODRIVER') != 'x11':
            env.pop('DISPLAY', None)
            env.pop('XAUTHORITY', None)
        elif match := re.fullmatch(r':(\d+)(?:\.\d+)?', env.get('DISPLAY', '')):
            ro.append('/tmp/.X11-unix/X' + match[1])
            if env.get('XAUTHORITY') and Path(env['XAUTHORITY']).is_file():
                ro.append(env['XAUTHORITY'])
        rw = [work / sub for sub in ('home', 'tmp', 'android-data')]
        rw.extend(('/dev/null', '/dev/zero'))
        rw.extend(p for p in Path('/dev/dri').glob('renderD*') if p.is_char_device())
        for key in ('SHIRAZ_FRAME_STATS', 'SHIRAZ_EMBED_FRAME'):
            if env.get(key):
                path = Path(env[key])
                if not path.exists():
                    path.touch(exist_ok=False, mode=0o600)
                regular(path)
                rw.append(path)
        if target := env.get('SHIRAZ_PRESENT_SNAPSHOT'):
            env['SHIRAZ_PRESENT_SNAPSHOT'] = str(self.capture(target))
        if self.outputs:
            rw.append(self.captures)
            self.stack.enter_context(_relay(self.outputs))
        for key in list(env):
            if (
                key
                in (
                    'SHIRAZ_PICK_FILE',
                    'SHIRAZ_CAMERA_FD',
                    'SHIRAZ_CAMERA_DEVICE_ONLY',
                    'SHIRAZ_V4L2_CAMERA',
                    'SHIRAZ_SANDBOX_ALLOW_FALLBACK',
                    'SHIRAZ_DATA_ROOT',
                    'SHIRAZ_HOME',
                    'SHIRAZ_STANDALONE_EXE',
                    'SHIRAZ_PRESENT_SAMPLES',
                )
                or key.endswith('_KEY')
                or any(word in key for word in ('TOKEN', 'PASSWORD', 'SECRET'))
                or not key.startswith(
                    (
                        'SHIRAZ_',
                        'ANDROID_',
                        'LD_',
                        'XDG_',
                        'EGL_',
                        'SDL_',
                        'LIBGL_',
                        'MESA_',
                        'PIPEWIRE_',
                        'SPA_',
                        'ALSA_',
                        'FONTCONFIG_',
                        'LC_',
                        'VK_',
                        '__EGL_',
                        'WAYLAND_DISPLAY',
                        'XKB_',
                    )
                )
                and key
                not in (
                    'BOOTCLASSPATH',
                    'BIONIC_LD_LIBRARY_PATH',
                    'DISPLAY',
                    'XAUTHORITY',
                    'LANG',
                    'LANGUAGE',
                    'TZ',
                    'bo_reuse',
                )
            ):
                del env[key]
        env.update(HOME=str(work / 'home'), TMPDIR=str(work / 'tmp'))
        return tuple(dict.fromkeys(map(str, ro))), tuple(dict.fromkeys(map(str, rw)))
