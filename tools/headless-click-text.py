#!/usr/bin/env python3
"""Click a control of a headless session by its accessible name.

Finds the node through the automation socket's semantic tree and sends
`element.click` (docs/spec/11-automation-ipc.md). The socket and the token
directory are always given by `tools/headless-shell`, never taken from the
environment, so this cannot reach a shell outside the session.
"""

import argparse
import json
from pathlib import Path
import socket
import subprocess
import sys
import time

CLIENT = "headless-shell"
SCOPES = ["automation.read", "automation.act"]


class Refused(Exception):
    def __init__(self, kind, message):
        super().__init__(message)
        self.kind = kind


class Connection:
    def __init__(self, path, timeout):
        self.stream = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.stream.settimeout(timeout)
        self.stream.connect(str(path))
        self.reader = self.stream.makefile("r", encoding="utf-8")
        self.next_id = 1

    def call(self, method, params):
        request_id = self.next_id
        self.next_id += 1
        request = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params}
        self.stream.sendall((json.dumps(request) + "\n").encode())
        while True:
            line = self.reader.readline()
            if not line:
                raise Refused("connection", "the shell closed the connection")
            message = json.loads(line)
            # Notifications carry no id.
            if message.get("id") != request_id:
                continue
            if "error" in message:
                error = message["error"]
                raise Refused(error.get("data", {}).get("kind", "error"), error.get("message", ""))
            return message["result"]


def read_token(directory):
    try:
        return (directory / f"{CLIENT}.token").read_text().strip() or None
    except OSError:
        return None


def hello(connection, token):
    params = {"client": CLIENT, "protocol": "1.0", "scopes": SCOPES, "ask": False}
    if token:
        params["token"] = token
    return connection.call("automation.hello", params)


def connect(options):
    """A connection that may read and act, granting the session's own client
    through the session's control socket when it has no grant yet."""
    connection = Connection(options.socket, options.timeout)
    if hello(connection, read_token(options.token_dir))["status"] == "granted":
        return connection
    granted = subprocess.run(
        [options.binary, "automation", "grant", CLIENT, "--act"],
        capture_output=True, text=True, check=False)
    if granted.returncode != 0:
        raise Refused("no_grant", f"cannot grant {CLIENT}: {granted.stderr.strip() or granted.stdout.strip()}")
    answer = hello(connection, read_token(options.token_dir))
    if answer["status"] != "granted":
        raise Refused("no_grant", f"the shell answered {answer['status']} after the grant")
    return connection


def query_for(options):
    """The server-side part of the search. A query value cannot hold a double
    quote, so only the longest piece of the name without one narrows it."""
    conditions = []
    if options.role:
        conditions.append(f"role={options.role}")
    if options.surface:
        conditions.append(f'surface="{options.surface}"')
    piece = max(options.name.split('"'), key=len)
    if piece.strip():
        conditions.append(f'name~="{piece}"')
    if not conditions:
        raise Refused("invalid_params", "the name must hold more than quotes")
    return " ".join(conditions)


def matches(options, node):
    name = node.get("name", "")
    if options.contains:
        return options.name.lower() in name.lower()
    return name == options.name


def describe(node):
    states = ",".join(node.get("states", []))
    return "{role} {name} {ref}{states}".format(
        role=node.get("role", "?"),
        name=json.dumps(node.get("name", ""), ensure_ascii=False),
        ref=node.get("node_ref", "(no node_ref)"),
        states=f" [{states}]" if states else "")


def find(connection, options):
    deadline = time.monotonic() + options.wait
    while True:
        found = connection.call("tree.find", {"query": query_for(options)})
        nodes = [node for node in found["nodes"] if matches(options, node)]
        if nodes or time.monotonic() >= deadline:
            return nodes, found["truncated"]
        time.sleep(0.2)


def run(options):
    for value in (options.role, options.surface):
        if value and ('"' in value or any(character.isspace() for character in value)):
            raise Refused("invalid_params", "--role and --surface take no spaces or quotes")
    connection = connect(options)
    nodes, truncated = find(connection, options)
    if options.list:
        for node in nodes:
            print(describe(node))
        return 0 if nodes else 1
    how = "containing" if options.contains else "named"
    if not nodes:
        note = "; the search was cut at 200 nodes, narrow it with --role or --surface" if truncated else ""
        raise Refused("not_found", f"no node {how} {options.name!r} is on screen{note}")
    clickable = [node for node in nodes if "click" in node.get("actions", [])]
    if not clickable:
        listing = "\n".join("  " + describe(node) for node in nodes)
        raise Refused("refused", f"nothing {how} {options.name!r} can be clicked:\n{listing}")
    if options.nth is not None:
        if not 1 <= options.nth <= len(clickable):
            raise Refused("not_found", f"--nth {options.nth}: only {len(clickable)} match")
        target = clickable[options.nth - 1]
    elif len(clickable) > 1:
        listing = "\n".join(f"  {index}. {describe(node)}" for index, node in enumerate(clickable, 1))
        raise Refused(
            "ambiguous",
            f"{len(clickable)} controls are {how} {options.name!r}; pick one with --nth, --role or --surface:\n{listing}")
    else:
        target = clickable[0]
    connection.call("element.click", {"node_ref": target["node_ref"]})
    print("clicked " + describe(target))
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--socket", type=Path, required=True, help="the session's automation socket")
    parser.add_argument("--token-dir", type=Path, required=True, help="where the session keeps automation tokens")
    parser.add_argument("--binary", required=True, help="mesh-shell, to grant this tool access to its session")
    parser.add_argument("--role", help="only nodes of this role, e.g. button")
    parser.add_argument("--surface", help="only this surface instance or module id")
    parser.add_argument("--contains", action="store_true", help="match part of the name, ignoring case")
    parser.add_argument("--nth", type=int, help="click the Nth clickable match, counted from 1")
    parser.add_argument("--list", action="store_true", help="print the matches and click nothing")
    parser.add_argument("--wait", type=float, default=0.0, help="seconds to wait for a match to appear")
    parser.add_argument("--timeout", type=float, default=20.0, help="seconds to wait for each answer")
    parser.add_argument("name")
    options = parser.parse_args()
    try:
        return run(options)
    except Refused as error:
        print(f"click-text: {error} ({error.kind})", file=sys.stderr)
        return 2 if error.kind == "ambiguous" else 1
    except (OSError, json.JSONDecodeError) as error:
        print(f"click-text: cannot talk to the session's shell at {options.socket}: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
