#!/usr/bin/env python3
"""Test journal queries without changing the real journal or user service."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

APP = Path(__file__).resolve().parents[1]
SCRATCH = APP.parents[1] / ".test-agent"


class Show(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(dir=SCRATCH, prefix="show-test-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.calls = self.root / "calls"
        journalctl = self.root / "journalctl"
        journalctl.write_text('''#!/bin/bash
printf '%s\\n' "$*" >> "$CALLS"
if [[ " $* " == *" -t isols-heard "* ]]; then
  if [[ ${NO_MARK:-0} == 0 ]]; then printf '{"__REALTIME_TIMESTAMP":"1700000000123456"}\\n'; fi
fi
''')
        journalctl.chmod(0o755)
        date = self.root / "date"
        date.write_text("#!/bin/sh\nprintf '%s\\n' 1700000100654321\n")
        date.chmod(0o755)
        self.env = {**os.environ, "PATH": f"{self.root}:{os.environ['PATH']}", "CALLS": str(self.calls)}

    def run_show(self, *args, **env):
        return subprocess.run([str(APP / "bin/combine-watch"), "show", *args], env={**self.env, **env}, text=True, capture_output=True)

    def test_default_mark_and_precise_bounds(self):
        self.assertEqual(self.run_show().returncode, 0)
        lines = self.calls.read_text().splitlines()
        self.assertIn("-t isols-heard", lines[0])
        self.assertIn("--since @1699999940.123456 --until @1700000010.123456", lines[1])
        self.assertIn("_SYSTEMD_USER_UNIT=pipewire.service + _SYSTEMD_USER_UNIT=isols-combine-watch.service + SYSLOG_IDENTIFIER=isols-heard", lines[1])

    def test_now_and_independent_windows(self):
        self.assertEqual(self.run_show("--now", "--before", "180", "--after", "3").returncode, 0)
        lines = self.calls.read_text().splitlines()
        self.assertEqual(len(lines), 1)
        self.assertIn("--since @1699999920.654321 --until @1700000103.654321", lines[0])

    def test_missing_mark_and_invalid_arguments_fail(self):
        self.assertEqual(self.run_show(NO_MARK="1").returncode, 1)
        for args in [("--before",), ("--before", "-1"), ("--after", "31536001"), ("--bogus",)]:
            self.assertEqual(self.run_show(*args).returncode, 2, args)


if __name__ == "__main__":
    unittest.main()
