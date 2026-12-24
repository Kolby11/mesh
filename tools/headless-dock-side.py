#!/usr/bin/env python3
"""Choose the dock side in a headless session's copy of config/.

Usage: headless-dock-side.py SANDBOX MODULES set left|right|layout [PROFILE...]
       headless-dock-side.py SANDBOX MODULES restore
       headless-dock-side.py SANDBOX MODULES movable PROFILE

A profile's own choice outranks the shared one, so `set` moves both layers out
of the way and records what they held for `restore`. `movable` exits 0 when the
profile's layout has a dock on a side edge, which is what the choice moves.
"""

import json
import os
from pathlib import Path
import sys


def read(path):
    return json.loads(path.read_text())


def write(path, document):
    temporary = path.with_name(f".{path.name}.dock-side")
    temporary.write_text(json.dumps(document, indent=2) + "\n")
    os.replace(temporary, path)


def shell_section(path, document):
    if path.name != "settings.json":
        document = document.setdefault("settings", {})
    return document.setdefault("shell", {})


def swap(path, side):
    """Store `side` (None removes the key) and return the value it replaced."""
    document = read(path)
    shell = shell_section(path, document)
    layout = shell.setdefault("layout", {})
    previous = layout.pop("dock_side", None)
    if side == previous:
        return previous
    if side is not None:
        layout["dock_side"] = side
    if not layout:
        del shell["layout"]
    write(path, document)
    return previous


def set_side(sandbox, side, profiles):
    record = sandbox.parent / "dock-side.json"
    saved = read(record) if record.exists() else {}
    changes = [("settings.json", side)] + [(f"profiles/{name}.json", None) for name in profiles]
    for name, value in changes:
        previous = swap(sandbox / name, value)
        saved.setdefault(name, previous)
    write(record, saved)


def restore(sandbox):
    record = sandbox.parent / "dock-side.json"
    if not record.exists():
        return
    for name, value in read(record).items():
        if (sandbox / name).exists():
            swap(sandbox / name, value)
    record.unlink()


def movable(sandbox, modules, profile):
    manifests = {}
    for path in modules.rglob("module.json"):
        manifest = read(path)
        manifests[manifest["name"]] = manifest["mesh"]
    source = read(sandbox / f"profiles/{profile}.json").get("from")
    if not source:
        return False
    for root in manifests[source["module"]]["compose"]["roots"].values():
        default = manifests.get(root["module"], {}).get("surface", {})
        anchor = root.get("surface", {}).get("anchor", default.get("anchor"))
        if root.get("role") == "dock" and anchor in ("left", "right"):
            return True
    return False


def main():
    sandbox, modules, command, *arguments = sys.argv[1:]
    sandbox, modules = Path(sandbox), Path(modules)
    if command == "set" and arguments and arguments[0] in ("left", "right", "layout"):
        set_side(sandbox, arguments[0], arguments[1:])
    elif command == "restore":
        restore(sandbox)
    elif command == "movable":
        return int(not movable(sandbox, modules, arguments[0]))
    else:
        sys.exit("usage: dock-side left|right|layout|restore")
    return 0


if __name__ == "__main__":
    sys.exit(main())
