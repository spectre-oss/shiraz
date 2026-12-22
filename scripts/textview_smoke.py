#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Exercise plain text measurement, rendering, reflow and pointer input on OpenJDK and ART."""

import fcntl
import json
import shutil
import struct
import subprocess
import zipfile
from pathlib import Path

from art_smoke import DARWIN, HOST, JARS, NATIVE, environment

ROOT = Path(__file__).resolve().parents[1]
work = ROOT / 'build/textview-smoke'
work.mkdir(exist_ok=True)
lock = (work / '.lock').open('a')
try:
    fcntl.flock(lock.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    raise SystemExit('TextView smoke is already running')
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
        str(ROOT / '.deps/android-sdk/android.jar'),
        '-d',
        str(classes),
        str(ROOT / 'tests/apk/src/org/shiraz/fixture/TextViewFixture.java'),
    ],
    check=True,
)
subprocess.run(
    [
        'javac',
        '--release',
        '8',
        '-cp',
        str(classes) + ':' + classpath,
        '-d',
        str(classes),
        str(ROOT / 'tests/java/TextViewSmoke.java'),
        str(ROOT / 'tests/java/BrowserControlSmoke.java'),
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
            '-Djava.library.path=' + str(NATIVE / 'jvm-native' if DARWIN else NATIVE),
            '-cp',
            str(classes) + ':' + classpath,
            'TextViewSmoke',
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
            '-Djava.library.path=' + str(NATIVE) + ':' + str(HOST / 'lib64'),
            '-cp',
            str(ROOT / 'build/shiraz-framework.jar') + ':' + str(jar),
            'TextViewSmoke',
        ],
    )
)
marker = 'TEXTVIEW_RENDER_LAYOUT_INPUT_OK'
for runtime, command in commands:
    result = subprocess.run(
        command, env=environment(work), capture_output=True, text=True, timeout=30
    )
    (work / (runtime + '-stdout.log')).write_text(result.stdout)
    (work / (runtime + '-stderr.log')).write_text(result.stderr)
    if result.returncode or marker not in result.stdout.splitlines():
        raise SystemExit(
            'TextView smoke failed in '
            + runtime
            + '; inspect build/textview-smoke/'
            + runtime
            + '-stderr.log'
        )
    print('TEXTVIEW_OK ' + runtime)
    result = subprocess.run(
        [*command[:-1], 'BrowserControlSmoke'],
        env={**environment(work), 'SHIRAZ_BROWSER_RUNTIME': '1'},
        capture_output=True,
        text=True,
        timeout=30,
    )
    (work / (runtime + '-controls-stderr.log')).write_text(result.stderr)
    if result.returncode or 'BROWSER_CONTROL_LAYERS_OK' not in result.stdout.splitlines():
        raise SystemExit('Browser control test failed in ' + runtime + '\n' + result.stderr[-2048:])
    print('BROWSER_CONTROL_LAYERS_OK ' + runtime)
(work / 'result.json').write_text(
    json.dumps({'runtimes': ['openjdk', 'art'], 'marker': marker, 'component_only': True}, indent=2)
    + '\n'
)
