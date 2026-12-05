# SPDX-License-Identifier: GPL-3.0-only
import json
import os
import socket
import sys
import tempfile
from pathlib import Path


def _fast_ipc(argv):
    """Low-latency direct IPC path for `ctl` and `launch-app` avoiding heavy CLI imports."""
    if not argv or any(arg in ('-h', '--help', '--version') for arg in argv):
        return None
    cmd = argv[0]
    if cmd == 'ctl':
        if len(argv) < 2:
            return None
        action = argv[1]
        if action in ('status', 'stop-all', 'refresh', 'shutdown') and len(argv) == 2:
            payload = {'cmd': action}
        elif action == 'stop' and len(argv) == 3:
            payload = {'cmd': 'stop', 'package': argv[2]}
        else:
            return None
        timeout = 15.0
    elif cmd == 'launch-app':
        package = None
        payload = {'cmd': 'launch'}
        i = 1
        while i < len(argv):
            tok = argv[i]
            if tok in ('--width', '--height', '--frames', '--timeout') and i + 1 < len(argv):
                try:
                    payload[tok[2:]] = int(argv[i + 1])
                except ValueError:
                    return None
                i += 2
            elif tok == '--snapshot' and i + 1 < len(argv):
                payload['snapshot'] = str(Path(argv[i + 1]).resolve())
                i += 2
            elif tok.startswith('-'):
                return None
            elif package is None:
                package = tok
                i += 1
            else:
                return None
        if not package:
            return None
        payload['package'] = package
        timeout = 30.0
    else:
        return None

    rt = os.environ.get('XDG_RUNTIME_DIR', '')
    base = Path(rt) if rt and Path(rt).is_absolute() else Path(tempfile.gettempdir()) / f'shiraz-runtime-{os.getuid()}'
    sock_path = base / 'shiraz' / 'control.sock'
    if not sock_path.exists():
        return None
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
            client.settimeout(timeout)
            client.connect(str(sock_path))
            client.sendall((json.dumps(payload) + '\n').encode('utf-8'))
            buf = b''
            while b'\n' not in buf and len(buf) < 2 * 1024 * 1024:
                chunk = client.recv(8192)
                if not chunk:
                    break
                buf += chunk
        text = buf.split(b'\n', 1)[0].decode('utf-8', errors='replace').strip()
        if not text:
            return None
        resp = json.loads(text)
        if not isinstance(resp, dict):
            return None
        if cmd == 'launch-app' and not resp.get('ok'):
            print(f"shiraz: {resp.get('error') or 'Launch failed'}", file=sys.stderr)
            return 1
        print(json.dumps(resp, indent=2, sort_keys=True))
        return 0 if resp.get('ok') else 1
    except (OSError, ValueError):
        return None


_fast_rc = _fast_ipc(sys.argv[1:])
if _fast_rc is not None:
    raise SystemExit(_fast_rc)

from .cli import main

raise SystemExit(main())
