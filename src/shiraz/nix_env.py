# SPDX-License-Identifier: GPL-3.0-only
"""Self-healing NixOS / private-loader runtime environment bootstrap for Shiraz.

On NixOS (including SpectreOS mobile images), generic Linux ELF binaries such as
standalone ART (`dalvikvm`, `dex2oat`) cannot run through `/lib/ld-linux-*.so.*`
because NixOS replaces that path with `stub-ld`. Instead, Shiraz launches them
via `SHIRAZ_RUNTIME_LOADER` and `SHIRAZ_PREPEND_LIBRARY_PATH`.

When system wrappers (e.g. `/run/current-system/sw/bin/shiraz-daemon`) invoke
`python3 -m shiraz` without exporting those variables—or after an OS upgrade
garbage-collects stale store hashes recorded in `bin/_shiraz-env.sh`—this module
resolves the live dynamic linker directly from `/proc/self/maps` and builds a
valid library path from existing directories so apps always launch cleanly.
"""

from __future__ import annotations

import os
import platform
import re
import sys
from pathlib import Path
from typing import Dict, List, MutableMapping, Optional

_ENV_EXPORT_RE = re.compile(
    r'^\s*export\s+([A-Za-z_][A-Za-z0-9_]*)=(?:"([^"]*)"|\'([^\']*)\'|([^\s#]*))'
)

_LOADER_BY_ARCH = {
    'aarch64': ('ld-linux-aarch64.so.1', ('/lib/ld-linux-aarch64.so.1',)),
    'arm64': ('ld-linux-aarch64.so.1', ('/lib/ld-linux-aarch64.so.1',)),
    'x86_64': (
        'ld-linux-x86-64.so.2',
        ('/lib64/ld-linux-x86-64.so.2', '/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2'),
    ),
}

# Core runtime shared libraries whose Nix store dirs may be needed when a
# hardcoded `_shiraz-env.sh` entry has been garbage-collected across upgrades.
_NIX_CORE_LIB_GLOBS = (
    ('*libglvnd*', 'libEGL.so.1'),
    ('*libdrm*', 'libdrm.so.2'),
    ('*mesa*libgbm*', 'libgbm.so.1'),
    ('*wayland*', 'libwayland-client.so.0'),
    ('*libxkbcommon*', 'libxkbcommon.so.0'),
    ('*dbus*-lib', 'libdbus-1.so.3'),
    ('*alsa-lib*', 'libasound.so.2'),
    ('*libpulseaudio*', 'libpulse.so.0'),
    ('*gcc*-lib', 'libstdc++.so.6'),
    ('*libgcc*', 'libgcc_s.so.1'),
)

_CACHED_NIX_DEFAULTS: Optional[Dict[str, str]] = None


def _is_nixos_stub_ld(machine: Optional[str] = None) -> bool:
    arch = machine or platform.machine()
    info = _LOADER_BY_ARCH.get(arch)
    if info is None:
        return False
    _, system_paths = info
    for raw in system_paths:
        p = Path(raw)
        if p.exists() or p.is_symlink():
            try:
                resolved = os.path.realpath(raw)
                if 'stub-ld' in resolved:
                    return True
            except OSError:
                continue
    return Path('/etc/NIXOS').exists() and not any(
        Path(raw).is_file() and 'stub-ld' not in os.path.realpath(raw) for raw in system_paths
    )


def _live_loader_from_proc_maps(machine: Optional[str] = None) -> Optional[str]:
    arch = machine or platform.machine()
    info = _LOADER_BY_ARCH.get(arch)
    if info is None:
        return None
    loader_name = info[0]
    maps_path = Path('/proc/self/maps')
    if not maps_path.is_file():
        return None
    try:
        for line in maps_path.read_text(encoding='utf-8', errors='replace').splitlines():
            parts = line.split(None, 5)
            if len(parts) < 6:
                continue
            mapped = parts[5].strip()
            if mapped.endswith('/' + loader_name) and 'stub-ld' not in mapped:
                if Path(mapped).is_file():
                    return mapped
    except OSError:
        return None
    return None


