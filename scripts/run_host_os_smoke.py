#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Compile and run HostOsCrossPlatformSmoke on Linux, macOS, or Windows without requiring ART/dx."""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

STUBS = {
    'android/system/StructUtsname.java': (
        'package android.system;\n'
        'public final class StructUtsname { public String sysname = ""; }\n'
    ),
    'android/system/Os.java': (
        'package android.system;\n'
        'public final class Os {\n'
        '  public static StructUtsname uname() { throw new UnsatisfiedLinkError("host-jvm"); }\n'
        '}\n'
    ),
    'android/net/Uri.java': (
        'package android.net;\n'
        'import java.io.File;\n'
        'public class Uri {\n'
        '  private final String path;\n'
        '  private Uri(String path) { this.path = path; }\n'
        '  public static Uri fromFile(File file) { return new Uri(file.getAbsolutePath()); }\n'
        '  public String getScheme() { return path == null ? null : "file"; }\n'
        '  public String getPath() { return path; }\n'
        '}\n'
    ),
    'android/content/Intent.java': (
        'package android.content;\n'
        'import android.net.Uri;\n'
        'import java.util.Set;\n'
        'public class Intent {\n'
        '  public static final String ACTION_MAIN = "android.intent.action.MAIN";\n'
        '  public static final String ACTION_VIEW = "android.intent.action.VIEW";\n'
        '  public static final String ACTION_CHOOSER = "android.intent.action.CHOOSER";\n'
        '  public static final String ACTION_GET_CONTENT = "android.intent.action.GET_CONTENT";\n'
        '  public static final String ACTION_OPEN_DOCUMENT = "android.intent.action.OPEN_DOCUMENT";\n'
        '  public static final String ACTION_PICK = "android.intent.action.PICK";\n'
        '  public static final String EXTRA_INTENT = "android.intent.extra.INTENT";\n'
        '  public static final String CATEGORY_LAUNCHER = "android.intent.category.LAUNCHER";\n'
        '  public static final String CATEGORY_APP_BROWSER = "android.intent.category.APP_BROWSER";\n'
        '  private String action;\n'
        '  private String type;\n'
        '  private Intent inner;\n'
        '  public Intent() {}\n'
        '  public Intent(String action) { this.action = action; }\n'
        '  public Intent setType(String type) { this.type = type; return this; }\n'
        '  public static Intent createChooser(Intent target, CharSequence title) {\n'
        '    Intent c = new Intent(ACTION_CHOOSER);\n'
        '    c.inner = target;\n'
        '    return c;\n'
        '  }\n'
        '  public String getAction() { return action; }\n'
        '  public String getType() { return type; }\n'
        '  public Set<String> getCategories() { return null; }\n'
        '  public Intent getSelector() { return null; }\n'
        '  public Object getComponent() { return null; }\n'
        '  public String getPackage() { return null; }\n'
        '  public Uri getData() { return null; }\n'
        '  @SuppressWarnings("unchecked")\n'
        '  public <T> T getParcelableExtra(String key) {\n'
        '    return EXTRA_INTENT.equals(key) ? (T) inner : null;\n'
        '  }\n'
        '}\n'
    ),
}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        '--stubs',
        action='store_true',
        help='Force stub Android classes even if built classes exist.',
    )
    args = parser.parse_args()

    framework_classes = ROOT / 'build' / 'framework' / 'classes'
    core_jar = (
        ROOT
        / 'context'
        / 'art_standalone'
        / 'out'
        / 'host'
        / 'common'
        / 'obj'
        / 'JAVA_LIBRARIES'
        / 'core-libart-hostdex_intermediates'
        / 'classes.jar'
    )
    tmp = Path(tempfile.mkdtemp(prefix='shiraz-host-os-smoke-'))
    try:
        out_dir = tmp / 'classes'
        out_dir.mkdir(parents=True, exist_ok=True)
        if (
            not args.stubs
            and (framework_classes / 'shiraz' / 'runtime' / 'HostOs.class').is_file()
            and core_jar.is_file()
        ):
            cp = f'{framework_classes}{os.pathsep}{core_jar}'
            subprocess.run(
                [
                    'javac',
                    '--release',
                    '8',
                    '-cp',
                    cp,
                    '-d',
                    str(out_dir),
                    str(ROOT / 'tests' / 'java' / 'HostOsCrossPlatformSmoke.java'),
                ],
                check=True,
            )
            run_cp = f'{out_dir}{os.pathsep}{cp}'
        else:
            stub_root = tmp / 'stubs'
            stub_files = []
            for rel, code in STUBS.items():
                path = stub_root / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(code, encoding='utf-8')
                stub_files.append(str(path))
            subprocess.run(
                [
                    'javac',
                    '--release',
                    '8',
                    '-d',
                    str(out_dir),
                    *stub_files,
                    str(ROOT / 'java' / 'shiraz' / 'runtime' / 'HostOs.java'),
                    str(ROOT / 'java' / 'shiraz' / 'runtime' / 'ExternalLauncher.java'),
                    str(ROOT / 'java' / 'shiraz' / 'runtime' / 'HostContentPicker.java'),
                    str(ROOT / 'tests' / 'java' / 'HostOsCrossPlatformSmoke.java'),
                ],
                check=True,
            )
            run_cp = str(out_dir)

        subprocess.run(
            ['java', '-cp', run_cp, 'shiraz.runtime.HostOsCrossPlatformSmoke'],
            check=True,
        )
        return 0
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == '__main__':
    raise SystemExit(main())
