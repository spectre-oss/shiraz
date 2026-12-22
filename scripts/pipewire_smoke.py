#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Test the shipped capture library against generated video and a 440 Hz tone."""

import os
import platform
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack, contextmanager
from pathlib import Path

from build_standalone_cli import LOADERS

# WirePlumber runs only its link policy. No device monitor, session bus or
# display from the host is inherited by the test. The screen must be skipped.
SOURCES = """
context.spa-libs = {
  audiotestsrc = audiotestsrc/libspa-audiotestsrc
  videotestsrc = videotestsrc/libspa-videotestsrc
}
context.objects = [
 { factory = spa-node-factory args = { factory.name = videotestsrc
   node.name = shiraz-test-screen media.role = Screen media.class = Video/Source priority.session = 2000 } }
 # An inactive virtual camera can be ranked above the user's working camera.
 # Give it no usable video formats, so routing to it fails the frame check.
 { factory = adapter args = { factory.name = support.null-audio-sink audio.channels = 1
   node.name = shiraz-inactive media.class = Video/Source/Virtual priority.session = 1500 } }
 { factory = spa-node-factory args = { factory.name = videotestsrc
   node.name = shiraz-test-camera media.class = Video/Source priority.session = 1000 } }
 { factory = adapter args = { factory.name = audiotestsrc
   node.name = shiraz-test-tone media.class = Audio/Source priority.session = 1000 @TONE_FORMAT@ } }
 { factory = adapter args = { factory.name = audiotestsrc
   node.name = shiraz-test-quiet media.class = Audio/Source priority.session = 100 audio.channels = 1
   node.param.Props = { volume = 0.25 } } }
]
"""


@contextmanager
def daemon(command, env):
    with tempfile.TemporaryFile() as output:
        process = subprocess.Popen(command, env=env, stdout=output, stderr=subprocess.STDOUT)
        try:
            yield process
        except Exception:
            output.seek(max(0, output.tell() - 8192))
            print(output.read().decode(errors='replace'), file=sys.stderr)
            raise
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


@contextmanager
def private_graph(*, stereo=False):
    # Keep socket paths short even in the fixture's deliberately long HOME.
    with tempfile.TemporaryDirectory(prefix='shiraz-pw-', dir='/tmp') as tmp, ExitStack() as stack:
        conf = Path(tmp) / 'config/pipewire/pipewire.conf.d'
        conf.mkdir(parents=True)
        remote = 'pipewire-shiraz-test'
        env = {
            'HOME': tmp,
            'PATH': os.environ['PATH'],
            'XDG_RUNTIME_DIR': tmp,
            'XDG_CONFIG_HOME': tmp + '/config',
            'PIPEWIRE_RUNTIME_DIR': tmp,
            'PIPEWIRE_CORE': remote,
            'PIPEWIRE_REMOTE': remote,
            'DBUS_SYSTEM_BUS_ADDRESS': 'unix:path=' + tmp + '/absent',
        }
        version = subprocess.check_output(['wireplumber', '--version'], env=env, text=True)
        legacy = '0.4.' in version
        policy = ['--config-file', 'policy.conf'] if legacy else ['--profile=policy']
        # The 0.4 policy-only profile reads default nodes, but its hardware
        # monitor normally creates them. Supply the test desktop's default.
        tone_format = (
            'audio.channels = 2 audio.position = [ FL FR ] audio.rate = 48000 audio.format = F32LE'
            if stereo
            else 'audio.channels = 1'
        )
        sources = SOURCES.replace('@TONE_FORMAT@', tone_format)
        if legacy:
            sources = sources.replace(
                'context.objects = [',
                ('context.objects = [\n { factory = metadata args = { metadata.name = default } }'),
            )
        (conf / '90-test.conf').write_text(sources)
        server = stack.enter_context(daemon(['pipewire'], env))
        for _ in range(100):
            if (Path(tmp) / remote).is_socket():
                break
            if server.poll() is not None:
                raise RuntimeError('private PipeWire daemon failed')
            time.sleep(0.05)
        else:
            raise RuntimeError('missing private PipeWire socket')

        def set_default(kind, name):
            subprocess.run(
                [
                    'pw-metadata',
                    '-n',
                    'default',
                    '0',
                    f'default.{kind}.source',
                    f'{{"name":"{name}"}}',
                    'Spa:String:JSON',
                ],
                env=env,
                check=True,
                timeout=5,
            )

        if legacy:
            set_default('audio', 'shiraz-test-tone')
        manager = stack.enter_context(daemon(['wireplumber', *policy], env))
        for _ in range(100):
            listing = subprocess.check_output(
                ['pw-cli', 'ls', 'Node'], env=env, text=True, timeout=5
            )
            if manager.poll() is not None:
                raise RuntimeError('WirePlumber policy unavailable')
            clients = subprocess.check_output(
                ['pw-cli', 'ls', 'Client'], env=env, text=True, timeout=5
            )
            # A connected policy client can precede its default metadata object.
            defaults = subprocess.check_output(
                ['pw-metadata', '-n', 'default'], env=env, text=True, timeout=5
            )
            if (
                'default.audio.source' in defaults
                and 'shiraz-inactive' in listing
                and 'shiraz-test-camera' in listing
                and 'shiraz-test-tone' in listing
                and 'shiraz-test-quiet' in listing
                and 'wireplumber' in clients.lower()
            ):
                break
            time.sleep(0.05)
        else:
            raise RuntimeError('missing generated sources or session policy')
        set_default('video', 'shiraz-test-camera')
        yield env


def test_runtime(runtime, probe):
    with private_graph() as env:
        lib = runtime / '.local/lib'
        env.update(
            {
                'PIPEWIRE_CONFIG_DIR': str(runtime / '.local/share/pipewire'),
                'PIPEWIRE_MODULE_DIR': str(lib / 'pipewire-0.3'),
                'SPA_PLUGIN_DIR': str(lib / 'spa-0.2'),
                'SHIRAZ_PIPEWIRE_CAMERA_TARGET': 'shiraz-test-screen',
            }
        )
        loader = lib / LOADERS[platform.machine()]
        search = os.pathsep.join(map(str, (runtime / 'build', lib)))
        subprocess.run([loader, '--library-path', search, probe], env=env, check=True, timeout=25)


def test_desktop_microphone():
    """Request mono and stereo PCM from an isolated Pulse server."""
    with private_graph(stereo=True) as env, daemon(['pipewire-pulse'], env) as pulse:
        socket = Path(env['XDG_RUNTIME_DIR']) / 'pulse/native'
        for _ in range(100):
            if pulse.poll() is not None:
                raise RuntimeError('private PipeWire-Pulse daemon failed')
            if socket.is_socket():
                break
            time.sleep(0.05)
        else:
            raise RuntimeError('missing private Pulse socket')
        subprocess.run(
            [
                'cargo',
                'test',
                '--manifest-path',
                'rust/Cargo.toml',
                '--locked',
                '-p',
                'shiraz-art',
                '--lib',
                'microphone::tests::generated_pulse_audio',
                '--',
                '--exact',
                '--ignored',
                '--nocapture',
            ],
            cwd=Path(__file__).resolve().parents[1],
            env=dict(os.environ, SHIRAZ_TEST_PULSE_SOCKET=str(socket)),
            check=True,
        )


if __name__ == '__main__':
    test_desktop_microphone()