def _parse_shiraz_env_script(root: Path) -> Dict[str, str]:
    script = root / 'bin/_shiraz-env.sh'
    if not script.is_file():
        return {}
    parsed: Dict[str, str] = {}
    root_str = str(root)
    try:
        for raw_line in script.read_text(encoding='utf-8', errors='replace').splitlines():
            m = _ENV_EXPORT_RE.match(raw_line)
            if not m:
                continue
            key = m.group(1)
            val = m.group(2) if m.group(2) is not None else (
                m.group(3) if m.group(3) is not None else (m.group(4) or '')
            )
            if '${' in val:
                # Skip shell parameter expansions like ${VAR:-default}; handled explicitly below.
                continue
            val = val.replace('$ROOT', root_str)
            parsed[key] = val
    except OSError:
        return {}
    return parsed


def _discover_live_nix_lib_dirs(existing_dirs: List[str], loader_path: Optional[str]) -> List[str]:
    dirs: List[str] = []
    seen = set()

    def add_dir(candidate: str) -> None:
        if not candidate or candidate in seen:
            return
        p = Path(candidate)
        if p.is_dir():
            seen.add(candidate)
            dirs.append(candidate)

    add_dir('/run/opengl-driver/lib')
    for d in existing_dirs:
        add_dir(d)

    # Always include live glibc dir from the active loader and any Nix libs mapped by Python.
    if loader_path:
        add_dir(str(Path(loader_path).parent))
    maps_path = Path('/proc/self/maps')
    if maps_path.is_file():
        try:
            for line in maps_path.read_text(encoding='utf-8', errors='replace').splitlines():
                parts = line.split(None, 5)
                if len(parts) < 6:
                    continue
                mapped = parts[5].strip()
                if mapped.startswith('/nix/store/') and '.so' in mapped:
                    add_dir(str(Path(mapped).parent))
        except OSError:
            pass

    add_dir('/run/current-system/sw/lib')

    # Verify each required runtime shared library is reachable; if a hardcoded
    # `_shiraz-env.sh` store path was GC'd, locate a live match under `/nix/store`.
    def has_soname(soname: str) -> bool:
        return any((Path(d) / soname).is_file() for d in dirs)

    nix_store = Path('/nix/store')
    if nix_store.is_dir():
        arch_hint = platform.machine()
        for glob_pat, soname in _NIX_CORE_LIB_GLOBS:
            if has_soname(soname):
                continue
            matches = sorted(nix_store.glob(glob_pat))
            # Prefer target-arch entries (e.g. aarch64-unknown-linux-gnu) over native-only ones.
            preferred = [m for m in matches if arch_hint in m.name] + [
                m for m in matches if arch_hint not in m.name
            ]
            for entry in preferred:
                lib_dir = entry / 'lib'
                if (lib_dir / soname).is_file():
                    add_dir(str(lib_dir))
                    break
    return dirs


