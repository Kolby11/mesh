#!/usr/bin/env python3
"""Check the dock side override on a copy of the shipped config/."""

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent


class DockSide(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.sandbox = Path(directory.name) / "config"
        shutil.copytree(ROOT / "config", self.sandbox)
        self.store("settings.json", ["shell"], {"layout": {"dock_side": "right"}})
        self.store("profiles/zenith.json", ["settings", "shell"], {"layout": {"dock_side": "right"}})
        self.store("profiles/phosphor.json", ["settings", "shell"], {})

    def store(self, name, keys, value):
        document = target = self.load(name)
        for key in keys[:-1]:
            target = target.setdefault(key, {})
        target[keys[-1]] = value
        (self.sandbox / name).write_text(json.dumps(document))

    def load(self, name):
        return json.loads((self.sandbox / name).read_text())

    def run_tool(self, *arguments):
        return subprocess.run(
            [sys.executable, str(ROOT / "tools/headless-dock-side.py"), str(self.sandbox), str(ROOT / "modules"), *arguments],
            capture_output=True, text=True, check=False)

    def test_set_outranks_the_profile_and_restore_undoes_every_set(self):
        names = ["settings.json", "profiles/zenith.json", "profiles/phosphor.json"]
        before = [self.load(name) for name in names]
        self.assertEqual(self.run_tool("set", "left", "zenith", "phosphor").returncode, 0)
        self.assertEqual(self.load(names[0])["shell"]["layout"]["dock_side"], "left")
        self.assertNotIn("layout", self.load(names[1])["settings"]["shell"])
        self.assertEqual(self.run_tool("set", "layout").returncode, 0)
        self.assertEqual(self.run_tool("restore").returncode, 0)
        self.assertEqual([self.load(name) for name in names], before)

    def test_only_layouts_with_a_side_dock_are_movable(self):
        for profile, expected in [("zenith", 0), ("paper", 0), ("glass", 1)]:
            with self.subTest(profile=profile):
                self.assertEqual(self.run_tool("movable", profile).returncode, expected)

    def test_an_unknown_side_is_refused(self):
        self.assertNotEqual(self.run_tool("set", "top").returncode, 0)


if __name__ == "__main__":
    unittest.main()
