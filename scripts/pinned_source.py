# SPDX-License-Identifier: GPL-3.0-only
"""Size-limited build inputs pinned to a single HTTPS URL and SHA-256."""

import hashlib
import os
import tempfile
import urllib.request
from pathlib import Path


class DirectOnly(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def source_bytes(cache, url, sha256, limit):
    def verify(stream):
        data = stream.read(limit + 1)
        if len(data) > limit or hashlib.sha256(data).hexdigest() != sha256:
            raise ValueError(f"{cache.name} size or SHA-256 mismatch")
        return data

    if not url.startswith("https://"):
        raise ValueError("Build source must use HTTPS")
    if any(p.is_symlink() for p in (cache, cache.parent, cache.parent.parent)):
        raise ValueError(f"Unexpected symlink in source cache for {cache.name}")
    if cache.exists():
        if not cache.is_file():
            raise ValueError(f"Expected a regular file for {cache.name}")
        with cache.open("rb") as stream:
            return verify(stream)
    print(f"Downloading pinned {cache.name} from {url}")
    with urllib.request.build_opener(DirectOnly()).open(url, timeout=30) as response:
        data = verify(response)
    cache.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=cache.parent) as tmp:
        pending = Path(tmp) / cache.name
        pending.write_bytes(data)
        os.replace(pending, cache)
    return data
