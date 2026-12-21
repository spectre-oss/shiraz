#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Prepare pinned ZXing Java sources for offline Vision, at framework build time only."""

import hashlib
import io
import os
import re
import tempfile
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NAME = "core-3.6.0-sources.jar"
CACHE = ROOT / ".deps/zxing" / NAME
SHA256 = "13ecdbc27cd2477f3f9d6eb99b9342c20b8fd4cc2a33be39af64b2004814b178"
SOURCE = "https://repo.maven.apache.org/maven2/com/google/zxing/core/3.6.0/" + NAME
MAX_BYTES = 1024 * 1024


class DirectOnly(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def verified(stream):
    data = stream.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES or hashlib.sha256(data).hexdigest() != SHA256:
        raise ValueError(f"{NAME} size or SHA-256 mismatch")
    return data


def source_archive():
    if CACHE.is_symlink() or CACHE.parent.is_symlink():
        raise ValueError("Expected a regular ZXing source cache")
    if CACHE.exists():
        if not CACHE.is_file():
            raise ValueError("Expected a regular ZXing source archive")
        with CACHE.open("rb") as stream:
            return verified(stream)
    print(f"Downloading pinned ZXing sources from Maven Central into {CACHE.relative_to(ROOT)}")
    with urllib.request.build_opener(DirectOnly()).open(SOURCE, timeout=30) as response:
        data = verified(response)
    CACHE.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=CACHE.parent) as tmp:
        pending = Path(tmp) / NAME
        pending.write_bytes(data)
        os.replace(pending, CACHE)
    return data


def prepare_sources(directory):
    """Relocate ZXing so the framework cannot replace an APK's own library.

    javac gets a private source path. Only classes used by the readers are
    compiled. A fresh directory also prevents stale or unrelated Java inputs.
    """
    with zipfile.ZipFile(io.BytesIO(source_archive())) as archive:
        for info in archive.infolist():
            if not info.filename.endswith(".java"):
                continue
            match = re.fullmatch(
                r"com/google/zxing/((?:[a-zA-Z0-9_]+/)*[a-zA-Z0-9_]+\.java)", info.filename
            )
            if not match:
                raise ValueError("Unexpected path in ZXing source archive")
            source = archive.read(info).decode()
            target = Path(directory) / "shiraz/internal/zxing" / match[1]
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(
                "// Relocated for Shiraz to avoid APK class conflicts. See LICENSES/ZXING-NOTICE.txt.\n"
                + source.replace("com.google.zxing", "shiraz.internal.zxing"),
                encoding="utf-8",
            )


if __name__ == "__main__":
    try:
        source_archive()
    except (OSError, ValueError) as exc:
        raise SystemExit(f"Cannot prepare ZXing sources: {exc}") from exc
