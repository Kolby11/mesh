#!/usr/bin/env python3
"""Check headless-click-text.py against a stand-in automation socket."""

import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import unittest

ROOT = Path(__file__).resolve().parent.parent
TOKEN = "t" * 64

NODES = [
    {"node_ref": "@a/bar::root/0", "role": "button", "name": "Mute", "actions": ["click", "focus"], "surface": "@a/bar"},
    {"node_ref": "@a/bar::root/1", "role": "button", "name": "Mute microphone", "actions": ["click"], "surface": "@a/bar"},
    {"node_ref": "@a/bar::root/2", "role": "label", "name": "Volume", "surface": "@a/bar"},
    {"node_ref": "@a/bar::root/3", "role": "button", "name": "Wi-Fi", "actions": ["click"], "surface": "@a/bar"},
    {"node_ref": "@a/panel::root/0", "role": "switch", "name": "Wi-Fi", "actions": ["click"], "states": ["checked"],
     "surface": "@a/panel"},
    {"node_ref": "@a/bar::root/4", "role": "button", "name": 'Say "hi" now', "actions": ["click"], "surface": "@a/bar"},
]


def holds(condition, node):
    """One `tree.find` condition, as docs/spec/11-automation-ipc.md §3.1 reads it."""
    field, contains, value = condition
    text = {"role": node["role"], "name": node.get("name", ""), "surface": node["surface"]}[field]
    return value.lower() in text.lower() if contains else text == value


def parse_query(query):
    conditions = []
    rest = query.strip()
    while rest:
        field = rest[:len(rest) - len(rest.lstrip("abcdefghijklmnopqrstuvwxyz"))]
        rest = rest[len(field):]
        contains = rest.startswith("~=")
        rest = rest[2 if contains else 1:]
        if rest.startswith('"'):
            value, _, rest = rest[1:].partition('"')
        else:
            value, _, rest = rest.partition(" ")
        conditions.append((field, contains, value))
        rest = rest.strip()
    return conditions


class Shell(threading.Thread):
    """Answers one connection the way the automation socket does."""

    def __init__(self, path):
        super().__init__(daemon=True)
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(str(path))
        self.listener.listen(1)
        self.valid_token = TOKEN
        self.calls = []

    def run(self):
        try:
            stream, _ = self.listener.accept()
        except OSError:
            return
        finally:
            self.listener.close()
        granted = False
        with stream, stream.makefile("r") as reader:
            stream.sendall(b'{"jsonrpc":"2.0","method":"automation.event","params":{}}\n')
            for line in reader:
                request = json.loads(line)
                method, params = request["method"], request["params"]
                self.calls.append((method, params))
                answer = {"jsonrpc": "2.0", "id": request["id"]}
                if method == "automation.hello":
                    granted = params.get("token") == self.valid_token
                    answer["result"] = {"status": "granted" if granted else "not_granted"}
                elif not granted:
                    answer["error"] = {"code": -32000, "message": "no grant", "data": {"kind": "unauthorized"}}
                elif method == "tree.find":
                    conditions = parse_query(params["query"])
                    found = [node for node in NODES if all(holds(condition, node) for condition in conditions)]
                    answer["result"] = {"nodes": found, "truncated": False}
                else:
                    answer["result"] = {"ok": True}
                stream.sendall((json.dumps(answer) + "\n").encode())


class ClickText(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.dir = Path(directory.name)
        self.tokens = self.dir / "tokens"
        self.tokens.mkdir()
        self.shell = Shell(self.dir / "automation.sock")
        self.shell.start()
        # Stands in for `mesh-shell automation grant`, which stores the token.
        self.binary = self.dir / "mesh-shell"
        self.binary.write_text(
            f'#!/bin/sh\necho "$@" >>"{self.dir}/granted"\nprintf %s {TOKEN} >"{self.tokens}/headless-shell.token"\n')
        self.binary.chmod(0o755)

    def click(self, *arguments, token=True):
        if token:
            (self.tokens / "headless-shell.token").write_text(TOKEN + "\n")
        environment = {name: value for name, value in os.environ.items() if not name.startswith("MESH_")}
        result = subprocess.run(
            [sys.executable, str(ROOT / "tools/headless-click-text.py"), "--socket", str(self.dir / "automation.sock"),
             "--token-dir", str(self.tokens), "--binary", str(self.binary), "--timeout", "5", *arguments],
            capture_output=True, text=True, check=False, env=environment)
        self.shell.join(5)
        return result

    def clicked(self):
        return [params["node_ref"] for method, params in self.shell.calls if method == "element.click"]

    def test_an_exact_name_clicks_its_one_control(self):
        result = self.click("Mute")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.clicked(), ["@a/bar::root/0"])
        self.assertIn('clicked button "Mute" @a/bar::root/0', result.stdout)
        self.assertFalse((self.dir / "granted").exists())

    def test_several_controls_of_one_name_are_listed_and_none_is_clicked(self):
        result = self.click("Wi-Fi")
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(self.clicked(), [])
        self.assertIn("@a/panel::root/0 [checked]", result.stderr)

    def test_role_surface_and_nth_choose_among_them(self):
        for arguments, expected in [(["--role", "switch"], "@a/panel::root/0"), (["--surface", "@a/bar"], "@a/bar::root/3"),
                                    (["--nth", "2"], "@a/panel::root/0")]:
            with self.subTest(arguments=arguments):
                self.setUp()
                result = self.click(*arguments, "Wi-Fi")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.clicked(), [expected])

    def test_a_part_of_the_name_matches_only_when_asked(self):
        result = self.click("--contains", "--nth", "2", "mute")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.clicked(), ["@a/bar::root/1"])
        self.setUp()
        self.assertEqual(self.click("mute").returncode, 1)
        self.assertEqual(self.clicked(), [])

    def test_a_node_without_a_click_action_is_not_clicked(self):
        result = self.click("Volume")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(self.clicked(), [])
        self.assertIn("can be clicked", result.stderr)

    def test_a_name_with_quotes_is_matched_exactly(self):
        result = self.click('Say "hi" now')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.clicked(), ["@a/bar::root/4"])

    def test_list_prints_matches_without_clicking(self):
        result = self.click("--list", "--contains", "wi-fi")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(result.stdout.splitlines()), 2)
        self.assertEqual(self.clicked(), [])

    def test_a_session_without_a_grant_grants_its_own_client_once(self):
        result = self.click("Mute", token=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.dir / "granted").read_text().split(), ["automation", "grant", "headless-shell", "--act"])
        self.assertEqual(self.clicked(), ["@a/bar::root/0"])

    def test_a_missing_socket_is_reported(self):
        (self.dir / "automation.sock").unlink()
        self.shell.listener.shutdown(socket.SHUT_RDWR)
        result = self.click("Mute")
        self.assertEqual(result.returncode, 1)
        self.assertIn("cannot talk to the session's shell", result.stderr)


if __name__ == "__main__":
    unittest.main()
