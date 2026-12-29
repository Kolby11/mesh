#!/usr/bin/env python3
"""Tests which processes tools/headless-shell takes for its own session's."""

import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

TOOL = Path(__file__).resolve().parent / "headless-shell"


class SessionProcessTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name) / "session"
        (self.base / "logs").mkdir(parents=True)
        self.env = os.environ | {
            "MESH_HEADLESS_DIR": self.temp.name,
            "MESH_HEADLESS_NAME": "session",
            "MESH_HEADLESS_BINARY": "/bin/false",
        }

    def run_tool(self, *args):
        return subprocess.run(
            [str(TOOL), *args], env=self.env, capture_output=True, text=True, timeout=30
        )

    def sleeper(self, runtime, seconds="60"):
        process = subprocess.Popen(
            ["sleep", seconds], env=os.environ | {"XDG_RUNTIME_DIR": str(runtime)}
        )
        self.addCleanup(process.wait)
        self.addCleanup(process.kill)
        (self.base / "mesh.pid").write_text(f"{process.pid}\n")
        return process

    def assert_not_running(self):
        result = self.run_tool("wait-idle", "5")
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("MESH is not running", result.stderr)

    def test_wait_idle_fails_without_a_session(self):
        self.assert_not_running()

    def test_wait_idle_accepts_a_quiet_shell(self):
        self.sleeper(self.base / "run")
        result = self.run_tool("wait-idle", "5")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("idle after", result.stdout)

    def test_an_exited_shell_that_was_not_reaped_is_not_idle(self):
        process = self.sleeper(self.base / "run", "0")
        stat = Path(f"/proc/{process.pid}/stat")
        while stat.read_text().rpartition(") ")[2][0] != "Z":
            time.sleep(0.01)
        self.assert_not_running()

    def test_a_reused_pid_is_neither_idle_nor_stopped(self):
        process = self.sleeper("/elsewhere")
        self.assert_not_running()
        self.run_tool("down")
        self.assertIsNone(process.poll())


if __name__ == "__main__":
    unittest.main()
