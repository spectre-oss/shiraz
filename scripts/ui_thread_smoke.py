#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Exercise inline and queued UI thread callbacks on OpenJDK and ART."""

import fcntl
import json
from pathlib import Path
import shutil
import struct
import subprocess
import zipfile
from art_smoke import environment, HOST, JARS

ROOT = Path(__file__).resolve().parents[1]
work = ROOT / 'build/ui-thread-smoke'
work.mkdir(exist_ok=True)
lock = (work / '.lock').open('a')
try:
    fcntl.flock(lock.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    raise SystemExit('UI thread smoke is already running')
(work / 'result.json').unlink(missing_ok=True)
classes = work / 'classes'
if classes.exists():
    shutil.rmtree(classes)
classes.mkdir()
framework = ROOT / 'build/framework/classes'
core = (
    ROOT
    / 'context/art_standalone/out/host/common/obj/JAVA_LIBRARIES/core-libart-hostdex_intermediates/classes.jar'
)
classpath = str(framework) + ':' + str(core)
subprocess.run(
    [
        'javac',
        '--release',
        '8',
        '-cp',
        str(classes) + ':' + classpath,
        '-d',
        str(classes),
        str(ROOT / 'tests/java/UiThreadSmoke.java'),
        str(ROOT / 'tests/java/net/osmand/plus/resources/IndexReloadFixture.java'),
    ],
    check=True,
)
commands = [
    (
        'openjdk',
        [
            'java',
            '-Xcheck:jni',
            '-Dshiraz.frameworkResources=' + str(ROOT / 'build/framework-res/framework-res.apk'),
            '-Djava.library.path=' + str(ROOT / 'build'),
            '-cp',
            str(classes) + ':' + classpath,
            'UiThreadSmoke',
        ],
    )
]
dex = work / 'classes.dex'
subprocess.run(
    [str(HOST / 'bin/dx'), '--dex', '--min-sdk-version=27', '--output=' + str(dex), str(classes)],
    env=environment(work),
    check=True,
)
jar = work / 'smoke.jar'
with zipfile.ZipFile(jar, 'w') as archive:
    entry = zipfile.ZipInfo('classes.dex')
    padding = (-(30 + len(entry.filename) + 4)) % 4
    entry.extra = struct.pack('<HH', 0xFFFF, padding) + b'\0' * padding
    archive.writestr(entry, dex.read_bytes())
vm = HOST / 'bin/dalvikvm64'
if not vm.is_file():
    vm = HOST / 'bin/dalvikvm'
commands.append(
    (
        'art',
        [
            str(vm),
            '-Xbootclasspath:' + ':'.join(str(HOST / 'framework' / name) for name in JARS),
            '-Xcheck:jni',
            '-Xusejit:false',
            '-Xint',
            '-Xnoimage-dex2oat',
            '-Xcompiler:' + str(HOST / 'bin/dex2oat'),
            '-Dshiraz.frameworkResources=' + str(ROOT / 'build/framework-res/framework-res.apk'),
            '-Djava.library.path=' + str(ROOT / 'build'),
            '-cp',
            str(ROOT / 'build/shiraz-framework.jar') + ':' + str(jar),
            'UiThreadSmoke',
        ],
    )
)
jit_command = [arg for arg in commands[-1][1] if arg not in ('-Xint', '-Xusejit:false')]
jit_command.insert(1, '-Xusejit:true')
commands.append(('art-jit', jit_command))
marker = 'UI_THREAD_DISPATCH_OK'
for runtime, command in commands:
    result = subprocess.run(
        command, env=environment(work), capture_output=True, text=True, timeout=30
    )
    (work / (runtime + '-stdout.log')).write_text(result.stdout)
    (work / (runtime + '-stderr.log')).write_text(result.stderr)
    if result.returncode or marker not in result.stdout.splitlines():
        raise SystemExit(
            'UI thread smoke failed in '
            + runtime
            + '; inspect build/ui-thread-smoke/'
            + runtime
            + '-stderr.log'
        )
    print('UI_THREAD_OK ' + runtime)
(work / 'result.json').write_text(
    json.dumps(
        {'runtimes': ['openjdk', 'art', 'art-jit'], 'marker': marker, 'component_only': True},
        indent=2,
    )
    + '\n'
)
