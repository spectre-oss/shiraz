# SPDX-License-Identifier: GPL-3.0-only
"""Exercise the command blueprint format independently of the current Shiraz commands."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[2] / "scripts/generate_rust_cmd.py"
SOURCE = """\
version: 1
blueprint: demo-cli
progress: {total: 2, done: 1, in_progress: 0, pending: 1}
global_options: ["--quiet, -q"]
groups:
  - name: Write
    progress: "1/1"
    commands:
      - command: "demo add <id> [--output-dir <dir>]"
        status: done
        inputs:
          - { name: title, type: string, required: true }
          - { name: count, type: number, required: false }
        options: ["--output-dir <dir>", "--output", "--verbose"]
  - name: Read
    progress: "0/1"
    commands:
      - command: "demo show <id>"
        status: pending
"""
EXPECTED = b"""\
demo

# Convention:
#   -field <type>            Required input field
#   -field <type|optional>   Optional input field
#   --option                 Command option / flag

# Global Options
#   --quiet, -q

# Write
demo add <id> [--output-dir <dir>]
  -title <string>
  -count <number|optional>
  --output
  --verbose

# Read
demo show <id>
"""


class CommandBlueprintTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.source = Path(tmp.name) / "cmd.yml"
        self.output = self.source.with_suffix(".txt")
        self.source.write_text(SOURCE, encoding="utf-8")

    def generate(self, *args):
        return subprocess.run(
            [sys.executable, SCRIPT, self.source, *args],
            cwd=self.source.parent,
            capture_output=True,
        )

    def test_exact_format_and_check(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.output.read_bytes(), EXPECTED)
        self.assertEqual(self.generate("-").stdout, EXPECTED)
        self.assertEqual(self.generate("--check").returncode, 0)
        self.output.write_bytes(b"stale")
        self.assertEqual(self.generate("--check").returncode, 1)
        self.assertEqual(self.output.read_bytes(), b"stale")

    def test_invalid_progress_and_malformed_input(self):
        self.output.write_bytes(EXPECTED)
        self.source.write_text(SOURCE.replace("0/1", "1/1"), encoding="utf-8")
        self.assertIn(b"progress should be 0/1", self.generate("--check").stderr)
        self.source.write_text(
            SOURCE.replace("required: true", 'required: "true"'), encoding="utf-8"
        )
        self.assertNotEqual(self.generate().returncode, 0)
        self.assertEqual(self.output.read_bytes(), EXPECTED)


if __name__ == "__main__":
    unittest.main()