def compute_nix_runtime_defaults(root: Optional[Path] = None) -> Dict[str, str]:
    """Compute NixOS runtime loader and library defaults for this host."""
    if sys.platform != 'linux':
        return {}
    resolved_root = Path(root) if root is not None else Path(__file__).resolve().parents[2]
    script_env = _parse_shiraz_env_script(resolved_root)
    nixos = _is_nixos_stub_ld()
    if not nixos and 'SHIRAZ_RUNTIME_LOADER' not in script_env:
        return {}

    defaults: Dict[str, str] = {}

    # 1. Resolve live dynamic linker (prefer active process ld.so so upgrades never break).
    loader = _live_loader_from_proc_maps()
    if not loader:
        cand = script_env.get('SHIRAZ_RUNTIME_LOADER', '')
        if cand and Path(cand).is_file():
            loader = cand
    if not loader:
        arch_info = _LOADER_BY_ARCH.get(platform.machine())
        if arch_info:
            bundled = resolved_root / '.local/lib' / arch_info[0]
            if bundled.is_file():
                loader = str(bundled)
    if loader:
        defaults['SHIRAZ_RUNTIME_LOADER'] = loader

    # 2. Build live prepend library path from existing dirs + live Nix store fallbacks.
    raw_prepend = script_env.get('SHIRAZ_PREPEND_LIBRARY_PATH', '')
    script_dirs = [p for p in raw_prepend.split(':') if p]
    live_dirs = _discover_live_nix_lib_dirs(script_dirs, loader)
    if live_dirs:
        defaults['SHIRAZ_PREPEND_LIBRARY_PATH'] = ':'.join(live_dirs)

    # 3. Nix-compatible local lib dir & EGL/font/audio/TLS defaults.
    local_lib_nix = resolved_root / '.local/lib-nix'
    if local_lib_nix.is_dir():
        defaults['SHIRAZ_LOCAL_LIB_DIR'] = str(local_lib_nix)
    elif 'SHIRAZ_LOCAL_LIB_DIR' in script_env and Path(script_env['SHIRAZ_LOCAL_LIB_DIR']).is_dir():
        defaults['SHIRAZ_LOCAL_LIB_DIR'] = script_env['SHIRAZ_LOCAL_LIB_DIR']

    mesa_egl = Path('/run/opengl-driver/share/glvnd/egl_vendor.d/50_mesa.json')
    if mesa_egl.is_file():
        defaults['__EGL_VENDOR_LIBRARY_FILENAMES'] = str(mesa_egl)

    optional_files = (
        ('SHIRAZ_JAVA_TRUST_STORE', resolved_root / '.local/share/shiraz/cacerts.jks'),
        ('FONTCONFIG_FILE', resolved_root / '.local/share/shiraz/fonts.conf'),
        ('ALSA_CONFIG_PATH', resolved_root / '.local/share/alsa/alsa.conf'),
    )
    for key, path in optional_files:
        if path.is_file():
            defaults[key] = str(path)
    optional_dirs = (
        ('ALSA_CONFIG_DIR', resolved_root / '.local/share/alsa'),
        ('XKB_CONFIG_ROOT', resolved_root / '.local/share/X11/xkb'),
    )
    for key, path in optional_dirs:
        if path.is_dir():
            defaults[key] = str(path)

    defaults['SHIRAZ_FAST_INSPECT'] = '1'
    defaults['SHIRAZ_CACHE_NATIVE_LIBS'] = '1'
    if platform.machine() in ('aarch64', 'arm64'):
        defaults['SHIRAZ_HOST_SDL_RENDER_DRIVER'] = 'opengles2'

    return defaults


def ensure_nix_runtime_env(
    env: Optional[MutableMapping[str, str]] = None,
    *,
    root: Optional[Path] = None,
) -> MutableMapping[str, str]:
    """Populate missing or stale NixOS runtime loader variables in `env` (in-place)."""
    global _CACHED_NIX_DEFAULTS
    target: MutableMapping[str, str] = os.environ if env is None else env
    if sys.platform != 'linux':
        return target

    # Fast path: if SHIRAZ_RUNTIME_LOADER is already set to an existing file AND
    # SHIRAZ_PREPEND_LIBRARY_PATH is already present, only fill missing defaults.
    existing_loader = target.get('SHIRAZ_RUNTIME_LOADER', '').strip()
    loader_valid = bool(existing_loader) and Path(existing_loader).is_file()
    if loader_valid and target.get('SHIRAZ_PREPEND_LIBRARY_PATH'):
        return target

    if root is None:
        if _CACHED_NIX_DEFAULTS is None:
            _CACHED_NIX_DEFAULTS = compute_nix_runtime_defaults()
        defaults = _CACHED_NIX_DEFAULTS
    else:
        defaults = compute_nix_runtime_defaults(root)

    if not defaults:
        return target

    if not loader_valid and 'SHIRAZ_RUNTIME_LOADER' in defaults:
        target['SHIRAZ_RUNTIME_LOADER'] = defaults['SHIRAZ_RUNTIME_LOADER']

    for key, value in defaults.items():
        if key == 'SHIRAZ_RUNTIME_LOADER':
            continue
        if not target.get(key):
            target[key] = value
    return target
