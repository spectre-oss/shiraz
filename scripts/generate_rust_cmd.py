#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
# /// script
# requires-python = ">=3.10"
# dependencies = ["PyYAML==6.0.3"]
# ///
"""Render a version 1 command blueprint, preserving group and command order.

Run "make rust-cmd" or supply an input YAML path and an optional output path.
Use "-" for stdout. With --check, verify the progress counts and the exact
bytes of the text file without writing it.
"""

import argparse
from collections import Counter
import os
from pathlib import Path
import re
import shutil
import sys

ROOT = Path(__file__).resolve().parents[1]
DEFAULT = ROOT / "rust/cmd.yml"

try:
    import yaml
except ModuleNotFoundError:
    # Use the repository's existing uv toolchain if Python lacks PyYAML.
    if __name__ != "__main__" or not shutil.which("uv"):
        raise SystemExit("Install PyYAML or run this script with uv.") from None
    os.environ.setdefault("UV_CACHE_DIR", str(ROOT / ".deps/uv-cache"))
    os.execvp("uv", ["uv", "run", "--script", __file__, *sys.argv[1:]])

CONVENTION = """# Convention:
#   -field <type>            Required input field
#   -field <type|optional>   Optional input field
#   --option                 Command option / flag"""


def text(value):
    if not isinstance(value, str) or not value.strip() or value.splitlines() != [value]:
        raise ValueError(f"expected a non-empty single line, got {value!r}")
    return value


def sequence(value):
    if not isinstance(value, list):
        raise ValueError(f"expected a list, got {value!r}")
    return value


def render(doc, *, check=False):
    if doc["version"] != 1:
        raise ValueError("expected blueprint version 1")
    program = text(doc["blueprint"]).removesuffix("-cli")
    lines = [program, "", CONVENTION]
    globals_ = sequence(doc.get("global_options", []))
    if globals_:
        lines.extend(["", "# Global Options"])
        lines.extend(f"#   {text(option)}" for option in globals_)

    counts = Counter(done=0, in_progress=0, pending=0)
    for group in sequence(doc["groups"]):
        name = text(group["name"])
        lines.extend(["", f"# {name}"])
        commands = sequence(group["commands"])
        done = 0
        for item in commands:
            command = text(item["command"])
            lines.append(command)
            status = item["status"]
            if status not in counts:
                raise ValueError(f"{command} has unknown status {status!r}")
            counts[status] += 1
            done += status == "done"
            for field in sequence(item.get("inputs", [])):
                if not isinstance(field["required"], bool):
                    raise ValueError(f"{command} needs true or false for required")
                suffix = "" if field["required"] else "|optional"
                lines.append(f"  -{text(field['name'])} <{text(field['type'])}{suffix}>")
            for option in sequence(item.get("options", [])):
                # Inline options also appear as metadata. Match whole names so
                # --output-dir does not suppress a separate --output option.
                if not re.search(r"(?<![\w-])" + re.escape(text(option)) + r"(?![\w-])", command):
                    lines.append(f"  {option}")
        progress = f"{done}/{len(commands)}"
        if check and group.get("progress", progress) != progress:
            raise ValueError(f"{name} progress should be {progress}")
    totals = {"total": sum(counts.values()), **counts}
    if check and doc.get("progress", totals) != totals:
        raise ValueError(f"overall progress should be {totals}")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source", nargs="?", type=Path, default=DEFAULT, help="defaults to rust/cmd.yml"
    )
    parser.add_argument("output", nargs="?", type=Path, help="defaults to the adjacent .txt file")
    parser.add_argument(
        "--check", action="store_true", help="check progress and output without writing"
    )
    args = parser.parse_args()
    output = args.output or args.source.with_suffix(".txt")
    if args.check and output == Path("-"):
        parser.error("--check needs an output file")
    try:
        doc = yaml.safe_load(args.source.read_text(encoding="utf-8"))
        result = render(doc, check=args.check).encode("utf-8")
    except (OSError, KeyError, TypeError, ValueError, yaml.YAMLError) as exc:
        parser.error(f"{args.source}: {exc}")
    try:
        if output == Path("-"):
            sys.stdout.buffer.write(result)
        elif output.exists() and output.samefile(args.source):
            parser.error("input and output must be different files")
        elif args.check:
            if not output.is_file() or output.read_bytes() != result:
                sys.exit(f"{output} is missing or stale. Regenerate it from {args.source}.")
        else:
            output.write_bytes(result)
    except OSError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
