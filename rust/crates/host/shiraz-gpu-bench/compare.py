#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Compare two shiraz-gpu-bench JSON files: compare.py before.json after.json [metric=min_ms]."""
import json, sys
a, b = (json.load(open(p)) for p in sys.argv[1:3])
metric = sys.argv[3] if len(sys.argv) > 3 else "min_ms"
print(f"{'bench':<28}{'before':>10}{'after':>10}{'speedup':>9}   ({metric}; {a['key']['gpu']})")
for name, r in a["results"].items():
    x = r["gles"][metric]
    y = b["results"].get(name, {}).get("gles", {}).get(metric)
    if y:
        print(f"{name:<28}{x:>10.3f}{y:>10.3f}{x / y:>8.2f}x")
